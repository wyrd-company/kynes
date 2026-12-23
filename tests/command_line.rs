//! `kynes verify`, `kynes attenuate`, `kynes whoami` and `kynes skill`, run
//! as a holder runs them, against a stand-in for the service's public
//! endpoints. Also the validation criteria of
//! `docs/specifications/command-line.yml`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use biscuit_auth::{Biscuit, BlockBuilder, UnverifiedBiscuit};
use kynes::token::{self, Context, Delegation, GrantEntry, Identity, Keep, PrivateKey, Token, TokenRequest};
use serde_json::{Value, json};
use time::OffsetDateTime;

const CLI_JSON: &str = "docs/specifications/command-line.cli.json";
const RESULT_SCHEMA: &str = include_str!("../docs/specifications/token.schema.json");

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

// A stand-in for the service's public endpoints.

/// Answers HTTP requests from a table of paths, on a thread, and records
/// each path asked for (and optional last POST body). Stops when dropped.
struct StandIn {
    url: String,
    routes: Arc<Mutex<BTreeMap<String, (u16, String)>>>,
    requests: Arc<Mutex<Vec<String>>>,
    last_body: Arc<Mutex<Option<String>>>,
    listener: Option<std::thread::JoinHandle<()>>,
    address: std::net::SocketAddr,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl StandIn {
    fn start() -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let routes: Arc<Mutex<BTreeMap<String, (u16, String)>>> = Arc::default();
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let last_body: Arc<Mutex<Option<String>>> = Arc::default();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (thread_routes, thread_requests, thread_body, thread_stop) =
            (routes.clone(), requests.clone(), last_body.clone(), stop.clone());
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if thread_stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                answer(stream, &thread_routes, &thread_requests, &thread_body);
            }
        });
        StandIn { url: format!("http://{address}"), routes, requests, last_body, listener: Some(handle), address, stop }
    }

    fn route(&self, path: &str, status: u16, body: Value) {
        self.routes.lock().unwrap().insert(path.to_owned(), (status, body.to_string()));
    }

    fn publish(&self, operator: &str, key: &PrivateKey) {
        self.route(
            &format!("/api/public/operators/{operator}"),
            200,
            json!({ "operator": operator, "public-key": key.public().to_string() }),
        );
    }

    fn revoke(&self, ids: &[&str]) {
        self.route("/api/public/revocations", 200, json!({ "revoked": ids }));
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    fn last_body(&self) -> Option<Value> {
        self.last_body.lock().unwrap().as_deref().and_then(|body| serde_json::from_str(body).ok())
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(handle) = self.listener.take() {
            let _ = handle.join();
        }
    }
}

fn answer(
    mut stream: TcpStream,
    routes: &Mutex<BTreeMap<String, (u16, String)>>,
    requests: &Mutex<Vec<String>>,
    last_body: &Mutex<Option<String>>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() || request_line.is_empty() {
        return;
    }
    let mut content_length: usize = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    if content_length > 0 {
        let mut buf = vec![0u8; content_length];
        if std::io::Read::read_exact(&mut reader, &mut buf).is_ok() {
            *last_body.lock().unwrap() = Some(String::from_utf8_lossy(&buf).into_owned());
        }
    }
    let path = request_line.split_whitespace().nth(1).unwrap_or_default().to_owned();
    requests.lock().unwrap().push(path.clone());
    let (status, body) = routes
        .lock()
        .unwrap()
        .get(&path)
        .cloned()
        .unwrap_or((404, json!({ "code": "not-found", "message": "No such thing." }).to_string()));
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// An address on which nothing listens.
fn unreachable_url() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{address}")
}

// Tokens.

const SUBJECT: &str = "t3-thread:lead";
const HELPER: &str = "t3-thread:helper";

fn id(text: &str) -> Identity {
    text.parse().unwrap()
}

fn entry(text: &str, delegable: bool) -> GrantEntry {
    GrantEntry { grant: text.parse().unwrap(), delegable }
}

/// The issue's acceptance scenario's token, for `subject`, signed by `key`.
fn release_night(key: &PrivateKey, subject: &str, now: OffsetDateTime, expires: Option<OffsetDateTime>) -> Token {
    let request = TokenRequest {
        label: "Kynes release night".to_owned(),
        subject: id(subject),
        operator_choice: Some(true),
        grants: vec![entry("merge=wyrd-company/kynes", true), entry("release=wyrd-company/kynes", false)],
        directives: vec!["Do not merge until CI is green".to_owned()],
        expires,
    };
    token::issue(&request, "boblangley", key, now).unwrap()
}

fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

fn hours(count: i64) -> time::Duration {
    time::Duration::hours(count)
}

/// A token signed from Datalog as is, for content Kynes never writes.
fn raw(key: &PrivateKey, source: &str) -> String {
    let biscuit = Biscuit::builder().code(source).and_then(|builder| builder.build(key)).unwrap();
    format!("kynes.boblangley.{}", biscuit.to_base64().unwrap())
}

/// `token` with a block written in Datalog appended, as anyone holding a copy can.
fn append(token: &str, source: &str) -> String {
    let biscuit = token.splitn(3, '.').nth(2).unwrap();
    let appended =
        UnverifiedBiscuit::from_base64(biscuit).and_then(|biscuit| biscuit.append(BlockBuilder::new().code(source).unwrap())).unwrap();
    format!("kynes.boblangley.{}", appended.to_base64().unwrap())
}

fn delegate(token: &str, key: &PrivateKey, from: &str, to: &str, keep: Keep, seal: bool) -> String {
    let keys = std::collections::HashMap::from([("boblangley".to_owned(), key.public())]);
    let context = Context { now: now(), keys: &keys, revoked: None, holder: Some(vec![id(from)]), asked: Vec::new() };
    let delegation = Delegation { to: id(to), keep, directives: Vec::new(), expires: None, seal };
    token::delegate(token, &delegation, &context).unwrap().to_string()
}

// Running the binary.

/// The binary in a directory of its own, with a clean environment and a
/// client configuration that points at `service`.
struct Client {
    dir: tempfile::TempDir,
    env: BTreeMap<String, String>,
}

impl Client {
    fn new(service: &str) -> Client {
        Client::with_config(&format!("service-url: {service}\n"))
    }

    fn with_config(config: &str) -> Client {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("client.yml"), config).unwrap();
        let env = BTreeMap::from([("KYNES_CONFIG".to_owned(), dir.path().join("client.yml").to_string_lossy().into_owned())]);
        Client { dir, env }
    }

    fn env(mut self, name: &str, value: &str) -> Client {
        self.env.insert(name.to_owned(), value.to_owned());
        self
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
        command
            .args(args)
            .env_clear()
            .env("HOME", self.dir.path())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(&self.env)
            .current_dir(self.dir.path())
            .stdin(Stdio::null());
        command
    }

    /// Runs `kynes` with `token` in `KYNES_TOKEN`.
    fn run(&self, token: &str, args: &[&str]) -> Output {
        self.command(args).env("KYNES_TOKEN", token).output().unwrap()
    }
}

fn json_of(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {}", text(&output.stdout)))
}

fn first_line(output: &Output) -> String {
    text(&output.stdout).lines().next().unwrap_or_default().to_owned()
}

/// Asserts the process exited with `code`, showing its output when not.
#[track_caller]
fn assert_exit(output: &Output, code: i32) {
    assert_eq!(output.status.code(), Some(code), "stdout:\n{}\nstderr:\n{}", text(&output.stdout), text(&output.stderr));
}

fn check_result_schema(result: &Value) {
    let schema: Value = serde_json::from_str(RESULT_SCHEMA).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator.iter_errors(result).map(|error| error.to_string()).collect();
    assert!(errors.is_empty(), "the result does not validate against token.schema.json: {errors:?}\n{result}");
}

// Validation criterion 1: the binary and command-line.cli.json agree.

#[test]
fn command_line_cli_json_is_what_the_binary_accepts() {
    let path = repository().join(CLI_JSON);
    let generated = kynes::cli::spec::spec_text();
    if std::env::var_os("KYNES_BLESS").is_some() {
        let staged = path.with_extension("json.new");
        std::fs::write(&staged, &generated).unwrap();
        std::fs::rename(&staged, &path).unwrap();
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == generated,
        "{CLI_JSON} differs from the command line's definitions. If the change to the command line is intended, run \
         `KYNES_BLESS=1 cargo test --test command_line` and review the file's diff."
    );

    // The binary's help shows the same commands, flags and exit codes.
    let spec: Value = serde_json::from_str(&committed).unwrap();
    let mut checked = 0;
    for command in spec["commands"].as_array().unwrap() {
        check_help(command, &mut Vec::new(), &mut checked);
    }
    assert!(checked >= 7, "only {checked} commands were checked");
}

/// `--name` or `-n`.
fn is_flag(word: &str) -> bool {
    let name = word.strip_prefix("--").or_else(|| word.strip_prefix('-')).unwrap_or_default();
    name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn check_help(command: &Value, path: &mut Vec<String>, checked: &mut usize) {
    path.push(command["name"].as_str().unwrap().to_owned());
    let mut args: Vec<&str> = path.iter().map(String::as_str).collect();
    args.push("--help");
    let output = Command::new(env!("CARGO_BIN_EXE_kynes")).args(&args).env_clear().output().unwrap();
    assert_exit(&output, 0);
    let help = text(&output.stdout);

    // Every flag spelling at the start of an option's line.
    let mut shown: Vec<String> = help
        .lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with('-'))
        .flat_map(|line| line.split([',', ' ']).filter(|word| is_flag(word)).map(str::to_owned).collect::<Vec<_>>())
        .collect();
    shown.sort();
    let mut expected: Vec<String> = command["options"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|option| option["flags"].as_array().unwrap().iter().map(|flag| flag.as_str().unwrap().to_owned()))
        .collect();
    expected.sort();
    assert_eq!(shown, expected, "the flags of `kynes {}`", path.join(" "));

    if let Some(codes) = command["output"]["exit-codes"].as_array() {
        let section = help.split("Exit codes:\n").nth(1).unwrap_or_else(|| panic!("`kynes {}` lists no exit codes", path.join(" ")));
        let listed: Vec<String> = section.lines().map(|line| line.trim().to_owned()).filter(|line| !line.is_empty()).collect();
        let expected: Vec<String> = codes.iter().map(|code| format!("{}  {}", code["code"], code["meaning"].as_str().unwrap())).collect();
        assert_eq!(listed, expected, "the exit codes of `kynes {}`", path.join(" "));
    }
    *checked += 1;
    for sub in command["subcommands"].as_array().into_iter().flatten() {
        check_help(sub, path, checked);
    }
    path.pop();
}

// Validation criterion 3: no command accepts a token as an argument or flag value.

#[test]
fn no_command_accepts_a_token_as_an_argument_or_a_flag_value() {
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(repository().join(CLI_JSON)).unwrap()).unwrap();
    fn walk(command: &Value, found: &mut Vec<String>) {
        let name = command["name"].as_str().unwrap();
        if command.get("positional-arguments").is_some() {
            found.push(format!("{name} takes a positional argument"));
        }
        for option in command["options"].as_array().into_iter().flatten() {
            let option_name = option["name"].as_str().unwrap();
            // A Kynes token's flags are `--token...`; `--vault-auth-token-*` is OpenBao's.
            let names_a_token = option_name == "token" || option_name.starts_with("token-");
            if option["kind"] == "option" && names_a_token && option["value"]["type"] != "path" {
                found.push(format!("{name} --{option_name} takes a value"));
            }
        }
        for sub in command["subcommands"].as_array().into_iter().flatten() {
            walk(sub, found);
        }
    }
    let mut found = Vec::new();
    for command in spec["commands"].as_array().unwrap() {
        walk(command, &mut found);
    }
    assert!(found.is_empty(), "{found:?}");

    // And the binary refuses one.
    let key = PrivateKey::new();
    let token = release_night(&key, SUBJECT, now(), None);
    let client = Client::new(&unreachable_url());
    for args in [
        vec!["verify", token.as_str()],
        vec!["verify", "--token", token.as_str()],
        vec!["verify", "--token-file", "missing", token.as_str()],
        vec!["attenuate", "--to", HELPER, token.as_str()],
        vec!["attenuate", "--to", HELPER, "--token", token.as_str()],
        vec!["whoami", token.as_str()],
        vec!["skill", token.as_str()],
    ] {
        let output = client.command(&args).output().unwrap();
        assert_exit(&output, 2);
    }
}

// Validation criterion 2: each failure reason exits 1 and is named in the
// text and the JSON result; a valid token that lacks a grant exits 4.

#[test]
fn every_reason_a_token_is_invalid_exits_1_and_is_named_in_text_and_json() {
    let key = PrivateKey::new();
    let other = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let client = Client::new(&service.url);
    let now = now();

    let valid = release_night(&key, SUBJECT, now, Some(now + hours(24)));
    let revoked = release_night(&key, SUBJECT, now, Some(now + hours(24)));
    service.revoke(&[revoked.revocation_id()]);
    let cases: Vec<(&str, String)> = vec![
        ("malformed", "kynes.boblangley.not-a-biscuit".to_owned()),
        ("unknown-operator", valid.as_str().replace("kynes.boblangley.", "kynes.carol.")),
        ("bad-signature", release_night(&other, SUBJECT, now, None).to_string()),
        (
            "unsupported-version",
            raw(
                &key,
                r#"kynes(2); issuer("boblangley"); label("From the future"); issued(2026-06-01T11:00:00Z); subject("t3-thread", "lead");"#,
            ),
        ),
        ("expired", release_night(&key, SUBJECT, now - hours(48), Some(now - hours(24))).to_string()),
        ("revoked", revoked.to_string()),
        ("broken-chain", append(valid.as_str(), r#"delegation("t3-thread", "stranger", "t3-thread", "lead");"#)),
        ("not-holder", valid.to_string()),
    ];
    for (reason, token) in &cases {
        let holder = if *reason == "not-holder" { HELPER } else { SUBJECT };
        let output = client.run(token, &["verify", "--as", holder]);
        assert_exit(&output, 1);
        assert!(first_line(&output).starts_with(&format!("INVALID ({reason}): ")), "{reason}: {}", text(&output.stdout));
        assert!(text(&output.stderr).contains(&format!("the token is not valid: {reason}: ")), "{reason}: {}", text(&output.stderr));

        let output = client.run(token, &["verify", "--as", holder, "--json"]);
        assert_exit(&output, 1);
        let result = json_of(&output);
        assert_eq!(result["valid"], false, "{reason}");
        assert_eq!(result["reason"], *reason);
        check_result_schema(&result);
    }

    // The same reasons stop a delegation, and so do the delegation's own.
    let sealed = delegate(valid.as_str(), &key, SUBJECT, HELPER, Keep::All, true);
    let mut refusals: Vec<(&str, String, Vec<&str>)> = cases
        .iter()
        .filter(|(reason, _)| *reason != "not-holder")
        .map(|(reason, token)| (*reason, token.clone(), vec!["--as", SUBJECT]))
        .collect();
    refusals.extend([
        ("not-holder", valid.to_string(), vec!["--as", HELPER]),
        ("grant-not-delegable", valid.to_string(), vec!["--as", SUBJECT, "--keep", "release=wyrd-company/kynes"]),
        ("expiry-too-late", valid.to_string(), vec!["--as", SUBJECT, "--ttl", "2d"]),
        ("sealed", sealed, vec!["--as", HELPER]),
    ]);
    for (reason, token, extra) in &refusals {
        let mut args = vec!["attenuate", "--to", "t3-thread:third"];
        args.extend(extra);
        let output = client.run(token, &args);
        assert_exit(&output, 1);
        assert!(output.stdout.is_empty(), "{reason}: a refused delegation prints no token");
        assert!(text(&output.stderr).contains(&format!("cannot delegate: {reason}: ")), "{reason}: {}", text(&output.stderr));

        args.push("--json");
        let output = client.run(token, &args);
        assert_exit(&output, 1);
        let result = json_of(&output);
        assert_eq!(result["delegated"], false, "{reason}");
        assert_eq!(result["reason"], *reason);
        if !result["verification"].is_null() {
            check_result_schema(&result["verification"]);
        }
    }
}

#[test]
fn a_valid_token_that_lacks_a_grant_asked_about_is_valid_and_exits_4() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let client = Client::new(&service.url);
    let token = release_night(&key, SUBJECT, now(), None);
    let delegated = delegate(token.as_str(), &key, SUBJECT, HELPER, Keep::Only(vec!["merge=wyrd-company/kynes".parse().unwrap()]), false);

    let output =
        client.run(&delegated, &["verify", "--as", HELPER, "--grant", "merge=wyrd-company/kynes", "--grant", "release=wyrd-company/kynes"]);
    assert_exit(&output, 4);
    let stdout = text(&output.stdout);
    assert!(first_line(&output).starts_with("VALID: "), "{stdout}");
    assert!(stdout.contains("\nHELD: merge=wyrd-company/kynes\n"), "{stdout}");
    assert!(stdout.contains("\nNOT HELD: release=wyrd-company/kynes\n"), "{stdout}");
    assert_eq!(text(&output.stderr), "error: not held: release=wyrd-company/kynes\n");

    let output = client.run(&delegated, &["verify", "--as", HELPER, "--grant", "release=wyrd-company/kynes", "--json"]);
    assert_exit(&output, 4);
    let result = json_of(&output);
    assert_eq!(result["valid"], true);
    assert_eq!(result["reason"], Value::Null);
    assert_eq!(result["asked"], json!([{ "name": "release", "value": "wyrd-company/kynes", "held": false }]));
    check_result_schema(&result);

    let output = client.run(&delegated, &["verify", "--as", HELPER, "--grant", "merge=wyrd-company/kynes"]);
    assert_exit(&output, 0);
}

// Public keys and revocation.

#[test]
fn a_reachable_service_gives_the_key_and_the_revoked_list() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&["00ff"]);
    let client = Client::new(&format!("{}/", service.url));
    let token = release_night(&key, SUBJECT, now(), None);

    let output = client.run(token.as_str(), &["verify", "--as", SUBJECT, "--json"]);
    assert_exit(&output, 0);
    let result = json_of(&output);
    assert_eq!(result["revocation-checked"], true);
    assert_eq!(result["holder-checked"], true);
    assert_eq!(service.requests(), ["/api/public/revocations", "/api/public/operators/boblangley"]);

    // A pinned key is used in place of the service's, and the revoked list is still fetched.
    let pinned = PrivateKey::new();
    let client = Client::with_config(&format!("service-url: {}\npinned-keys:\n  boblangley: {}\n", service.url, pinned.public()));
    let output = client.run(token.as_str(), &["verify", "--as", SUBJECT]);
    assert_exit(&output, 1);
    assert!(first_line(&output).starts_with("INVALID (bad-signature)"), "{}", text(&output.stdout));
    let output = client.run(release_night(&pinned, SUBJECT, now(), None).as_str(), &["verify", "--as", SUBJECT]);
    assert_exit(&output, 0);
    assert!(text(&output.stdout).contains("Public key:  pinned in the client configuration."));
    assert_eq!(service.requests().iter().filter(|path| path.contains("operators")).count(), 1);
    assert_eq!(service.requests().iter().filter(|path| path.contains("revocations")).count(), 3);

    // A service that answers but not as the HTTP specification says cannot be used.
    service.route("/api/public/revocations", 500, json!({ "code": "internal", "message": "Oops." }));
    let output = client.run(token.as_str(), &["verify", "--as", SUBJECT]);
    assert_exit(&output, 3);
    assert!(output.stdout.is_empty());
}

#[test]
fn an_unreachable_service_stops_the_check_even_with_a_pinned_key() {
    let key = PrivateKey::new();
    let token = release_night(&key, SUBJECT, now(), None);
    let url = unreachable_url();

    let pinned = Client::with_config(&format!("service-url: {url}\npinned-keys:\n  boblangley: {}\n", key.public()));
    for args in [vec!["verify", "--as", SUBJECT], vec!["attenuate", "--as", SUBJECT, "--to", HELPER]] {
        let command = args[0];
        let output = pinned.run(token.as_str(), &args);
        assert_exit(&output, 3);
        assert!(output.stdout.is_empty(), "{command}");
        let stderr = text(&output.stderr);
        assert!(stderr.contains(&format!("the Kynes service at {url}/api/public/revocations did not answer")), "{stderr}");
        assert!(stderr.contains("--offline"), "{stderr}");
    }

    let unpinned = Client::new(&url);
    let output = unpinned.run(token.as_str(), &["verify", "--as", SUBJECT]);
    assert_exit(&output, 3);
    assert!(text(&output.stderr).contains("did not answer"));
}

#[test]
fn offline_uses_only_pinned_keys_and_says_revocation_was_not_checked() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let token = release_night(&key, SUBJECT, now(), None);
    let config = format!("service-url: {}\npinned-keys:\n  boblangley: {}\n", service.url, key.public());
    let client = Client::with_config(&config);

    let output = client.run(token.as_str(), &["verify", "--as", SUBJECT, "--offline"]);
    assert_exit(&output, 0);
    let line = first_line(&output);
    assert!(line.starts_with("VALID: ") && line.ends_with("Revocation was NOT checked."), "{line}");
    assert!(text(&output.stdout).contains("Not checked: revocation, because the client is offline (--offline)."));
    let output = client.run(token.as_str(), &["verify", "--as", SUBJECT, "--offline", "--json"]);
    assert_exit(&output, 0);
    assert_eq!(json_of(&output)["revocation-checked"], false);

    // The configuration and the environment set it too.
    let output = Client::with_config(&format!("offline: true\n{config}")).run(token.as_str(), &["verify", "--as", SUBJECT]);
    assert_exit(&output, 0);
    let output =
        client.command(&["verify", "--as", SUBJECT]).env("KYNES_TOKEN", token.as_str()).env("KYNES_OFFLINE", "true").output().unwrap();
    assert_exit(&output, 0);

    // Delegating offline works with a pinned key too.
    let output = client.run(token.as_str(), &["attenuate", "--as", SUBJECT, "--to", HELPER, "--offline"]);
    assert_exit(&output, 0);
    assert!(text(&output.stdout).starts_with("kynes.boblangley."));

    // An operator whose key is not pinned cannot be checked offline.
    let output = Client::new(&service.url).run(token.as_str(), &["verify", "--as", SUBJECT, "--offline"]);
    assert_exit(&output, 3);
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("the public key of operator boblangley is not pinned"), "{}", text(&output.stderr));

    assert!(service.requests().is_empty(), "offline made a request: {:?}", service.requests());
}

// The token, the holder and the command line.

#[test]
fn the_token_comes_from_one_source_and_a_flag_wins_over_the_variable() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let client = Client::new(&service.url);
    let token = release_night(&key, SUBJECT, now(), None);
    std::fs::write(client.dir.path().join("token.txt"), format!("  {token}\n\n")).unwrap();

    let output = client.run("kynes.boblangley.garbage", &["verify", "--as", SUBJECT, "--token-file", "token.txt"]);
    assert_exit(&output, 0);

    let mut child = client
        .command(&["verify", "--as", SUBJECT, "--token-stdin"])
        .env("KYNES_TOKEN", "kynes.boblangley.garbage")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{token}").unwrap();
    assert_exit(&child.wait_with_output().unwrap(), 0);

    let output = client.run(&format!("\n{token} \n"), &["verify", "--as", SUBJECT]);
    assert_exit(&output, 0);

    let output = client.command(&["verify", "--as", SUBJECT]).output().unwrap();
    assert_exit(&output, 2);
    assert!(text(&output.stderr).contains("no token was given: set KYNES_TOKEN"));

    let output = client.command(&["verify", "--token-file", "token.txt", "--token-stdin"]).output().unwrap();
    assert_exit(&output, 2);
    let output = client.command(&["verify", "--token-file", "missing.txt"]).output().unwrap();
    assert_exit(&output, 2);
    assert!(text(&output.stderr).contains("cannot read the token file missing.txt"));
}

#[test]
fn the_holder_is_detected_from_the_environment_and_as_replaces_it() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let token = release_night(&key, "dagu-workflow:nightly", now(), None);
    let client = Client::new(&service.url).env("T3CODE_THREAD_ID", "other").env("DAG_NAME", "nightly").env("DAG_RUN_ID", "r1");

    let output = client.run(token.as_str(), &["verify"]);
    assert_exit(&output, 0);
    assert!(first_line(&output).contains("you hold it as dagu-workflow:nightly"), "{}", first_line(&output));

    let output = client.run(token.as_str(), &["verify", "--as", "t3-thread:other"]);
    assert_exit(&output, 1);
    assert!(first_line(&output).starts_with("INVALID (not-holder)"));

    let output = client.run(token.as_str(), &["verify", "--no-holder", "--json"]);
    assert_exit(&output, 0);
    assert_eq!(json_of(&output)["holder-checked"], false);
    let output = client.run(token.as_str(), &["verify", "--no-holder"]);
    assert!(text(&output.stdout).contains("Not checked: whether you hold it, because --no-holder was given."));

    // The delegation names the run, not the workflow.
    let output = client.run(token.as_str(), &["attenuate", "--to", HELPER, "--keep-all"]);
    assert_exit(&output, 0);
    let delegated = text(&output.stdout).trim().to_owned();
    let output = client.run(&delegated, &["verify", "--as", HELPER, "--json"]);
    assert_exit(&output, 0);
    assert_eq!(json_of(&output)["delegations"][0]["from"], "dagu-run:nightly/r1");

    // An identity that does not parse is a command-line error.
    for bad in ["thread:x", "t3-thread:", "dagu-run:nightly"] {
        assert_exit(&client.run(token.as_str(), &["verify", "--as", bad]), 2);
    }
    assert_exit(&client.run(token.as_str(), &["verify", "--as", SUBJECT, "--no-holder"]), 2);

    // With no identity, verify skips the holder rule and attenuate stops.
    let bare = Client::new(&service.url);
    let output = bare.run(token.as_str(), &["verify"]);
    assert_exit(&output, 0);
    assert!(
        text(&output.stdout).contains("Not checked: whether you hold it, because no holder identity was detected; pass --as <kind>:<id>.")
    );
    let output = bare.run(token.as_str(), &["attenuate", "--to", HELPER]);
    assert_exit(&output, 2);
    assert!(text(&output.stderr).contains("pass --as <kind>:<id>"), "{}", text(&output.stderr));
    assert!(output.stdout.is_empty());
}

#[test]
fn attenuate_prints_the_new_token_alone() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let client = Client::new(&service.url);
    let token = release_night(&key, SUBJECT, now(), Some(now() + hours(24)));

    let output = client.run(
        token.as_str(),
        &[
            "attenuate",
            "--as",
            SUBJECT,
            "--to",
            HELPER,
            "--keep",
            "merge=wyrd-company/kynes",
            "--ttl",
            "2h",
            "--directive",
            "Report back to lead",
            "--seal",
        ],
    );
    assert_exit(&output, 0);
    let stdout = text(&output.stdout);
    assert_eq!(stdout.lines().count(), 1);
    let delegated = stdout.trim();

    let output = client.run(delegated, &["verify", "--as", HELPER, "--json"]);
    assert_exit(&output, 0);
    let result = json_of(&output);
    assert_eq!(result["grants"], json!([{ "name": "merge", "value": "wyrd-company/kynes", "delegable": true }]));
    assert_eq!(result["sealed"], true);
    assert_eq!(result["directives"][1], json!({ "text": "Report back to lead", "by": SUBJECT }));
    let expires = OffsetDateTime::parse(result["expires"].as_str().unwrap(), &time::format_description::well_known::Rfc3339).unwrap();
    assert!((expires - (now() + hours(2))).abs() < time::Duration::minutes(1), "{expires}");

    let output = client.run(token.as_str(), &["attenuate", "--as", SUBJECT, "--to", HELPER, "--json"]);
    assert_exit(&output, 0);
    let result = json_of(&output);
    assert_eq!(result["delegated"], true);
    let output = client.run(result["token"].as_str().unwrap(), &["verify", "--as", HELPER, "--json"]);
    assert_eq!(json_of(&output)["grants"], json!([]));

    for bad in [
        vec!["--ttl", "0m"],
        vec!["--ttl", "2w"],
        vec!["--keep", "merge"],
        vec!["--keep-all", "--keep", "merge=x"],
        vec!["--directive", ""],
    ] {
        let mut args = vec!["attenuate", "--as", SUBJECT, "--to", HELPER];
        args.extend(bad);
        assert_exit(&client.run(token.as_str(), &args), 2);
    }
    assert_exit(&client.run(token.as_str(), &["attenuate", "--as", SUBJECT]), 2);
}

#[test]
fn text_from_a_token_cannot_fake_a_line_of_the_result() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let client = Client::new(&service.url);
    let request = TokenRequest {
        label: "Night\nVALID: forged".to_owned(),
        subject: id("other:a\nb"),
        operator_choice: None,
        grants: vec![entry("release=x\nHELD: release=y", false)],
        directives: vec!["one\n  - \"two\" (from the operator, boblangley)".to_owned()],
        expires: None,
    };
    let token = token::issue(&request, "boblangley", &key, now()).unwrap();
    let output = client.run(token.as_str(), &["verify", "--no-holder"]);
    assert_exit(&output, 0);
    let stdout = text(&output.stdout);
    assert!(stdout.contains(r#"Label:       "Night\nVALID: forged""#), "{stdout}");
    assert!(stdout.contains(r#"  - release="x\nHELD: release=y" (may not be passed on)"#), "{stdout}");
    assert!(stdout.contains(r#"Issued to:   "other:a\nb""#), "{stdout}");
    assert!(stdout.contains(r#"  - "one\n  - \"two\" (from the operator, boblangley)" (from the operator, boblangley)"#), "{stdout}");
    assert_eq!(stdout.lines().filter(|line| line.starts_with("VALID") || line.starts_with("HELD")).count(), 1, "{stdout}");
}

// whoami and skill.

#[test]
fn whoami_prints_the_detected_identities() {
    let client = Client::new("http://unused.invalid").env("T3CODE_THREAD_ID", "abc").env("DAG_NAME", "nightly").env("DAG_RUN_ID", "r1");
    let output = client.command(&["whoami"]).output().unwrap();
    assert_exit(&output, 0);
    assert_eq!(text(&output.stdout), "t3-thread:abc\ndagu-run:nightly/r1\n");
    let output = client.command(&["whoami", "--json"]).output().unwrap();
    assert_eq!(json_of(&output), json!({ "identities": ["t3-thread:abc", "dagu-run:nightly/r1"] }));

    let output = Client::new("http://unused.invalid").command(&["whoami"]).output().unwrap();
    assert_exit(&output, 0);
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("No holder identity was detected"));
}

#[test]
fn skill_prints_the_skill_that_ships_with_the_binary() {
    let output = Client::new("http://unused.invalid").command(&["skill"]).output().unwrap();
    assert_exit(&output, 0);
    assert_eq!(text(&output.stdout), std::fs::read_to_string(repository().join("skills/kynes/SKILL.md")).unwrap());
}

#[test]
fn health_probes_the_service_and_uses_listen_address_by_default() {
    let service = StandIn::start();
    service.route("/healthz", 200, json!({ "status": "ok" }));
    let client = Client::new(&service.url);

    // Explicit --url passes on 200 {"status":"ok"}.
    let output = client.command(&["health", "--url", &format!("{}/healthz", service.url)]).output().unwrap();
    assert_exit(&output, 0);

    // Without --url, KYNES_LISTEN_ADDRESS supplies the port to probe on loopback and ignores inherited HTTP proxy settings.
    let port = service.url.rsplit(':').next().unwrap();
    let output = client
        .command(&["health"])
        .env("KYNES_LISTEN_ADDRESS", format!("0.0.0.0:{port}"))
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("http_proxy", "http://127.0.0.1:1")
        .output()
        .unwrap();
    assert_exit(&output, 0);

    // HTTP 200 with a non-"ok" status exits 1.
    service.route("/healthz", 200, json!({ "status": "down" }));
    let output = client.command(&["health", "--url", &format!("{}/healthz", service.url)]).output().unwrap();
    assert_exit(&output, 1);
    assert!(text(&output.stderr).contains("down"));

    // 503 unhealthy exits 1.
    service.route("/healthz", 503, json!({ "code": "custody-unavailable", "message": "Unavailable." }));
    let output = client.command(&["health", "--url", &format!("{}/healthz", service.url)]).output().unwrap();
    assert_exit(&output, 1);
    assert!(text(&output.stderr).contains("503"));

    // Unreachable URL exits 1.
    let output = client.command(&["health", "--url", &format!("{}/healthz", unreachable_url())]).output().unwrap();
    assert_exit(&output, 1);

    // Invalid URL exits 2.
    let output = client.command(&["health", "--url", "not-a-url"]).output().unwrap();
    assert_exit(&output, 2);
}

#[test]
fn request_submits_a_token_request_and_reports_errors() {
    let service = StandIn::start();
    let req_id = "0123456789abcdef0123456789abcdef";
    let review_url = format!("{}/requests/{req_id}", service.url);
    service.route(
        "/api/public/token-requests",
        201,
        json!({
            "id": req_id,
            "status": "pending",
            "created-at": "2026-12-23T08:00:00Z",
            "review-url": review_url,
        }),
    );

    // Detects subject from T3CODE_THREAD_ID and submits grants, directives, operator choice, and TTL.
    let client = Client::new(&service.url).env("T3CODE_THREAD_ID", "lead-1");
    let output = client
        .command(&[
            "request",
            "--label",
            "Release 0.2.0",
            "--operator-choice-delegable",
            "--delegable-grant",
            "merge=wyrd-company/kynes",
            "--grant",
            "release=wyrd-company/kynes",
            "--directive",
            "CI must be green",
            "--ttl",
            "24h",
        ])
        .output()
        .unwrap();
    assert_exit(&output, 0);
    let stdout = text(&output.stdout);
    assert!(stdout.contains(req_id), "{stdout}");
    assert!(stdout.contains(&review_url), "{stdout}");
    let sent = service.last_body().unwrap();
    assert_eq!(sent["label"], "Release 0.2.0");
    assert_eq!(sent["subject"], json!({ "kind": "t3-thread", "id": "lead-1" }));
    assert_eq!(sent["operator-choice"], json!({ "delegable": true }));
    assert_eq!(
        sent["grants"],
        json!([
            { "name": "release", "value": "wyrd-company/kynes", "delegable": false },
            { "name": "merge", "value": "wyrd-company/kynes", "delegable": true },
        ])
    );
    assert_eq!(sent["directives"], json!(["CI must be green"]));
    assert!(sent["expires-at"].as_str().is_some());

    // --json prints the response JSON cleanly.
    let output = client.command(&["request", "--label", "JSON check", "--as", "other:x", "--json"]).output().unwrap();
    assert_exit(&output, 0);
    let parsed = json_of(&output);
    assert_eq!(parsed["id"], req_id);
    assert_eq!(parsed["review-url"], review_url);

    // Missing subject identity or ambiguous multiple identities exit 2.
    let bare = Client::new(&service.url);
    assert_exit(&bare.command(&["request", "--label", "Missing id"]).output().unwrap(), 2);
    let both = Client::new(&service.url).env("T3CODE_THREAD_ID", "t1").env("DAG_NAME", "d").env("DAG_RUN_ID", "r1");
    assert_exit(&both.command(&["request", "--label", "Ambiguous"]).output().unwrap(), 2);

    // --offline and invalid grant usage exit 2.
    assert_exit(&client.command(&["request", "--label", "Offline", "--offline"]).output().unwrap(), 2);
    assert_exit(&client.command(&["request", "--label", "Op grant", "--grant", "operator=alice"]).output().unwrap(), 2);
    assert_exit(&client.command(&["request", "--label", "Dup", "--grant", "merge=a", "--delegable-grant", "merge=a"]).output().unwrap(), 2);

    // Service 422 exits 1 with field and reason.
    service.route(
        "/api/public/token-requests",
        422,
        json!({ "code": "invalid-request", "field": "label", "message": "the label is empty" }),
    );
    let output = client.command(&["request", "--label", "Rejected"]).output().unwrap();
    assert_exit(&output, 1);
    assert!(text(&output.stderr).contains("label"));

    // Unreachable service exits 3 and never echoes credentials from service-url on stderr.
    let offline_svc = Client::new(&unreachable_url()).env("T3CODE_THREAD_ID", "lead-1");
    assert_exit(&offline_svc.command(&["request", "--label", "Unreachable"]).output().unwrap(), 3);

    let creds = Client::new("http://fixture:fake-password@127.0.0.1:1")
        .command(&["request", "--as", "other:x", "--label", "demo"])
        .output()
        .unwrap();
    assert_exit(&creds, 3);
    let stderr = text(&creds.stderr);
    assert!(!stderr.contains("fixture") && !stderr.contains("fake-password"), "credentials leaked on stderr: {stderr}");
}

// The issue's acceptance scenario, as far as the command line goes.

#[test]
fn the_acceptance_scenario_runs_through_the_command_line() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let token = release_night(&key, SUBJECT, now(), Some(now() + hours(24)));
    let lead = Client::new(&service.url).env("T3CODE_THREAD_ID", "lead");
    let helper = Client::new(&service.url).env("T3CODE_THREAD_ID", "helper");

    let output = lead.run(token.as_str(), &["verify"]);
    assert_exit(&output, 0);
    let first = text(&output.stdout);
    for line in [
        "VALID: this token carries operator boblangley's authority, and you hold it as t3-thread:lead.",
        "Operator:    boblangley signed this token; what it grants is boblangley's word.",
        "  - operator=boblangley (may be passed on)",
        "  - merge=wyrd-company/kynes (may be passed on)",
        "  - release=wyrd-company/kynes (may not be passed on)",
        "  - \"Do not merge until CI is green\" (from the operator, boblangley)",
    ] {
        assert!(first.lines().any(|candidate| candidate == line), "missing {line:?} in\n{first}");
    }
    assert!(first.contains("Expires:     ") && first.contains("(in 23h 59m)."), "{first}");

    let output = lead.run(token.as_str(), &["attenuate", "--to", HELPER, "--keep", "merge=wyrd-company/kynes", "--ttl", "2h"]);
    assert_exit(&output, 0);
    let delegated = text(&output.stdout).trim().to_owned();

    let output = helper.run(&delegated, &["verify", "--grant", "merge=wyrd-company/kynes"]);
    assert_exit(&output, 0);
    let second = text(&output.stdout);
    assert!(
        second.contains("  1. t3-thread:lead delegated to t3-thread:helper, passing on merge=wyrd-company/kynes, expiring at "),
        "{second}"
    );
    let asks = helper.run(&delegated, &["verify", "--grant", "release=wyrd-company/kynes"]);
    assert_exit(&asks, 4);

    service.revoke(&[token.revocation_id()]);
    let mut revoked = Vec::new();
    for (client, token) in [(&lead, token.as_str()), (&helper, delegated.as_str())] {
        let output = client.run(token, &["verify"]);
        assert_exit(&output, 1);
        assert!(first_line(&output).starts_with("INVALID (revoked): operator boblangley revoked it"), "{}", first_line(&output));
        assert!(!text(&output.stdout).contains("Not checked"), "a rule that was not reached is not reported as skipped");
        revoked.push(output);
    }

    // `KYNES_SCENARIO_OUTPUT=<dir>` keeps what each verification printed, as evidence.
    if let Some(dir) = std::env::var_os("KYNES_SCENARIO_OUTPUT").map(PathBuf::from) {
        let both = |output: &Output| [output.stdout.clone(), b"--- standard error ---\n".to_vec(), output.stderr.clone()].concat();
        std::fs::write(dir.join("1-first-thread-verifies.txt"), &first).unwrap();
        std::fs::write(dir.join("2-second-thread-verifies-merge.txt"), &second).unwrap();
        std::fs::write(dir.join("3-second-thread-asks-for-release.txt"), both(&asks)).unwrap();
        std::fs::write(dir.join("4-first-thread-after-revocation.txt"), both(&revoked[0])).unwrap();
        std::fs::write(dir.join("5-second-thread-after-revocation.txt"), both(&revoked[1])).unwrap();
    }
}
