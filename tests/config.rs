//! The configuration loader, held to the application configuration
//! standard. Each test builds its inputs by hand, so none reads or changes
//! the process's environment.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use kynes::config::secret::SecretSource;
use kynes::config::vault::{VaultAddress, VaultAuth, VaultConnection};
use kynes::config::{
    Credentials, GivenFlag, Inputs, Kind, Mode, Problems, ServerConfig, Source, credentials, inspect, load, load_client, load_credentials,
    load_server,
};
use reqwest::Url;
use serde_json::{Value, json};
use tempfile::TempDir;

/// A scratch system directory, home and working directory.
struct Fixture {
    dir: TempDir,
    inputs: Inputs,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["etc", "home", "work"] {
            std::fs::create_dir(dir.path().join(sub)).unwrap();
        }
        let inputs = Inputs {
            cwd: dir.path().join("work"),
            home: Some(dir.path().join("home")),
            system_dir: dir.path().join("etc"),
            ..Inputs::default()
        };
        Fixture { dir, inputs }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn env(&mut self, name: &str, value: &str) -> &mut Fixture {
        self.inputs.env.insert(name.to_owned(), value.to_owned());
        self
    }

    fn flag(&mut self, name: &str, value: &str) -> &mut Fixture {
        self.inputs.flags.push(GivenFlag { name: name.to_owned(), value: value.to_owned() });
        self
    }

    fn server(&self) -> Result<ServerConfig, Problems> {
        load_server(&self.inputs).map(|(config, _)| config)
    }

    fn server_problems(&self) -> Vec<String> {
        match load_server(&self.inputs) {
            Ok(_) => panic!("expected the server configuration to be refused"),
            Err(problems) => problems.0.iter().map(ToString::to_string).collect(),
        }
    }

    fn client_problems(&self) -> Vec<String> {
        match load_client(&self.inputs) {
            Ok(_) => panic!("expected the client configuration to be refused"),
            Err(problems) => problems.0.iter().map(ToString::to_string).collect(),
        }
    }

    fn credentials(&self) -> Credentials {
        load_credentials(&self.inputs).unwrap_or_else(|problems| panic!("{problems}"))
    }

    fn credentials_problems(&self) -> Vec<String> {
        match load_credentials(&self.inputs) {
            Ok(_) => panic!("expected the credentials to be refused"),
            Err(problems) => problems.0.iter().map(ToString::to_string).collect(),
        }
    }

    /// The merged server configuration as `config show` prints it.
    fn shown(&self) -> Value {
        let (_, effective) = load(Mode::Server, &self.inputs).unwrap_or_else(|problems| panic!("{problems}"));
        effective.redacted()
    }
}

/// A complete server configuration with no OpenBao secret source.
const SERVER: &str = "
public-url: https://kynes.example.com
oidc:
  issuer-url: https://id.example.com
  client-id: kynes
  client-secret: { file: client-secret }
cookie-key: { value: development-cookie-key-of-at-least-32-bytes }
vault:
  address: https://bao.example.com:8200
  auth: { mode: approle, role-id: kynes-role, secret-id: { file: secret-id } }
";

fn any_contains(problems: &[String], needles: &[&str]) -> bool {
    problems.iter().any(|problem| needles.iter().all(|needle| problem.contains(needle)))
}

#[track_caller]
fn assert_problem(problems: &[String], needles: &[&str]) {
    assert!(any_contains(problems, needles), "no problem mentions all of {needles:?}:\n{}", problems.join("\n"));
}

fn repository(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

// Files and locations.

#[test]
fn the_committed_examples_validate_against_their_schemas_and_load() {
    for mode in [Mode::Client, Mode::Server] {
        let schema: Value = serde_json::from_str(mode.schema()).unwrap();
        let validator = jsonschema::draft202012::options().build(&schema).unwrap();
        let example = repository(&format!("docs/user/examples/{}", mode.file_name()));
        let text = std::fs::read_to_string(&example).unwrap();
        let instance: Value = serde_saphyr::from_str(&text).unwrap();
        let errors: Vec<String> = validator.iter_errors(&instance).map(|error| error.to_string()).collect();
        assert!(errors.is_empty(), "{} does not validate: {errors:?}", example.display());

        let inputs = Inputs { config_path: Some(example), cwd: std::env::temp_dir(), ..Inputs::default() };
        if let Err(problems) = load(mode, &inputs) {
            panic!("the {} example does not load: {problems}", mode.name());
        }
    }
}

#[test]
fn the_client_schema_of_0_1_4_accepts_the_example_client_file() {
    let schema: Value = serde_json::from_str(include_str!("fixtures/configuration.client.0.1.4.schema.json")).unwrap();
    let example: Value = serde_saphyr::from_str(&std::fs::read_to_string(repository("docs/user/examples/client.yml")).unwrap()).unwrap();
    let errors: Vec<String> = jsonschema::validator_for(&schema)
        .unwrap()
        .iter_errors(&example)
        .map(|error| format!("{error} at {}", error.instance_path()))
        .collect();
    assert!(errors.is_empty(), "installed copies would refuse the file, and could not verify a token: {errors:?}");
}

#[test]
fn the_client_reads_the_system_file_then_the_user_file() {
    let fixture = Fixture::new();
    fixture.write("etc/client.yml", "service-url: https://system.example.com\noffline: true\n");
    fixture.write("home/.config/kynes/client.yml", "service-url: https://user.example.com\n");
    let (config, effective) = load_client(&fixture.inputs).unwrap();
    assert_eq!(config.service_url.unwrap().as_str(), "https://user.example.com/");
    assert!(config.offline, "a setting only the system file sets is kept");
    assert_eq!(effective.files, vec![fixture.path("etc/client.yml"), fixture.path("home/.config/kynes/client.yml")]);
}

#[test]
fn the_user_file_is_under_xdg_config_home_unless_it_is_unset_empty_or_relative() {
    let mut fixture = Fixture::new();
    fixture.write("xdg/kynes/client.yml", "service-url: https://xdg.example.com\n");
    fixture.write("home/.config/kynes/client.yml", "service-url: https://home.example.com\n");
    let xdg = fixture.path("xdg").to_string_lossy().into_owned();
    let url = |fixture: &Fixture| load_client(&fixture.inputs).unwrap().0.service_url.unwrap().to_string();

    assert_eq!(url(&fixture), "https://home.example.com/");
    fixture.env("XDG_CONFIG_HOME", &xdg);
    assert_eq!(url(&fixture), "https://xdg.example.com/");
    fixture.env("XDG_CONFIG_HOME", "");
    assert_eq!(url(&fixture), "https://home.example.com/");
    fixture.env("XDG_CONFIG_HOME", "relative/xdg");
    assert_eq!(url(&fixture), "https://home.example.com/");
}

#[test]
fn the_server_reads_only_the_system_file() {
    let fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.write("home/.config/kynes/server.yml", "listen-address: 10.0.0.1:1\n");
    let config = fixture.server().unwrap();
    assert_eq!(config.listen_address.to_string(), "127.0.0.1:8080");
}

#[test]
fn an_explicit_file_replaces_discovery_and_must_exist() {
    let mut fixture = Fixture::new();
    fixture.write("etc/client.yml", "service-url: https://system.example.com\noffline: true\n");
    fixture.write("work/flag.yml", "service-url: https://flag.example.com\n");
    fixture.write("work/env.yml", "service-url: https://env.example.com\n");

    fixture.env("KYNES_CONFIG", "env.yml");
    let (config, effective) = load_client(&fixture.inputs).unwrap();
    assert_eq!(config.service_url.unwrap().as_str(), "https://env.example.com/");
    assert!(!config.offline, "the system file is not read when a file is named");
    assert_eq!(effective.files, vec![fixture.path("work/env.yml")]);

    fixture.inputs.config_path = Some(PathBuf::from("flag.yml"));
    assert_eq!(
        load_client(&fixture.inputs).unwrap().0.service_url.unwrap().as_str(),
        "https://flag.example.com/",
        "--config wins over KYNES_CONFIG"
    );

    fixture.inputs.config_path = Some(PathBuf::from("missing.yml"));
    assert_problem(&fixture.client_problems(), &["missing.yml", "cannot be read"]);
}

#[test]
fn missing_default_files_are_skipped_and_every_missing_required_setting_is_reported_together() {
    let fixture = Fixture::new();
    let problems = fixture.server_problems();
    for setting in ["public-url", "oidc.issuer-url", "oidc.client-id", "oidc.client-secret", "cookie-key", "vault.address", "vault.auth"] {
        assert_problem(&problems, &[&format!("{setting}: is required")]);
    }
    assert_problem(&problems, &["oidc.client-id", "KYNES_OIDC_CLIENT_ID", "--oidc-client-id"]);
    assert_problem(&fixture.client_problems(), &["service-url", "is required unless `offline` is true"]);
}

#[test]
fn the_client_needs_no_service_url_when_offline() {
    let mut fixture = Fixture::new();
    fixture.env("KYNES_OFFLINE", "true");
    let (config, _) = load_client(&fixture.inputs).unwrap();
    assert!(config.offline && config.service_url.is_none());
}

// The service's clients.

#[test]
fn the_service_reads_its_clients_from_the_file_each_with_its_own_secret_source() {
    let fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    assert!(fixture.server().unwrap().clients.is_empty(), "a service with no clients is valid");

    fixture.write(
        "etc/server.yml",
        &format!(
            "{SERVER}clients:\n  a-file: {{ file: secrets/a }}\n  a-command: {{ command: [./bin/helper, a] }}\n  \
             openbao: {{ vault: {{ path: kynes/clients/openbao, key: secret }} }}\n"
        ),
    );
    let clients = fixture.server().unwrap().clients;
    assert_eq!(clients.keys().collect::<Vec<_>>(), ["a-command", "a-file", "openbao"]);
    assert!(matches!(&clients["a-file"].source, SecretSource::File(path) if *path == fixture.path("etc/secrets/a")));
    assert!(
        matches!(&clients["a-command"].source, SecretSource::Command { argv, .. } if argv[0] == fixture.path("etc/bin/helper").to_string_lossy())
    );
    let SecretSource::Vault(read) = &clients["openbao"].source else { panic!("expected an OpenBao source") };
    assert_eq!((read.mount.as_str(), read.path.as_str(), read.key.as_str()), ("secret", "kynes/clients/openbao", "secret"));
    assert!(matches!(read.connection.auth, VaultAuth::AppRole { .. }), "the top-level `vault` gives what the source lacks");
    assert!(Mode::Server.settings().iter().all(|setting| setting.path[0] != "clients"), "clients are kept in files");
}

#[test]
fn a_client_s_name_has_a_handle_s_form_and_no_problem_repeats_it() {
    let fixture = Fixture::new();
    // Each name is out of place: a secret pasted as a name can have the form of one.
    for (client, needles) in [
        (format!("{}: {{ file: x }}", STRAY.to_uppercase()), ["clients (from file", "a name that is not allowed"]),
        (format!("{STRAY}: {{}}"), ["clients.<name>", "sets no source"]),
        (format!("{STRAY}: {{ file: a, value: {STRAY} }}"), ["clients.<name> (from file", "exactly one source"]),
        (format!("{STRAY}: {{ file: a, {STRAY}: b }}"), ["clients.<name> (from file", "holds a setting that does not exist here"]),
        (format!("{STRAY}: {{ file: [a] }}"), ["clients.<name>.file (from file", "not of type"]),
        (format!("{STRAY}: {{ command: [a], timeout: 99999999999999999999h }}"), ["clients.<name>.timeout (from file", "too long"]),
        (
            format!("{STRAY}: {{ vault: {{ address: 'unix:///run/other.sock', path: a, key: b }} }}"),
            ["clients.<name>.vault (from file", "no `auth` applies"],
        ),
    ] {
        fixture.write("etc/server.yml", &format!("{SERVER}clients:\n  {client}\n"));
        let problems = fixture.server_problems();
        assert_problem(&problems, &needles);
        assert!(!problems.iter().any(|problem| problem.to_lowercase().contains("hunter2")), "{client}\n{problems:?}");
    }
}

#[tokio::test]
async fn a_client_s_secret_has_at_least_32_characters_when_it_is_read() {
    let fixture = Fixture::new();
    fixture.write("etc/server.yml", &format!("{SERVER}clients: {{ workspace: {{ file: secret }} }}\n"));
    let secret = fixture.server().unwrap().clients["workspace"].clone();
    // Characters are counted, not bytes: 31 of these are 62 bytes.
    fixture.write("etc/secret", &"é".repeat(31));
    let error = secret.resolve_client_secret().await.unwrap_err().to_string();
    assert!(error.contains("31 characters long, and at least 32 are needed"), "{error}");
    assert!(!error.contains('é'), "{error}");
    fixture.write("etc/secret", &"é".repeat(32));
    assert_eq!(secret.resolve_client_secret().await.unwrap().expose(), "é".repeat(32), "the next read sees the changed file");
}

// The client's credentials.

/// The client's name at `url`, and the file its secret is read from.
fn credential(credentials: &Credentials, url: &str) -> Option<(String, PathBuf)> {
    let credential = credentials.for_service(&Url::parse(url).unwrap())?;
    let SecretSource::File(path) = &credential.secret.source else { panic!("expected a file source") };
    Some((credential.name.clone(), path.clone()))
}

#[test]
fn credentials_are_found_as_the_client_s_file_is_and_one_named_file_replaces_them() {
    let mut fixture = Fixture::new();
    let entry = |name: &str| format!("https://kynes.example.com: {{ name: {name}, secret: {{ file: secret }} }}\n");
    let url = "https://kynes.example.com";
    assert!(fixture.credentials().for_service(&Url::parse(url).unwrap()).is_none(), "both files are optional");
    fixture.write("etc/credentials.yml", &entry("system"));
    assert_eq!(credential(&fixture.credentials(), url), Some(("system".to_owned(), fixture.path("etc/secret"))));
    fixture.write("home/.config/kynes/credentials.yml", &entry("user"));
    assert_eq!(credential(&fixture.credentials(), url), Some(("user".to_owned(), fixture.path("home/.config/kynes/secret"))));

    fixture.env("KYNES_CREDENTIALS", "named.yml");
    assert_problem(&fixture.credentials_problems(), &["work/named.yml", "cannot be read"]);
    fixture.write("work/named.yml", &entry("variable"));
    assert_eq!(credential(&fixture.credentials(), url).unwrap().0, "variable");
    fixture.inputs.credentials_path = Some(PathBuf::from("flag.yml"));
    assert_problem(&fixture.credentials_problems(), &["work/flag.yml", "cannot be read"]);
    fixture.write("work/flag.yml", &entry("flag"));
    assert_eq!(credential(&fixture.credentials(), url).unwrap().0, "flag");
}

#[test]
fn credentials_for_one_service_are_not_used_for_another() {
    let fixture = Fixture::new();
    fixture.write(
        "etc/credentials.yml",
        "https://Kynes.Example.com/team/: { name: here, secret: { file: secret } }\n\
         http://127.0.0.1:8080: { name: local, secret: { file: secret } }\n",
    );
    let credentials = fixture.credentials();
    let name = |url: &str| credential(&credentials, url).map(|(name, _)| name);
    for same in ["https://kynes.example.com/team", "https://KYNES.example.com:443/team/", "https://someone:else@kynes.example.com/team?q#f"]
    {
        assert_eq!(name(same).as_deref(), Some("here"), "{same}");
    }
    for other in [
        "http://kynes.example.com/team",
        "https://kynes.example.com:8443/team",
        "https://kynes.example.com",
        "https://kynes.example.com/other",
        "https://kynes.example.com/team/more",
        "https://kynes.example.com.evil.example/team",
        "https://evil.example/team",
        "http://127.0.0.1:8081",
        "http://localhost:8080",
    ] {
        assert_eq!(name(other), None, "{other}");
    }
    assert_eq!(name("http://127.0.0.1:8080/").as_deref(), Some("local"));
}

#[test]
fn a_repeated_slash_in_a_path_names_another_service() {
    let fixture = Fixture::new();
    // The request keeps the slashes, so a proxy can send each of these to a service of its own.
    let urls = ["https://example.com/a/kynes", "https://example.com/a//kynes", "https://example.com//a/kynes"];
    fixture.write("etc/credentials.yml", &format!("{}: {{ name: one, secret: {{ file: secret }} }}\n", urls[0]));
    let credentials = fixture.credentials();
    assert!(credential(&credentials, urls[0]).is_some());
    // Slashes at the end are dropped from the request too.
    assert!(credential(&credentials, "https://example.com/a/kynes//").is_some());
    for other in &urls[1..] {
        assert_eq!(credential(&credentials, other), None, "{other}");
    }

    // Each can have an entry of its own.
    let entries: String = urls
        .iter()
        .zip(["one", "two", "three"])
        .map(|(url, name)| format!("{url}: {{ name: {name}, secret: {{ file: secret }} }}\n"))
        .collect();
    fixture.write("etc/credentials.yml", &entries);
    let credentials = fixture.credentials();
    assert_eq!(urls.map(|url| credential(&credentials, url).unwrap().0), ["one", "two", "three"]);

    // OpenBao's address is compared in the same way, so its authentication reaches no other path either.
    let servers: BTreeSet<String> = urls.iter().map(|url| VaultAddress::parse(url).unwrap().server_id()).collect();
    assert_eq!(servers.len(), 3, "{servers:?}");
}

#[test]
fn the_user_s_entry_for_a_service_replaces_the_system_s_whole_however_its_url_is_written() {
    let fixture = Fixture::new();
    fixture.write(
        "etc/credentials.yml",
        "https://kynes.example.com/: { name: system, secret: { vault: { address: 'unix:///run/bao.sock', path: a, key: b, auth: { mode: none } } } }\n\
         https://other.example.com: { name: other, secret: { file: other } }\n",
    );
    fixture.write("home/.config/kynes/credentials.yml", "https://KYNES.example.com: { name: user, secret: { file: secret } }\n");
    let credentials = fixture.credentials();
    assert_eq!(credential(&credentials, "https://kynes.example.com").unwrap().0, "user");
    assert_eq!(credential(&credentials, "https://other.example.com").unwrap().0, "other", "an entry for another service stays");
    fixture.write("etc/client.yml", "offline: true\n");
    let shown = inspect(Mode::Client, &fixture.inputs).unwrap_or_else(|problems| panic!("{problems}")).configuration;
    let shown: Vec<&String> = shown["credentials"].as_object().unwrap().keys().collect();
    assert_eq!(shown, ["https://KYNES.example.com", "https://other.example.com"], "the entry it replaced is not shown");

    // An entry is complete in its own file: nothing is taken from the lower one's.
    fixture.write("home/.config/kynes/credentials.yml", "https://kynes.example.com/: { name: user }\n");
    assert_problem(
        &fixture.credentials_problems(),
        &["<name> (from file", "home/.config/kynes/credentials.yml", "\"secret\" is a required property"],
    );
}

#[test]
fn two_entries_in_one_file_for_one_service_are_refused() {
    let fixture = Fixture::new();
    fixture.write(
        "etc/credentials.yml",
        "https://kynes.example.com: { name: a, secret: { file: a } }\nhttps://kynes.example.com:443/: { name: b, secret: { file: b } }\n",
    );
    assert_problem(&fixture.credentials_problems(), &["<name> (from file", "second entry for https://kynes.example.com:443"]);
}

#[test]
fn an_openbao_secret_in_the_credentials_file_states_its_own_address_and_authentication() {
    let mut fixture = Fixture::new();
    let entry = |vault: &str| format!("https://kynes.example.com: {{ name: here, secret: {{ vault: {{ path: a, key: b{vault} }} }} }}\n");
    fixture.write("etc/credentials.yml", &entry(", address: 'unix://run/bao.sock', auth: { mode: none }"));
    // The variables for the service's own OpenBao do not reach it.
    fixture.env("BAO_ADDR", "https://bao.example.com").env("BAO_TOKEN", "a-token");
    let credentials = fixture.credentials();
    let credential = credentials.for_service(&Url::parse("https://kynes.example.com").unwrap()).unwrap();
    let SecretSource::Vault(read) = &credential.secret.source else { panic!("expected an OpenBao source") };
    assert_eq!(read.connection.address, VaultAddress::Unix(fixture.path("etc/run/bao.sock")));
    assert!(matches!(read.connection.auth, VaultAuth::None));

    fixture.write("etc/credentials.yml", &entry(", address: 'unix:///run/bao.sock'"));
    assert_problem(&fixture.credentials_problems(), &["<name>.secret.vault (from file", "\"auth\" is a required property"]);
    fixture.write("etc/credentials.yml", &entry(", auth: { mode: none }"));
    assert_problem(&fixture.credentials_problems(), &["<name>.secret.vault (from file", "\"address\" is a required property"]);
}

#[test]
fn a_token_that_is_out_of_place_in_a_credentials_file_is_not_repeated() {
    let fixture = Fixture::new();
    let url = "https://kynes.example.com";
    for text in [
        format!("{STRAY}: {{ name: a, secret: {{ file: a }} }}\n"),
        format!("https://user:{STRAY}@kynes.example.com:99999: {{ name: a, secret: {{ file: a }} }}\n"),
        format!("https://user:{STRAY}@kynes.example.com: {{ name: a }}\n"),
        format!("https://kynes.example.com/?{STRAY}: {{ name: a, secret: {{ file: a }} }}\n{url}: {{ name: a, secret: {{ file: a }} }}\n"),
        format!("{url}: {STRAY}\n"),
        format!("{url}: {{ name: '{STRAY}!', secret: {{ file: a }} }}\n"),
        format!("{url}: {{ name: a, secret: {STRAY} }}\n"),
        format!("{url}: {{ name: a, secret: {{ {STRAY}: a }} }}\n"),
        format!("{url}: {{ name: a, secret: {{ value: {STRAY}, file: a }} }}\n"),
        format!("{url}: {{ name: a, {STRAY}: b, secret: {{ file: a }} }}\n"),
        format!("{url}: {{ name: a, secret: {{ value:{STRAY} }} }}\n"),
        format!("{url}: {{ {STRAY}, {STRAY} }}\n"),
    ] {
        fixture.write("etc/credentials.yml", &text);
        let problems = fixture.credentials_problems();
        assert!(!problems.iter().any(|problem| problem.contains("hunter2")), "{text}\n{problems:?}");
    }
}

#[test]
fn inspecting_the_client_includes_its_credentials_redacted_and_reads_no_secret() {
    let fixture = Fixture::new();
    fixture.write("etc/client.yml", "service-url: https://kynes.example.com\n");
    let marker = fixture.path("helper-ran");
    fixture.write(
        "etc/credentials.yml",
        &format!(
            "https://user:hunter2@kynes.example.com: {{ name: here, secret: {{ value: hunter2-secret }} }}\n\
             https://other.example.com: {{ name: there, secret: {{ command: [touch, '{}'] }} }}\n",
            marker.display()
        ),
    );
    let inspection = inspect(Mode::Client, &fixture.inputs).unwrap_or_else(|problems| panic!("{problems}"));
    assert_eq!(inspection.files, [fixture.path("etc/client.yml"), fixture.path("etc/credentials.yml")]);
    let entry = &inspection.configuration["credentials"]["https://<redacted>@kynes.example.com/"];
    assert_eq!(*entry, json!({ "name": "here", "secret": { "value": "<redacted>" } }), "{}", inspection.configuration);
    let source = &inspection.sources["credentials.https://<redacted>@kynes.example.com/.secret.value"];
    assert_eq!(*source, Source::File(fixture.path("etc/credentials.yml")));
    assert!(!format!("{inspection:?}").contains("hunter2"), "{inspection:?}");
    assert!(!format!("{:?}", fixture.credentials()).contains("hunter2-secret"));
    assert!(!marker.exists());

    // The problems of both files are reported together, and the client's settings alone do not need the other file.
    fixture.write("etc/client.yml", "service_url: x\n");
    fixture.write("etc/credentials.yml", "https://kynes.example.com: {}\n");
    let problems: Vec<String> = inspect(Mode::Client, &fixture.inputs).unwrap_err().0.iter().map(ToString::to_string).collect();
    assert_problem(&problems, &["client.yml", "does not exist here"]);
    assert_problem(&problems, &["\"secret\" is a required property"]);
    fixture.write("etc/client.yml", "service-url: https://kynes.example.com\n");
    assert!(load_client(&fixture.inputs).is_ok(), "only a command that sends the secret reads the credentials");
}

#[test]
fn the_credentials_schema_defines_secrets_as_the_server_s_does() {
    let definitions = |text: &str| serde_json::from_str::<Value>(text).unwrap()["$defs"].take();
    let (server, client) = (definitions(Mode::Server.schema()), definitions(credentials::schema()));
    for (name, definition) in client.as_object().unwrap() {
        if name == "vault-source" {
            assert_eq!(definition["properties"], server[name]["properties"], "{name}");
            assert_eq!(definition["required"], json!(["address", "path", "key", "auth"]), "there is no top-level `vault` to give the rest");
        } else {
            assert_eq!(*definition, server[name], "{name}");
        }
    }
}

// Sources, naming and precedence.

#[test]
fn derived_names_are_unique_and_never_take_a_reserved_name() {
    // Meta-options, and the flags the command-line specification gives
    // `verify`, `attenuate` and `config` for other purposes.
    let reserved_flags = [
        "config",
        "credentials",
        "help",
        "version",
        "json",
        "mode",
        "token-file",
        "token-stdin",
        "as",
        "grant",
        "no-holder",
        "to",
        "keep",
        "keep-all",
        "ttl",
        "directive",
        "seal",
    ];
    let mut envs = BTreeSet::new();
    let mut flags = BTreeSet::new();
    for mode in [Mode::Client, Mode::Server] {
        for setting in mode.settings() {
            assert!(envs.insert(setting.env.clone()), "{} is derived twice", setting.env);
            assert_ne!(setting.env, "KYNES_CONFIG");
            assert_ne!(setting.env, "KYNES_CREDENTIALS");
            assert_ne!(setting.env, "KYNES_TOKEN");
            assert_eq!(setting.env, format!("KYNES_{}", setting.path.join("_").replace('-', "_").to_uppercase()));
            if let Some(flag) = &setting.flag {
                assert_eq!(flag, &setting.path.join("-"));
            }
        }
        for flag in mode.settings().iter().flat_map(|setting| setting.flags()) {
            assert!(!reserved_flags.contains(&flag.as_str()), "--{flag} is reserved");
            assert!(flags.insert(flag.clone()), "--{flag} is derived twice");
        }
    }
    let server = Mode::Server.settings();
    let find = |path: &str| server.iter().find(|setting| setting.path.join(".") == path).unwrap_or_else(|| panic!("no setting {path}"));
    assert_eq!(find("oidc.client-id").env, "KYNES_OIDC_CLIENT_ID");
    assert_eq!(find("oidc.client-id").flag.as_deref(), Some("oidc-client-id"));
    assert_eq!(find("oidc.scopes").kind, Kind::StringList);
    assert_eq!(find("vault.address").aliases, ["BAO_ADDR", "VAULT_ADDR"]);
    assert_eq!(find("cookie-key.file").flag.as_deref(), Some("cookie-key-file"));
    assert_eq!(find("cookie-key.vault.path").flag.as_deref(), Some("cookie-key-vault-path"));
    // A literal secret has a variable for development, never a flag.
    assert_eq!(find("cookie-key.value").env, "KYNES_COOKIE_KEY_VALUE");
    assert_eq!(find("cookie-key.value").flag, None);
    assert_eq!(find("vault.auth.token.value").flag, None);
    assert!(
        server.iter().all(|setting| !setting.path.ends_with(&["vault".to_owned(), "auth".to_owned()]) || setting.path.len() == 2),
        "a secret's own `auth` is kept in files"
    );
    assert!(Mode::Client.settings().iter().all(|setting| setting.path[0] != "pinned-keys"), "maps are kept in files");
}

#[test]
fn the_environment_overrides_files_and_flags_override_the_environment() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &format!("{SERVER}listen-address: 10.0.0.1:1\nstate-dir: /srv/kynes\n"));
    assert_eq!(fixture.server().unwrap().listen_address.to_string(), "10.0.0.1:1");
    fixture.env("KYNES_LISTEN_ADDRESS", "10.0.0.2:2");
    assert_eq!(fixture.server().unwrap().listen_address.to_string(), "10.0.0.2:2");
    fixture.flag("listen-address", "10.0.0.3:3");
    let (config, effective) = load_server(&fixture.inputs).unwrap();
    assert_eq!(config.listen_address.to_string(), "10.0.0.3:3");
    assert_eq!(config.state_dir, PathBuf::from("/srv/kynes"));
    let sources = effective.sources();
    assert_eq!(sources["listen-address"], Source::Flag("listen-address".to_owned()));
    assert_eq!(sources["state-dir"], Source::File(fixture.path("etc/server.yml")));
    assert_eq!(sources["oidc.claim"], Source::Default);
}

#[test]
fn an_unset_value_never_overrides_and_an_explicit_false_does() {
    let mut fixture = Fixture::new();
    fixture.write("etc/client.yml", "service-url: https://kynes.example.com\noffline: true\n");
    assert!(load_client(&fixture.inputs).unwrap().0.offline);
    fixture.env("KYNES_OFFLINE", "false");
    assert!(!load_client(&fixture.inputs).unwrap().0.offline);
    fixture.flag("offline", "true");
    assert!(load_client(&fixture.inputs).unwrap().0.offline);

    fixture.env("KYNES_OFFLINE", "no");
    assert_problem(&fixture.client_problems(), &["offline", "KYNES_OFFLINE", "expected `true` or `false`"]);
}

#[test]
fn an_explicit_empty_string_overrides_and_is_then_validated() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("KYNES_OIDC_CLIENT_ID", "");
    assert_problem(&fixture.server_problems(), &["oidc.client-id", "KYNES_OIDC_CLIENT_ID"]);
}

#[test]
fn lists_replace_whole_and_are_json_arrays_in_the_environment_and_on_the_command_line() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &SERVER.replace("client-id: kynes", "client-id: kynes\n  scopes: [openid, profile, email]"));
    assert_eq!(fixture.server().unwrap().oidc.scopes, ["openid", "profile", "email"]);
    fixture.env("KYNES_OIDC_SCOPES", r#"["openid"]"#);
    assert_eq!(fixture.server().unwrap().oidc.scopes, ["openid"]);
    fixture.flag("oidc-scopes", r#"["openid", "groups"]"#);
    assert_eq!(fixture.server().unwrap().oidc.scopes, ["openid", "groups"]);

    fixture.inputs.flags.clear();
    fixture.env("KYNES_OIDC_SCOPES", "openid profile");
    assert_problem(&fixture.server_problems(), &["oidc.scopes", "KYNES_OIDC_SCOPES", "JSON array"]);
    // An empty list clears the inherited one, and is then held to the schema.
    fixture.env("KYNES_OIDC_SCOPES", "[]");
    assert_problem(&fixture.server_problems(), &["oidc.scopes", "KYNES_OIDC_SCOPES", "must include `openid`"]);
}

#[test]
fn maps_merge_key_by_key() {
    let fixture = Fixture::new();
    let key = |digit: char| format!("ed25519/{}", digit.to_string().repeat(64));
    fixture.write("etc/client.yml", &format!("offline: true\npinned-keys:\n  alice: {}\n  bob: {}\n", key('1'), key('2')));
    fixture.write("home/.config/kynes/client.yml", &format!("pinned-keys:\n  bob: {}\n", key('3')));
    let keys = load_client(&fixture.inputs).unwrap().0.pinned_keys;
    assert_eq!(keys["alice"], key('1'));
    assert_eq!(keys["bob"], key('3'));
}

#[test]
fn only_derived_variables_and_documented_aliases_are_read() {
    let mut fixture = Fixture::new();
    fixture.write("etc/client.yml", "service-url: https://kynes.example.com\n");
    fixture.env("KYNES_TOKEN", "kynes.alice.not-a-setting").env("KYNES_SOMETHING_ELSE", "{").env("KYNES_PINNED_KEYS", "not read");
    load_client(&fixture.inputs).unwrap();
}

#[test]
fn a_setting_of_the_other_mode_is_refused_as_a_flag() {
    let mut fixture = Fixture::new();
    fixture.write("etc/client.yml", "service-url: https://kynes.example.com\n");
    fixture.flag("public-url", "https://kynes.example.com");
    assert_problem(&fixture.client_problems(), &["--public-url", "is not a client setting"]);
}

// Validation of each layer.

#[test]
fn unknown_keys_in_a_file_are_refused() {
    let fixture = Fixture::new();
    fixture.write("etc/server.yml", &format!("{SERVER}auth_token: x\n").replace("client-id: kynes", "client-id: kynes\n  client_id: typo"));
    let problems = fixture.server_problems();
    assert_problem(&problems, &["etc/server.yml: holds a setting that does not exist here", "`cookie-key`", "`vault`"]);
    assert_problem(&problems, &["oidc (from file", "does not exist here", "`client-id`"]);
    assert!(!problems.iter().any(|problem| problem.contains("auth_token") || problem.contains("client_id")), "{problems:?}");
}

/// A made-up token, to put where a token does not belong.
const STRAY: &str = "hunter2-token";

#[test]
fn a_token_that_is_out_of_place_in_a_server_file_is_not_repeated() {
    let top = SERVER.split("vault:").next().unwrap();
    let vault = |block: &str| format!("{top}vault: {block}\n");
    let bao = "address: https://bao.example.com:8200";
    let files = [
        // A value of the wrong type or form, at each depth.
        format!("{top}vault:\n  - {bao}\n    auth: {{ mode: token, token: {{ value: {STRAY} }} }}\n"),
        vault(STRAY),
        vault(&format!("{{ address: {{ token: {STRAY} }}, auth: {{ mode: none }} }}")),
        vault(&format!("{{ address: {STRAY}, auth: {{ mode: none }} }}")),
        vault(&format!("{{ {bao}, namespace: {{ token: {STRAY} }}, auth: {{ mode: none }} }}")),
        vault(&format!("{{ {bao}, auth: {STRAY} }}")),
        vault(&format!("{{ {bao}, auth: {{ mode: {STRAY} }} }}")),
        SERVER.replace("https://kynes.example.com", STRAY),
        format!("oidc: [{STRAY}]\n"),
        // The whole file is the token.
        format!("{STRAY}\n"),
        format!("- {STRAY}\n"),
        // The token is a name. A missing space makes it a part of one.
        format!("{SERVER}{STRAY}: x\n"),
        vault(&format!("{{ {bao}, {STRAY}: x, auth: {{ mode: none }} }}")),
        vault(&format!("{{ {bao}, auth: {{ mode: token, token: {{value:{STRAY}}} }} }}")),
        vault(&format!("{{ {bao}, auth: {{ mode: none, {STRAY}: x }} }}")),
        SERVER.replace("{ file: client-secret }", &format!("{{ file: client-secret, {STRAY}: x }}")),
        SERVER.replace("{ file: client-secret }", &format!("{{ vault: {{ path: a, key: b, {STRAY}: x }} }}")),
        // YAML that does not parse.
        vault(&format!("{{ {STRAY}, {STRAY} }}")),
        format!("{SERVER}{STRAY}: 1\n{STRAY}: 2\n"),
        vault(&format!("*{STRAY}")),
        vault(&format!("\"{STRAY}")),
    ];
    let fixture = Fixture::new();
    for text in files {
        fixture.write("etc/server.yml", &text);
        let problems = fixture.server_problems();
        assert!(!problems.iter().any(|problem| problem.contains("hunter2")), "{text}\n{problems:?}");
    }
}

#[test]
fn a_token_that_is_out_of_place_in_a_client_file_is_not_repeated() {
    let fixture = Fixture::new();
    for text in [
        format!("{STRAY}: x\nservice-url: https://kynes.example.com\n"),
        format!("offline: {STRAY}\n"),
        format!("service-url: {STRAY}\n"),
        format!("offline: true\npinned-keys: {{ alice: {STRAY} }}\n"),
        format!("offline: true\npinned-keys: {{ {STRAY}: x }}\n"),
        format!("offline: true\npinned-keys: {{ {}: x }}\n", STRAY.to_uppercase()),
    ] {
        fixture.write("etc/client.yml", &text);
        let problems = fixture.client_problems();
        assert!(!problems.iter().any(|problem| problem.to_lowercase().contains("hunter2")), "{text}\n{problems:?}");
    }

    // A map's key is not a setting's name, so its path does not show it.
    fixture.write("etc/client.yml", &format!("offline: true\npinned-keys: {{ {}: x }}\n", STRAY.to_uppercase()));
    let problems = fixture.client_problems();
    assert_problem(&problems, &["pinned-keys (from file", "a name that is not allowed", "does not match"]);
    assert_problem(&problems, &["pinned-keys.<name>", "does not match"]);
}

#[test]
fn a_broken_lower_layer_is_reported_even_when_a_higher_layer_overrides_it() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &format!("{SERVER}listen-address: 8080\n"));
    fixture.env("KYNES_LISTEN_ADDRESS", "127.0.0.1:8080");
    assert_problem(&fixture.server_problems(), &["listen-address", "etc/server.yml"]);
}

#[test]
fn units_are_typed_in_the_value_so_a_bare_number_is_not_a_duration() {
    let fixture = Fixture::new();
    fixture.write(
        "etc/server.yml",
        &SERVER.replace("client-secret: { file: client-secret }", "client-secret: { command: [helper], timeout: 10 }"),
    );
    assert_problem(&fixture.server_problems(), &["oidc.client-secret.timeout"]);
}

#[test]
fn errors_name_the_setting_the_source_and_what_was_expected() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &format!("{SERVER}state-dir: ''\n"));
    fixture.env("KYNES_PUBLIC_URL", "kynes.example.com");
    let problems = fixture.server_problems();
    assert_problem(&problems, &["state-dir", "etc/server.yml"]);
    assert_problem(&problems, &["public-url", "environment variable KYNES_PUBLIC_URL", "does not match"]);
}

#[test]
fn a_yaml_error_names_the_place_without_quoting_the_file() {
    let fixture = Fixture::new();
    fixture.write("etc/server.yml", "cookie-key:\n  value: [hunter2-secret\noidc: {\n");
    let problems = fixture.server_problems();
    assert_problem(&problems, &["etc/server.yml", "is not valid YAML", "line"]);
    assert!(!problems.iter().any(|problem| problem.contains("hunter2")), "{problems:?}");
}

#[test]
fn a_duplicate_key_is_refused() {
    let fixture = Fixture::new();
    fixture.write("etc/server.yml", &format!("{SERVER}public-url: https://other.example.com\n"));
    assert_problem(&fixture.server_problems(), &["etc/server.yml", "is not valid YAML at line", "a key is given twice"]);
}

// Secrets.

#[test]
fn two_sources_for_one_secret_in_one_layer_are_refused() {
    let fixture = Fixture::new();
    fixture.write(
        "etc/server.yml",
        &SERVER.replace("client-secret: { file: client-secret }", "client-secret: { file: client-secret, command: [helper] }"),
    );
    assert_problem(&fixture.server_problems(), &["oidc.client-secret", "sets `file` and `command`", "exactly one source"]);
}

#[test]
fn a_partial_secret_source_in_a_higher_layer_is_refused_rather_than_patched_in() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &SERVER.replace("client-secret: { file: client-secret }", "client-secret: { command: [helper] }"));
    fixture.env("KYNES_OIDC_CLIENT_SECRET_TIMEOUT", "5s");
    assert_problem(&fixture.server_problems(), &["oidc.client-secret", "KYNES_OIDC_CLIENT_SECRET_TIMEOUT", "sets no source"]);

    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("KYNES_COOKIE_KEY_VAULT_KEY", "cookie-key");
    assert_problem(&fixture.server_problems(), &["cookie-key.vault", "KYNES_COOKIE_KEY_VAULT_KEY", "path"]);
}

#[test]
fn a_secret_source_from_a_higher_layer_replaces_the_lower_one_whole() {
    let mut fixture = Fixture::new();
    fixture.write(
        "etc/server.yml",
        &SERVER.replace("client-secret: { file: client-secret }", "client-secret: { command: [helper, get], timeout: 5s }"),
    );
    fixture.env("KYNES_OIDC_CLIENT_SECRET_FILE", "/run/secret");
    assert_eq!(fixture.shown()["oidc"]["client-secret"], json!({ "file": "/run/secret" }));
    assert!(
        matches!(fixture.server().unwrap().oidc.client_secret.source, SecretSource::File(ref path) if path == Path::new("/run/secret"))
    );
}

#[test]
fn a_secret_value_inside_a_secret_is_never_echoed_in_a_problem() {
    let fixture = Fixture::new();
    fixture.write(
        "etc/server.yml",
        &SERVER
            .replace("cookie-key: { value: development-cookie-key-of-at-least-32-bytes }", "cookie-key: { value: 271828182845, file: x }"),
    );
    let problems = fixture.server_problems();
    assert_problem(&problems, &["cookie-key"]);
    assert!(!problems.iter().any(|problem| problem.contains("271828182845")), "{problems:?}");
}

#[test]
fn relative_paths_resolve_against_the_file_that_declared_them_and_others_against_the_working_directory() {
    let mut fixture = Fixture::new();
    let text = SERVER
        .replace("client-secret: { file: client-secret }", "client-secret: { command: [./bin/helper, get] }")
        .replace("cookie-key: { value: development-cookie-key-of-at-least-32-bytes }", "cookie-key: { command: [helper] }")
        .replace("address: https://bao.example.com:8200", "address: unix://run/../bao.sock\n  ca-file: ca.pem");
    fixture.write("etc/server.yml", &format!("{text}state-dir: ~/state\n"));
    let config = fixture.server().unwrap();
    let etc = fixture.path("etc");
    assert_eq!(config.state_dir, fixture.path("home/state"));
    assert!(
        matches!(&config.oidc.client_secret.source, SecretSource::Command { argv, .. } if argv[0] == etc.join("bin/helper").to_string_lossy())
    );
    assert!(matches!(&config.cookie_key.source, SecretSource::Command { argv, .. } if argv[0] == "helper"), "a bare name is left for PATH");
    assert_eq!(config.cookie_key.dir, etc);
    assert_eq!(config.vault.address, VaultAddress::Unix(etc.join("bao.sock")));
    assert_eq!(config.vault.ca_file, Some(etc.join("ca.pem")));
    assert!(
        matches!(&config.vault.auth, VaultAuth::AppRole { secret_id, .. } if matches!(&secret_id.source, SecretSource::File(path) if *path == etc.join("secret-id")))
    );

    fixture.env("KYNES_COOKIE_KEY_FILE", "cookie-key").env("KYNES_STATE_DIR", "state");
    let config = fixture.server().unwrap();
    assert!(matches!(&config.cookie_key.source, SecretSource::File(path) if *path == fixture.path("work/cookie-key")));
    assert_eq!(config.state_dir, fixture.path("work/state"));
}

#[tokio::test]
async fn a_file_secret_drops_its_trailing_newline() {
    let fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.write("etc/client-secret", "s3cret\n");
    let secret = fixture.server().unwrap().oidc.client_secret.resolve().await.unwrap();
    assert_eq!(secret.expose(), "s3cret");
    assert_eq!(format!("{secret:?} {secret}"), "<redacted> <redacted>");
}

#[tokio::test]
async fn a_helper_runs_in_its_file_s_directory_without_a_shell_and_fails_on_a_non_zero_exit_or_a_timeout() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let script = fixture.write("etc/bin/helper", "#!/bin/sh\ncase \"$1\" in\n  pwd) pwd ;;\n  fail) exit 3 ;;\n  slow) sleep 5 ;;\nesac\n");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let secret_for = |argument: &str, timeout: &str| {
        fixture.write(
            "etc/server.yml",
            &SERVER.replace(
                "client-secret: { file: client-secret }",
                &format!("client-secret: {{ command: [./bin/helper, '{argument}'], timeout: {timeout} }}"),
            ),
        );
        fixture.server().unwrap().oidc.client_secret
    };
    let directory = secret_for("pwd", "5s").resolve().await.unwrap();
    assert_eq!(Path::new(directory.expose()).canonicalize().unwrap(), fixture.path("etc").canonicalize().unwrap());
    let error = secret_for("fail", "5s").resolve().await.unwrap_err();
    assert!(error.to_string().contains("failed") && error.to_string().contains('3'), "{error}");
    let error = secret_for("slow", "200ms").resolve().await.unwrap_err();
    assert!(error.to_string().contains("did not finish"), "{error}");
    // `$1` is passed as one argument, never through a shell.
    let echoed = secret_for("pwd; echo injected", "5s").resolve().await;
    assert!(echoed.is_err(), "the script matched no case, so printed nothing");
}

#[tokio::test]
async fn a_bare_helper_name_is_looked_up_on_path_and_never_in_the_working_directory() {
    use std::os::unix::fs::PermissionsExt;
    let mut fixture = Fixture::new();
    let local = fixture.write("work/kynes-test-helper-not-on-path", "#!/bin/sh\necho found\n");
    std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o755)).unwrap();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("KYNES_OIDC_CLIENT_SECRET_COMMAND", r#"["kynes-test-helper-not-on-path"]"#);
    let error = fixture.server().unwrap().oidc.client_secret.resolve().await.unwrap_err();
    assert!(error.to_string().contains("is not on PATH"), "{error}");

    fixture.env("KYNES_OIDC_CLIENT_SECRET_COMMAND", r#"["sh", "-c", "echo '  from-path  '"]"#);
    assert_eq!(fixture.server().unwrap().oidc.client_secret.resolve().await.unwrap().expose(), "from-path");
}

#[test]
fn loading_reads_no_secret_and_runs_no_helper() {
    let mut fixture = Fixture::new();
    let marker = fixture.path("work/helper-ran");
    let text = SERVER
        .replace("client-secret: { file: client-secret }", &format!("client-secret: {{ command: [sh, -c, 'touch {}'] }}", marker.display()))
        .replace("cookie-key: { value: development-cookie-key-of-at-least-32-bytes }", "cookie-key: { file: /nonexistent/cookie-key }")
        .replace("https://bao.example.com:8200", "https://unreachable.invalid:1");
    fixture.write("etc/server.yml", &text);
    fixture.flag("listen-address", "127.0.0.1:9");
    fixture.server().unwrap();
    assert!(!marker.exists());
}

#[test]
fn show_redacts_literal_secrets_and_inline_openbao_credentials() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture
        .env("KYNES_VAULT_AUTH_MODE", "approle")
        .env("KYNES_VAULT_AUTH_ROLE_ID", "role-id-value")
        .env("KYNES_VAULT_AUTH_SECRET_ID_VALUE", "secret-id-value");
    let shown = fixture.shown();
    assert_eq!(shown["cookie-key"], json!({ "value": "<redacted>" }));
    assert_eq!(shown["vault"]["auth"], json!({ "mode": "approle", "role-id": "<redacted>", "secret-id": { "value": "<redacted>" } }));
    assert_eq!(shown["oidc"]["client-secret"], json!({ "file": fixture.path("etc/client-secret") }), "a file path is not a secret");
    let text = shown.to_string();
    for secret in ["development-cookie-key", "role-id-value", "secret-id-value"] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[test]
fn debug_output_of_the_loaded_configuration_and_its_inputs_holds_no_secret() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("KYNES_VAULT_AUTH_MODE", "token").env("KYNES_VAULT_AUTH_TOKEN_VALUE", "token-value").env("BAO_TOKEN", "alias-token-value");
    let (config, effective) = load(Mode::Server, &fixture.inputs).unwrap_or_else(|problems| panic!("{problems}"));
    let text = format!("{config:?}\n{effective:?}\n{:?}", fixture.inputs);
    for secret in ["development-cookie-key", "token-value"] {
        assert!(!text.contains(secret), "{text}");
    }
    assert!(text.contains("BAO_TOKEN"), "the variable's name is kept: {text}");
}

#[test]
fn debug_output_of_the_loaded_configuration_holds_no_approle_credential() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture
        .env("KYNES_VAULT_AUTH_MODE", "approle")
        .env("KYNES_VAULT_AUTH_ROLE_ID", "role-id-value")
        .env("KYNES_VAULT_AUTH_SECRET_ID_VALUE", "secret-id-value");
    let config = fixture.server().unwrap_or_else(|problems| panic!("{problems}"));
    let text = format!("{config:?}");
    for secret in ["role-id-value", "secret-id-value"] {
        assert!(!text.contains(secret), "{text}");
    }
    assert!(text.contains("AppRole"), "the mode is kept: {text}");
}

// OpenBao.

#[test]
fn an_auth_mapping_from_a_higher_layer_replaces_the_lower_one_whole() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("KYNES_VAULT_AUTH_MODE", "token").env("KYNES_VAULT_AUTH_TOKEN_FILE", "/run/bao-token");
    assert_eq!(fixture.shown()["vault"]["auth"], json!({ "mode": "token", "token": { "file": "/run/bao-token" } }));

    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("KYNES_VAULT_AUTH_ROLE_ID", "other-role");
    assert_problem(&fixture.server_problems(), &["vault.auth", "KYNES_VAULT_AUTH_ROLE_ID"]);
}

#[test]
fn the_address_variables_win_in_their_documented_order() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &SERVER.replace("  address: https://bao.example.com:8200\n  auth:", "  auth:"));
    fixture.env("KYNES_VAULT_AUTH_MODE", "none");
    let address = |fixture: &Fixture| fixture.server().unwrap().vault.address.to_string();
    fixture.env("VAULT_ADDR", "https://vault-addr.example.com/");
    assert_eq!(address(&fixture), "https://vault-addr.example.com/");
    fixture.env("BAO_ADDR", "https://bao-addr.example.com/");
    assert_eq!(address(&fixture), "https://bao-addr.example.com/");
    fixture.env("KYNES_VAULT_ADDRESS", "https://kynes.example.com/");
    assert_eq!(address(&fixture), "https://kynes.example.com/");
}

#[test]
fn an_auth_mapping_is_used_only_with_the_server_it_was_declared_for() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("BAO_ADDR", "https://elsewhere.example.com");
    assert_problem(&fixture.server_problems(), &["vault.auth", "is bound to https://bao.example.com:8200", "BAO_ADDR"]);

    // The same server written differently is the same server.
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("BAO_ADDR", "https://BAO.example.com:8200/");
    fixture.server().unwrap();
}

#[test]
fn a_token_alias_binds_to_the_server_in_effect_and_breaks_nothing_without_one() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("VAULT_TOKEN", "alias-token");
    assert!(
        matches!(&fixture.server().unwrap().vault.auth, VaultAuth::Token(token) if matches!(&token.source, SecretSource::Value(value) if value.expose() == "alias-token"))
    );
    fixture.env("BAO_TOKEN", "bao-token");
    assert!(
        matches!(&fixture.server().unwrap().vault.auth, VaultAuth::Token(token) if matches!(&token.source, SecretSource::Value(value) if value.expose() == "bao-token"))
    );

    // With no server anywhere the alias is unbound: the only problem is the
    // missing address.
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &SERVER.replace("  address: https://bao.example.com:8200\n", ""));
    fixture.env("VAULT_TOKEN", "alias-token");
    let problems = fixture.server_problems();
    assert_eq!(
        problems,
        ["vault.address: is required: set `vault.address` in the configuration file, or KYNES_VAULT_ADDRESS, or --vault-address"]
    );

    // The client has no OpenBao settings, so the aliases do not touch it.
    let mut fixture = Fixture::new();
    fixture.write("etc/client.yml", "service-url: https://kynes.example.com\n");
    fixture.env("VAULT_TOKEN", "alias-token").env("BAO_ADDR", "unix:///run/bao.sock");
    load_client(&fixture.inputs).unwrap();
}

#[test]
fn a_token_variable_is_used_only_with_the_server_of_its_own_address_variable() {
    for (token, own, other) in [
        ("VAULT_TOKEN", "VAULT_ADDR", "BAO_ADDR"),
        ("VAULT_TOKEN", "VAULT_ADDR", "KYNES_VAULT_ADDRESS"),
        ("BAO_TOKEN", "BAO_ADDR", "KYNES_VAULT_ADDRESS"),
    ] {
        let mut fixture = Fixture::new();
        fixture.write("etc/server.yml", SERVER);
        fixture.env(token, "alias-token").env(own, "https://own.example.com").env(other, "https://other.example.com");
        let problems = fixture.server_problems();
        assert_problem(
            &problems,
            &[
                &format!("vault.auth (from environment variable {token})"),
                &format!("is bound to https://own.example.com/, the server that its token variable is for (environment variable {own})"),
                &format!("the server is https://other.example.com/ (from environment variable {other})"),
            ],
        );
        assert!(!problems.iter().any(|problem| problem.contains("alias-token")), "{problems:?}");

        // The same server written differently is the same server.
        fixture.env(other, "https://OWN.example.com:443/");
        fixture.server().unwrap_or_else(|problems| panic!("{problems}"));
    }

    // Without its own address variable, or with an empty one, a token is for the server in effect.
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("BAO_TOKEN", "alias-token").env("VAULT_ADDR", "https://vault-addr.example.com");
    fixture.server().unwrap_or_else(|problems| panic!("{problems}"));
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("VAULT_TOKEN", "alias-token").env("VAULT_ADDR", "").env("BAO_ADDR", "https://bao-addr.example.com");
    fixture.server().unwrap_or_else(|problems| panic!("{problems}"));

    // A relative socket is the same socket in both variables.
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("VAULT_TOKEN", "alias-token").env("VAULT_ADDR", "unix://run/bao.sock").env("BAO_ADDR", "unix://./run/bao.sock");
    fixture.server().unwrap_or_else(|problems| panic!("{problems}"));
}

#[test]
fn a_password_in_an_address_is_not_repeated() {
    let with_password = "https://kynes-user:hunter2-password@bao.example.com:8200";
    let hidden = "https://<redacted>@bao.example.com:8200";
    let server = SERVER.replace("https://bao.example.com:8200", with_password);
    let clean = |text: String| {
        assert!(!text.contains("hunter2") && !text.contains("kynes-user"), "{text}");
        text
    };

    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &server);
    let (config, effective) = load(Mode::Server, &fixture.inputs).unwrap_or_else(|problems| panic!("{problems}"));
    clean(format!("{config:?}\n{effective:?}"));
    assert!(clean(effective.redacted().to_string()).contains(hidden));
    // The address itself is kept, for the requests to the server.
    let kynes::config::Config::Server(config) = config else { panic!("expected the server configuration") };
    let VaultAddress::Http(url) = &config.vault.address else { panic!("expected an HTTP address") };
    assert_eq!(url.password(), Some("hunter2-password"));
    assert!(clean(config.vault.address.to_string()).contains(hidden));

    // The address an `auth` mapping is bound to.
    fixture.env("BAO_ADDR", "https://elsewhere.example.com");
    let problems = clean(fixture.server_problems().join("\n"));
    assert!(problems.contains(&format!("is bound to {hidden}/")), "{problems}");

    // A query and a fragment are no part of the server's identity, and a message leaves them out.
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", &SERVER.replace("https://bao.example.com:8200", "https://bao.example.com:8200/?token=hunter2#hunter2"));
    fixture.env("BAO_ADDR", "https://elsewhere.example.com");
    let problems = clean(fixture.server_problems().join("\n"));
    assert!(problems.contains("is bound to https://bao.example.com:8200/,"), "{problems}");

    // The address of a secret that no `auth` applies to.
    let fixture = Fixture::new();
    fixture.write(
        "etc/server.yml",
        &SERVER.replace(
            "cookie-key: { value: development-cookie-key-of-at-least-32-bytes }",
            "cookie-key: { vault: { address: 'https://kynes-user:hunter2-password@other.example.com', path: a, key: b } }",
        ),
    );
    let problems = clean(fixture.server_problems().join("\n"));
    assert!(problems.contains("reads from OpenBao at https://<redacted>@other.example.com/"), "{problems}");

    // Every other URL setting is shown without it too.
    let fixture = Fixture::new();
    fixture.write("etc/client.yml", "service-url: https://kynes-user:hunter2-password@kynes.example.com\n");
    let (_, effective) = load(Mode::Client, &fixture.inputs).unwrap_or_else(|problems| panic!("{problems}"));
    assert_eq!(clean(effective.redacted()["service-url"].to_string()), "\"https://<redacted>@kynes.example.com/\"");
}

#[tokio::test]
async fn a_failed_request_to_openbao_does_not_repeat_the_address_s_credentials_or_query() {
    // A server that promises a longer body than it sends.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let cut_short = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{").unwrap();
    });
    // Nothing listens on port 1.
    for (port, expected) in [(1, "cannot reach OpenBao"), (cut_short, "cannot read OpenBao's response")] {
        let address = VaultAddress::parse(&format!("http://kynes-user:hunter2-password@127.0.0.1:{port}/?token=hunter2-query")).unwrap();
        let connection = VaultConnection { address, namespace: None, ca_file: None, auth: VaultAuth::None };
        let error = connection.client().unwrap().get_kv(None, "secret", "a").await.unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("hunter2") && !error.contains("kynes-user"), "{error}");
    }
}

#[test]
fn a_secret_from_openbao_inherits_the_top_level_connection_only_for_the_same_server() {
    let fixture = Fixture::new();
    fixture.write(
        "etc/server.yml",
        &format!("{SERVER}  namespace: team\n  ca-file: /etc/ssl/bao.pem\n").replace(
            "cookie-key: { value: development-cookie-key-of-at-least-32-bytes }",
            "cookie-key: { vault: { path: kynes/service, key: cookie-key } }",
        ),
    );
    let config = fixture.server().unwrap();
    let SecretSource::Vault(read) = &config.cookie_key.source else { panic!("expected an OpenBao source") };
    assert_eq!(read.connection.address.to_string(), "https://bao.example.com:8200/");
    assert_eq!(read.connection.namespace.as_deref(), Some("team"));
    assert_eq!(read.connection.ca_file, Some(PathBuf::from("/etc/ssl/bao.pem")));
    assert!(matches!(read.connection.auth, VaultAuth::AppRole { .. }));
    assert_eq!((read.mount.as_str(), read.path.as_str(), read.key.as_str()), ("secret", "kynes/service", "cookie-key"));

    fixture.write(
        "etc/server.yml",
        &SERVER.replace(
            "cookie-key: { value: development-cookie-key-of-at-least-32-bytes }",
            "cookie-key: { vault: { address: 'unix:///run/agent.sock', path: kynes/service, key: cookie-key } }",
        ),
    );
    assert_problem(&fixture.server_problems(), &["cookie-key.vault", "unix:///run/agent.sock", "no `auth` applies"]);

    fixture.write(
        "etc/server.yml",
        &SERVER.replace(
            "cookie-key: { value: development-cookie-key-of-at-least-32-bytes }",
            "cookie-key: { vault: { address: 'unix:///run/agent.sock', path: kynes/service, key: cookie-key, auth: { mode: none } } }",
        ),
    );
    let config = fixture.server().unwrap();
    let SecretSource::Vault(read) = &config.cookie_key.source else { panic!("expected an OpenBao source") };
    assert!(matches!(read.connection.auth, VaultAuth::None));
}

#[test]
fn an_auth_mode_s_fields_are_checked_against_that_mode() {
    let fixture = Fixture::new();
    fixture.write(
        "etc/server.yml",
        &SERVER.replace(
            "auth: { mode: approle, role-id: kynes-role, secret-id: { file: secret-id } }",
            "auth: { mode: token, role-id: kynes-role }",
        ),
    );
    let problems = fixture.server_problems();
    assert_problem(&problems, &["vault.auth", "token"]);
    assert_problem(&problems, &["vault.auth", "role-id"]);
    assert!(!problems.iter().any(|problem| problem.contains("kynes-role")), "{problems:?}");

    fixture.write(
        "etc/server.yml",
        &SERVER.replace("auth: { mode: approle, role-id: kynes-role, secret-id: { file: secret-id } }", "auth: { mode: kerberos }"),
    );
    assert_problem(&fixture.server_problems(), &["vault.auth.mode"]);
    fixture.write(
        "etc/server.yml",
        &SERVER.replace("auth: { mode: approle, role-id: kynes-role, secret-id: { file: secret-id } }", "auth: { token: { file: x } }"),
    );
    assert_problem(&fixture.server_problems(), &["vault.auth", "mode"]);
}

#[test]
fn openbao_credentials_cannot_come_from_openbao() {
    let fixture = Fixture::new();
    fixture.write("etc/server.yml", &SERVER.replace("secret-id: { file: secret-id }", "secret-id: { vault: { path: a, key: b } }"));
    assert_problem(&fixture.server_problems(), &["vault.auth"]);
}

#[test]
fn a_unix_socket_address_needs_a_path() {
    let mut fixture = Fixture::new();
    fixture.write("etc/server.yml", SERVER);
    fixture.env("KYNES_VAULT_ADDRESS", "unix://");
    assert_problem(&fixture.server_problems(), &["vault.address", "KYNES_VAULT_ADDRESS"]);
}
