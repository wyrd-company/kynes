//! `kynes verify`, `kynes attenuate`, `kynes whoami` and `kynes skill`, run
//! as a holder runs them, against a stand-in for the service's public
//! endpoints. Also the validation criteria of
//! `docs/specifications/command-line.yml`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use biscuit_auth::{Biscuit, BlockBuilder, UnverifiedBiscuit};
use kynes::token::{self, Context, Delegation, GrantEntry, Identity, Keep, PrivateKey, Token, TokenRequest};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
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
/// each path asked for, with the request's headers (and optional last POST
/// body). Stops when dropped.
struct StandIn {
    url: String,
    routes: Arc<Mutex<BTreeMap<String, (u16, String)>>>,
    /// Where a route with a redirect status sends the client.
    location: Arc<Mutex<String>>,
    requests: Arc<Mutex<Vec<String>>>,
    /// The headers of each request, as they were sent.
    heads: Arc<Mutex<Vec<String>>>,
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
        let (location, heads): (Arc<Mutex<String>>, Arc<Mutex<Vec<String>>>) = Default::default();
        let last_body: Arc<Mutex<Option<String>>> = Arc::default();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (thread_routes, thread_requests, thread_body, thread_stop) =
            (routes.clone(), requests.clone(), last_body.clone(), stop.clone());
        let (thread_location, thread_heads) = (location.clone(), heads.clone());
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if thread_stop.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                answer(stream, &thread_routes, &thread_location, &thread_requests, &thread_heads, &thread_body);
            }
        });
        StandIn { url: format!("http://{address}"), routes, location, requests, heads, last_body, listener: Some(handle), address, stop }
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

    /// Accepts every request an agent submits. [`answer`] puts the request's own id in place of [`REQUEST_ID`].
    fn accept_requests(&self) {
        self.route(
            "/api/agent/requests",
            201,
            json!({
                "id": REQUEST_ID,
                "status": "pending",
                "created-at": "2026-12-23T08:00:00Z",
                "review-url": format!("{}/requests/{REQUEST_ID}", self.url),
            }),
        );
    }

    /// The `Authorization` headers of each request it received.
    fn authorizations(&self) -> Vec<Vec<String>> {
        let value = |line: &str| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("authorization").then(|| value.trim().to_owned())
        };
        self.heads.lock().unwrap().iter().map(|head| head.lines().filter_map(value).collect()).collect()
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
    location: &Mutex<String>,
    requests: &Mutex<Vec<String>>,
    heads: &Mutex<Vec<String>>,
    last_body: &Mutex<Option<String>>,
) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() || request_line.is_empty() {
        return;
    }
    let mut content_length: usize = 0;
    let mut head = String::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        head.push_str(&header);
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
    let id = last_body.lock().unwrap().as_deref().and_then(submitted_id);
    let path = request_line.split_whitespace().nth(1).unwrap_or_default().to_owned();
    requests.lock().unwrap().push(path.clone());
    heads.lock().unwrap().push(head);
    let (status, body) = routes
        .lock()
        .unwrap()
        .get(&path)
        .cloned()
        .unwrap_or((404, json!({ "code": "not-found", "message": "No such thing." }).to_string()));
    let body = if let Some(id) = id { body.replace(REQUEST_ID, &id) } else { body };
    let location = if (300..400).contains(&status) { format!("location: {}\r\n", location.lock().unwrap()) } else { String::new() };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\n{location}content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// The id of the request that a submission's body makes: the start of its pickup hash.
fn submitted_id(body: &str) -> Option<String> {
    let body: Value = serde_json::from_str(body).ok()?;
    Some(body["pickup-hash"].as_str()?[..32].to_owned())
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

    /// The client with an entry for `service` in the user's credentials
    /// file, whose secret is read from `source`.
    fn credentials(self, service: &str, source: &str) -> Client {
        let folder = self.dir.path().join(".config/kynes");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("credentials.yml"), format!("{service}: {{ name: {CLIENT_NAME}, secret: {{ {source} }} }}\n")).unwrap();
        self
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

const REQUEST_ID: &str = "0123456789abcdef0123456789abcdef";
const CLIENT_NAME: &str = "my-workspace";
const CLIENT_SECRET: &str = "hunter2-client-secret-of-32-characters";

/// The configuration source that holds [`CLIENT_SECRET`].
fn literal() -> String {
    format!("value: {CLIENT_SECRET}")
}

/// The `Authorization` header that carries this client's name and secret.
fn client_authorization() -> String {
    format!("Basic {}", STANDARD.encode(format!("{CLIENT_NAME}:{CLIENT_SECRET}")))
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
        // A request id and a team template name both have a grammar that excludes a token.
        let arguments: Vec<&str> =
            command["positional-arguments"].as_array().into_iter().flatten().map(|argument| argument["name"].as_str().unwrap()).collect();
        if !arguments.is_empty() && !matches!((name, arguments.as_slice()), ("collect", ["id"]) | ("templates", ["name"])) {
            found.push(format!("{name} takes the arguments {arguments:?}"));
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
        vec!["collect", token.as_str()],
        vec!["request", "--label", "x", token.as_str()],
        vec!["request", "--template", token.as_str()],
        vec!["templates", token.as_str()],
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
    service.accept_requests();
    let review_url = |id: &str| format!("{}/requests/{id}", service.url);

    // Detects subject from T3CODE_THREAD_ID and submits grants, directives, operator choice, and TTL.
    let client = Client::new(&service.url).credentials(&service.url, &literal()).env("T3CODE_THREAD_ID", "lead-1");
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
    assert_eq!(service.requests(), ["/api/agent/requests"]);
    assert_eq!(service.authorizations(), [[client_authorization()]]);
    let sent = service.last_body().unwrap();
    let id = submitted_id(&sent.to_string()).unwrap();
    let printed = format!("Token request submitted.\nId:         {id}\nStatus:     pending\nReview URL: {}\n", review_url(&id));
    assert_eq!(text(&output.stdout), printed);
    assert_eq!(sent["kind"], "token");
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
    assert_eq!((&sent["lifetime-seconds"], &sent["expires-at"]), (&json!(86_400), &Value::Null), "counted by the service, from signing");

    // --json prints the response JSON cleanly.
    let output = client.command(&["request", "--label", "JSON check", "--as", "other:x", "--json"]).output().unwrap();
    assert_exit(&output, 0);
    // A service from before lifetimes refuses the field, so it is sent only when it is asked for.
    assert_eq!(service.last_body().unwrap().get("lifetime-seconds"), None);
    let id = submitted_id(&service.last_body().unwrap().to_string()).unwrap();
    let expected = json!({ "id": id, "status": "pending", "created-at": "2026-12-23T08:00:00Z", "review-url": review_url(&id) });
    assert_eq!(json_of(&output), expected);

    // Missing subject identity or ambiguous multiple identities exit 2, as invalid grant usage does, and nothing is sent.
    let sent = service.requests().len();
    let bare = Client::new(&service.url).credentials(&service.url, &literal());
    assert_exit(&bare.command(&["request", "--label", "Missing id"]).output().unwrap(), 2);
    let both = bare.env("T3CODE_THREAD_ID", "t1").env("DAG_NAME", "d").env("DAG_RUN_ID", "r1");
    assert_exit(&both.command(&["request", "--label", "Ambiguous"]).output().unwrap(), 2);
    assert_exit(&client.command(&["request", "--label", "Op grant", "--grant", "operator=alice"]).output().unwrap(), 2);
    assert_exit(&client.command(&["request", "--label", "Dup", "--grant", "merge=a", "--delegable-grant", "merge=a"]).output().unwrap(), 2);
    for late in [&["--ttl", "3000000d"], &["--expires-at", "9999-12-31T23:59:59-01:00"], &["--expires-at", "2020-01-01T00:00:00Z"]] {
        assert_exit(&client.command(&[&["request", "--label", "Out of range"], &late[..]].concat()).output().unwrap(), 2);
    }
    assert_eq!(service.requests().len(), sent);

    // Service 422 exits 1 with field and reason.
    service.route("/api/agent/requests", 422, json!({ "code": "invalid-request", "field": "label", "message": "the label is empty" }));
    let output = client.command(&["request", "--label", "Rejected"]).output().unwrap();
    assert_exit(&output, 1);
    assert!(text(&output.stderr).contains("label"));

    // A server error exits 3 with what the service says about it, as a service that cannot be reached does, once the time to try again is over.
    let unavailable = json!({ "code": "client-secret-unavailable", "message": "The client's secret could not be read." });
    service.route("/api/agent/requests", 503, unavailable);
    let output = client.command(&[&["request", "--label", "Unavailable"], ONCE].concat()).output().unwrap();
    assert_exit(&output, 3);
    assert!(text(&output.stderr).contains("The client's secret could not be read."), "{}", text(&output.stderr));
    let url = unreachable_url();
    let unreachable = Client::new(&url).credentials(&url, &literal()).env("T3CODE_THREAD_ID", "lead-1");
    assert_exit(&unreachable.command(&[&["request", "--label", "Unreachable"], ONCE].concat()).output().unwrap(), 3);
}

// The client's credentials: what stops an agent command, and where the secret goes.

/// Ends a command after its first attempt when the service does not answer it, before it tries again.
const ONCE: &[&str] = &["--wait", "--timeout", "1s"];

/// Runs `kynes request` as `client`, which must exit with `code`, and returns
/// what it wrote to standard error. It never prints the secret.
#[track_caller]
fn request_as(client: &Client, args: &[&str], code: i32) -> String {
    let output = client.command(&[&["request", "--as", "other:x", "--label", "demo"], args].concat()).output().unwrap();
    assert_exit(&output, code);
    let printed = format!("{}{}", text(&output.stdout), text(&output.stderr));
    let basic = client_authorization();
    for secret in ["hunter2", &STANDARD.encode(CLIENT_SECRET), basic.strip_prefix("Basic ").unwrap()] {
        assert!(!printed.contains(secret), "the secret was printed: {printed}");
    }
    text(&output.stderr)
}

/// A source whose command leaves the file `secret-was-read` beside the credentials file.
const MARKING: &str = "command: [sh, -c, 'touch secret-was-read; echo hunter2-client-secret-of-32-characters']";

fn secret_was_read(client: &Client) -> bool {
    client.dir.path().join(".config/kynes/secret-was-read").exists()
}

#[test]
fn an_agent_command_exits_2_without_credentials_and_with_refused_ones() {
    let service = StandIn::start();
    service.accept_requests();
    let stderr = request_as(&Client::new(&service.url), &[], 2);
    assert!(stderr.contains(&format!("no credentials for the service at {}", service.url)), "{stderr}");
    assert!(stderr.contains("credentials.yml"), "{stderr}");

    // Credentials that are not valid, or whose secret cannot be read or is too short.
    for (source, says) in [
        ("", "sets no source"),
        ("file: missing", "cannot read the secret file"),
        ("command: [sh, -c, 'exit 3']", "failed"),
        ("value: hunter2-short", "at least 32 are needed"),
    ] {
        let stderr = request_as(&Client::new(&service.url).credentials(&service.url, source), &[], 2);
        assert!(stderr.contains(says), "{source}: {stderr}");
    }
    assert!(service.requests().is_empty(), "nothing was sent: {:?}", service.requests());

    service.route("/api/agent/requests", 401, json!({ "code": "client-unauthorized", "message": "Send the name and secret." }));
    let stderr = request_as(&Client::new(&service.url).credentials(&service.url, &literal()), &[], 2);
    assert!(stderr.contains("refused the credentials of the client my-workspace"), "{stderr}");
    assert_eq!(service.requests().len(), 1);
}

#[test]
fn requesting_a_voucher_requires_client_credentials_and_stops_in_offline_mode() {
    let service = StandIn::start();
    service.accept_requests();
    let args = ["request-voucher", "--label", "Release", "--as", "other:request-test"];
    let bare = Client::new(&service.url);
    let missing = bare.command(&args).output().unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no credentials for the service"));
    assert!(service.requests().is_empty());

    let client = bare.credentials(&service.url, &literal());
    service.route("/api/agent/requests", 401, json!({ "code": "client-unauthorized", "message": "Check the client's credentials." }));
    let refused = client.command(&args).output().unwrap();
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("refused the credentials"));
    assert_eq!(service.requests().len(), 1);
    let offline = client.command(&args).env("KYNES_OFFLINE", "true").output().unwrap();
    assert_eq!(offline.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&offline.stderr).contains("offline"));
    assert_eq!(service.requests().len(), 1);
}

#[test]
fn the_secret_comes_from_a_file_or_a_command_and_the_credentials_file_from_a_flag_or_a_variable() {
    let service = StandIn::start();
    service.accept_requests();
    let from_file = Client::new(&service.url).credentials(&service.url, "file: secret");
    std::fs::write(from_file.dir.path().join(".config/kynes/secret"), format!("{CLIENT_SECRET}\n")).unwrap();
    request_as(&from_file, &[], 0);
    request_as(&Client::new(&service.url).credentials(&service.url, MARKING), &[], 0);

    let named = Client::new(&service.url);
    let entry = |name: &str| format!("{}: {{ name: {name}, secret: {{ {} }} }}\n", service.url, literal());
    std::fs::write(named.dir.path().join("flag.yml"), entry(CLIENT_NAME)).unwrap();
    std::fs::write(named.dir.path().join("variable.yml"), entry("another")).unwrap();
    let named = named.env("KYNES_CREDENTIALS", "variable.yml");
    request_as(&named, &["--credentials", "flag.yml"], 0);
    assert_eq!(service.authorizations(), vec![[client_authorization()]; 3]);
    request_as(&named, &[], 0);
    assert_ne!(service.authorizations()[3], [client_authorization()], "the variable names the other file");
}

#[test]
fn the_secret_is_not_sent_to_a_service_the_credentials_file_does_not_name() {
    let (service, other) = (StandIn::start(), StandIn::start());
    service.accept_requests();
    other.accept_requests();
    let client = Client::new(&service.url).credentials(&service.url, MARKING);
    let stderr = request_as(&client, &["--service-url", &other.url], 2);
    assert!(stderr.contains(&format!("no credentials for the service at {}", other.url)), "{stderr}");
    request_as(&client, &["--service-url", &format!("{}/another-path", service.url)], 2);
    assert!(other.requests().is_empty() && service.requests().is_empty() && !secret_was_read(&client));
}

#[test]
fn a_redirect_is_not_followed_and_counts_as_a_server_error() {
    let target = StandIn::start();
    target.accept_requests();
    std::thread::scope(|scope| {
        for status in [301, 302, 303, 307, 308] {
            // To another service, and to the same one.
            for elsewhere in [true, false] {
                let target = &target;
                scope.spawn(move || {
                    let service = StandIn::start();
                    service.route("/api/agent/requests", status, json!({}));
                    *service.location.lock().unwrap() = format!("{}/elsewhere", if elsewhere { &target.url } else { &service.url });
                    let client = Client::new(&service.url).credentials(&service.url, &literal());
                    let stderr = request_as(&client, ONCE, 3);
                    assert!(stderr.contains("a redirect is not followed"), "{stderr}");
                    assert_eq!(service.requests(), ["/api/agent/requests"]);
                });
            }
        }
    });
    assert!(target.requests().is_empty(), "{:?}", target.requests());
}

#[test]
fn the_secret_crosses_no_network_in_the_clear_and_reaches_no_proxy() {
    let (service, proxy) = (StandIn::start(), StandIn::start());
    service.accept_requests();
    let through_proxy = |mut client: Client| {
        for name in ["http_proxy", "https_proxy", "all_proxy", "HTTPS_PROXY", "ALL_PROXY"] {
            client = client.env(name, &proxy.url);
        }
        client
    };

    // Plain http to another machine is refused before the secret is read.
    for url in ["http://kynes.example.com", "http://192.0.2.1:8080", "http://0.0.0.0:8080", "http://localhost.example.com"] {
        let client = through_proxy(Client::new(url).credentials(url, MARKING));
        let stderr = request_as(&client, &[], 2);
        assert!(stderr.contains("neither https nor on a loopback address"), "{url}: {stderr}");
        assert!(!secret_was_read(&client), "{url}");
    }
    assert!(proxy.requests().is_empty(), "{:?}", proxy.requests());

    // Plain http to a loopback address goes straight there.
    let port = service.address.port();
    for url in [service.url.clone(), format!("http://localhost:{port}")] {
        request_as(&through_proxy(Client::new(&url).credentials(&url, &literal())), &[], 0);
    }
    assert_eq!(service.authorizations(), vec![[client_authorization()]; 2]);
    assert!(proxy.requests().is_empty(), "{:?}", proxy.requests());

    // An https address may go through a proxy, which sees where the connection goes and no more.
    let url = "https://kynes.example.com";
    request_as(&through_proxy(Client::new(url).credentials(url, &literal())), ONCE, 3);
    assert_eq!(proxy.requests(), ["kynes.example.com:443"], "a tunnel was asked for");
    assert_eq!(proxy.authorizations(), [[""; 0]]);
}

#[test]
fn an_https_service_with_a_certificate_nobody_trusts_gets_no_secret() {
    let fixture = |name: &str| repository().join("tests/fixtures/tls").join(name);
    let certificates = CertificateDer::pem_file_iter(fixture("server.pem")).unwrap().map(Result::unwrap).collect();
    #[allow(deprecated)]
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certificates, PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap())
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://localhost:{}", listener.local_addr().unwrap().port());
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut stream = rustls::StreamOwned::new(rustls::ServerConnection::new(Arc::new(config)).unwrap(), stream);
        let mut received = Vec::new();
        let ended = stream.read_to_end(&mut received);
        (ended.map_err(|error| error.to_string()), received)
    });
    request_as(&Client::new(&url).credentials(&url, &literal()), ONCE, 3);
    let (ended, received) = server.join().unwrap();
    assert!(ended.as_ref().is_err_and(|error| error.contains("UnknownCA")), "the client refused the certificate: {ended:?}");
    assert!(received.is_empty(), "{}", String::from_utf8_lossy(&received));
}

#[test]
fn a_user_name_and_password_in_the_service_url_are_neither_sent_nor_printed() {
    let service = StandIn::start();
    service.accept_requests();
    let url = service.url.replace("http://", "http://fixture:fake-password@");
    let client = Client::new(&url).credentials(&service.url, &literal());
    request_as(&client, &[], 0);
    assert_eq!(service.authorizations(), [[client_authorization()]], "the client's credentials alone are sent");

    let mut printed = Vec::new();
    service.route("/api/agent/requests", 401, json!({}));
    printed.push(request_as(&client, &[], 2));
    service.route("/api/agent/requests", 500, json!({}));
    printed.push(request_as(&client, ONCE, 3));
    printed.push(request_as(&Client::new(&url), &[], 2));
    printed.push(request_as(&Client::new("http://fixture:fake-password@kynes.example.com"), &[], 2));
    let unreachable = "http://127.0.0.1:1";
    let unreached = Client::new("http://fixture:fake-password@127.0.0.1:1").credentials(unreachable, &literal());
    printed.push(request_as(&unreached, ONCE, 3));
    // Nor are they kept with the request.
    for client in [&client, &unreached] {
        for request in std::fs::read_dir(client.dir.path().join(".local/state/kynes/requests")).unwrap() {
            printed.push(std::fs::read_to_string(request.unwrap().path().join("service-url")).unwrap());
        }
    }
    assert_eq!(printed.len(), 9, "three requests with one client and one with the other: {printed:?}");
    for text in printed {
        assert!(!text.contains("fixture") && !text.contains("fake-password"), "credentials leaked: {text}");
    }
}

#[test]
fn a_service_that_repeats_the_secret_cannot_make_the_command_print_it() {
    // As a diagnostic that echoes the request's headers would: as it is, and as it was sent.
    let echo = format!("got {CLIENT_SECRET} from Authorization: {}, which is refused", client_authorization());
    let shown = "got <redacted> from Authorization: Basic <redacted>, which is refused";
    std::thread::scope(|scope| {
        for (status, name, code) in [
            (422, "invalid-request", 1),
            (409, "pickup-hash-in-use", 1),
            (409, "another-code", 3),
            (500, "internal", 3),
            (503, "internal", 3),
        ] {
            let echo = &echo;
            // As the message; in the field; in the code, which is then none that Kynes has; and where JSON escapes a part of it.
            let answers = [
                (json!({ "code": name, "message": echo }).to_string(), code, true),
                (json!({ "code": name, "message": "Refused.", "field": echo }).to_string(), code, false),
                (json!({ "code": echo, "message": "Refused." }).to_string(), 3, false),
                (format!("{{\"code\":\"{name}\",\"message\":\"{}\"}}", echo.replace('h', "\\u0068")), code, true),
            ];
            for (answer, code, is_shown) in answers {
                scope.spawn(move || {
                    let service = StandIn::start();
                    let client = Client::new(&service.url).credentials(&service.url, &literal());
                    service.routes.lock().unwrap().insert("/api/agent/requests".to_owned(), (status, answer));
                    let stderr = request_as(&client, ONCE, code);
                    assert!(!is_shown || stderr.contains(shown), "{status}: {stderr}");
                });
            }
        }
    });
}

/// The answer to a stored request, with the text of `field` replaced.
fn receipt(field: &str, text: &str) -> Value {
    let mut receipt = json!({
        "id": REQUEST_ID,
        "status": "pending",
        "created-at": "2026-12-23T08:00:00Z",
        "review-url": format!("https://kynes.example.com/requests/{REQUEST_ID}"),
    });
    receipt[field] = json!(text);
    receipt
}

#[test]
fn a_successful_answer_is_printed_exactly_or_not_at_all() {
    let service = StandIn::start();
    let client = Client::new(&service.url).credentials(&service.url, &literal());
    let request = |args: &[&str]| {
        let output = client.command(&[&["request", "--as", "other:x", "--label", "demo"], args].concat()).output().unwrap();
        let id = submitted_id(&service.last_body().unwrap().to_string()).unwrap();
        (output.status.code().unwrap(), text(&output.stdout), text(&output.stderr), id)
    };
    let first_line = |id: &str| format!("Request {id}: `kynes collect {id}` collects the result, and resumes this command if it stops.\n");

    // An ordinary answer is printed as it came, even with the client's name and a text that looks redacted in it.
    let url = "https://kynes.example.com/my-workspace/<redacted>/requests/an-id";
    service.route("/api/agent/requests", 201, receipt("review-url", url));
    let (code, stdout, stderr, id) = request(&[]);
    let printed = format!("Token request submitted.\nId:         {id}\nStatus:     pending\nReview URL: {url}\n");
    assert_eq!((code, stdout, stderr), (0, printed, first_line(&id)));
    let (code, stdout, stderr, id) = request(&["--json"]);
    let printed = format!("{{\"id\":\"{id}\",\"status\":\"pending\",\"created-at\":\"2026-12-23T08:00:00Z\",\"review-url\":\"{url}\"}}\n");
    assert_eq!((code, stdout, stderr), (0, printed, first_line(&id)));

    // One that holds the secret in any text is neither changed nor shown, and does not count as a success. The request may be stored, so
    // what resumes it is kept.
    let refusal = format!(
        "error: the answer of the service at {}/api/agent/requests holds a secret of this client or a voucher, so nothing of it can be shown: tell \
         whoever runs the service\n",
        service.url
    );
    let basic = client_authorization();
    for secret in [CLIENT_SECRET, basic.strip_prefix("Basic ").unwrap()] {
        let mut answers: Vec<String> = ["id", "status", "created-at"].iter().map(|field| receipt(field, secret).to_string()).collect();
        answers.push(receipt("review-url", &format!("https://kynes.example.com/requests/{secret}")).to_string());
        // In a text the command does not read, in a name, inside a list, and where JSON escapes a part of it.
        answers.push(receipt("note", secret).to_string());
        answers.push(receipt(secret, "x").to_string());
        answers.push(json!({ "id": [{ "nested": secret }] }).to_string());
        answers.push(receipt("id", secret).to_string().replace(secret, &secret.replace('e', "\\u0065")));
        for answer in answers {
            service.routes.lock().unwrap().insert("/api/agent/requests".to_owned(), (201, answer.clone()));
            for args in [&[][..], &["--json"]] {
                let sent = service.requests().len();
                let (code, stdout, stderr, id) = request(args);
                let expected = format!("{}{refusal}`kynes collect {id} --wait` goes on from here.\n", first_line(&id));
                assert_eq!((code, stdout, stderr), (3, String::new(), expected), "{answer}");
                assert_eq!(service.requests().len(), sent + 1, "it is not tried again, because it was answered");
                assert!(client.dir.path().join(".local/state/kynes/requests").join(id).join("submission.json").is_file());
            }
        }
    }
}

#[test]
fn a_receipt_for_another_request_is_no_answer() {
    let service = StandIn::start();
    let client = Client::new(&service.url).credentials(&service.url, &literal());
    service.route("/api/agent/requests", 201, receipt("id", "fedcba9876543210fedcba9876543210"));
    let stderr = request_as(&client, ONCE, 3);
    assert!(stderr.contains("but not as Kynes does") && !stderr.contains("fedcba"), "{stderr}");
}

#[test]
fn offline_mode_stops_an_agent_command_wherever_it_is_set() {
    let service = StandIn::start();
    service.accept_requests();
    let in_a_file = Client::with_config(&format!("service-url: {}\noffline: true\n", service.url));
    let in_a_variable = Client::new(&service.url).env("KYNES_OFFLINE", "true");
    for (client, args) in [(in_a_file, &[][..]), (in_a_variable, &[]), (Client::new(&service.url), &["--offline"])] {
        let client = client.credentials(&service.url, MARKING);
        let stderr = request_as(&client, args, 2);
        assert!(stderr.contains("offline"), "{stderr}");
        assert!(!secret_was_read(&client), "{args:?}");
    }
    assert!(service.requests().is_empty(), "{:?}", service.requests());
}

// A voucher: where it comes from, what is sent with it, and where its text is not shown.

const VOUCHER: &str = "kynes-voucher.Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3";

/// A voucher as `VOUCHER` with every character of its secret replaced.
fn other_voucher(character: &str) -> String {
    format!("kynes-voucher.{}", character.repeat(43))
}

/// A service that refuses every voucher, and a client of it.
fn refusing_vouchers() -> (StandIn, Client) {
    let service = StandIn::start();
    service.route("/api/agent/requests", 403, json!({ "code": "voucher-unknown", "message": "There is no such voucher." }));
    let client = Client::new(&service.url).credentials(&service.url, &literal()).env("T3CODE_THREAD_ID", "lead-1");
    (service, client)
}

/// Runs a command, giving it `stdin`, and checks that it shows no voucher.
#[track_caller]
fn run_with_voucher(mut command: Command, stdin: &str, code: i32) -> String {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let output = child.wait_with_output().unwrap();
    assert_exit(&output, code);
    let printed = format!("{}{}", text(&output.stdout), text(&output.stderr));
    for secret in [&VOUCHER["kynes-voucher.".len()..], &"a".repeat(43), &"b".repeat(43), &"c".repeat(43)] {
        assert!(!printed.contains(secret), "{printed}");
    }
    printed
}

#[test]
fn a_voucher_comes_from_one_source_and_is_sent_with_what_narrows_it() {
    let (service, client) = refusing_vouchers();
    let file = client.dir.path().join("voucher.txt");
    std::fs::write(&file, format!("  {}\n\n", other_voucher("b"))).unwrap();
    let client = client.env("KYNES_VOUCHER", &format!("\n{} ", other_voucher("a")));
    let sent = |args: &[&str]| {
        let printed = run_with_voucher(client.command(&[&["request"], args].concat()), &other_voucher("c"), 1);
        assert!(printed.contains("voucher-unknown") && printed.contains("There is no such voucher."), "{printed}");
        let mut body = service.last_body().unwrap();
        assert_eq!(body.as_object_mut().unwrap().remove("pickup-hash").unwrap().as_str().unwrap().len(), 64);
        body
    };
    // A flag wins over the variable. Without one that names grants, neither field is sent, because either asks for less.
    let subject = json!({ "kind": "t3-thread", "id": "lead-1" });
    let whole = |voucher: &str| json!({ "kind": "token", "voucher": other_voucher(voucher), "subject": subject, "expires-at": null });
    assert_eq!(sent(&[]), whole("a"));
    assert_eq!(sent(&["--voucher-file", file.to_str().unwrap()]), whole("b"));
    assert_eq!(sent(&["--voucher-stdin"]), whole("c"));

    let with = |fields: Value| {
        let mut body = whole("a");
        body.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        body
    };
    let row = |name: &str, delegable: bool| json!({ "name": name, "value": "x", "delegable": delegable });
    let choice = |delegable: bool| json!({ "delegable": delegable });
    assert_eq!(sent(&["--no-grants"]), with(json!({ "grants": [], "operator-choice": null })));
    assert_eq!(
        sent(&["--grant", "merge=x", "--delegable-grant", "release=x"]),
        with(json!({ "grants": [row("merge", false), row("release", true)], "operator-choice": null }))
    );
    assert_eq!(sent(&["--operator-choice"]), with(json!({ "grants": [], "operator-choice": choice(false) })));
    assert_eq!(
        sent(&["--operator-choice-delegable", "--grant", "merge=x"]),
        with(json!({ "grants": [row("merge", false)], "operator-choice": choice(true) }))
    );
    assert_eq!(
        sent(&["--ttl", "2h", "--as", "other:x"]),
        with(json!({ "lifetime-seconds": 7200, "subject": { "kind": "other", "id": "x" } }))
    );
    assert_eq!(sent(&["--expires-at", "2099-01-01T01:00:00+01:00"]), with(json!({ "expires-at": "2099-01-01T00:00:00Z" })));

    // A refusal leaves nothing, and an empty variable is none, so the request goes to an operator.
    let state = client.dir.path().join(".local/state/kynes/requests");
    assert_eq!(std::fs::read_dir(state).unwrap().count(), 0);
    let client = client.env("KYNES_VOUCHER", " ");
    service.accept_requests();
    assert_exit(&client.command(&["request", "--label", "Review PR"]).output().unwrap(), 0);
    assert_eq!((service.last_body().unwrap().get("voucher"), &service.last_body().unwrap()["label"]), (None, &json!("Review PR")));
}

#[test]
fn what_a_voucher_rules_out_and_what_is_no_voucher_exit_2_and_send_nothing() {
    let (service, client) = refusing_vouchers();
    let path = |name: &str, content: &str| {
        let path = client.dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let (good, empty, token) = (path("voucher", VOUCHER), path("empty", "\n"), path("token", "kynes.alice.AAAA"));
    let two = path("two", &format!("{VOUCHER}\n{VOUCHER}\n"));
    let refused = |variable: Option<&str>, args: &[&str], stdin: &str, says: &str| {
        let mut command = client.command(&[&["request"], args].concat());
        command.envs(variable.map(|text| ("KYNES_VOUCHER", text)));
        let printed = run_with_voucher(command, stdin, 2);
        assert!(printed.contains(says), "{args:?}: {printed}");
        assert!(!printed.contains("AAAA"), "nor is another text shown: {printed}");
    };
    // The voucher states the terms, wherever it comes from, and the message says where that is.
    for flag in [&["--label", "x"][..], &["--directive", "x"], &["--template", "release"], &["--template", "alice/release"]] {
        refused(Some(VOUCHER), flag, "", "KYNES_VOUCHER gives one");
        refused(None, &[&["--voucher-file", &good], flag].concat(), "", "--voucher-file gives one");
        refused(None, &[&["--voucher-stdin"], flag].concat(), VOUCHER, "--voucher-stdin gives one");
    }
    // Without either, there is nothing to say what the token is for.
    refused(None, &[], "", "say what the token is for with --label or --template");
    // Its grants are left out by a voucher's request alone, and not while some are named.
    refused(None, &["--label", "x", "--no-grants"], "", "--no-grants is for a request that presents a voucher");
    for flag in [&["--grant", "merge=x"][..], &["--delegable-grant", "merge=x"], &["--operator-choice"], &["--operator-choice-delegable"]] {
        refused(Some(VOUCHER), &[&["--no-grants"], flag].concat(), "", "cannot be used with");
    }
    refused(Some(VOUCHER), &["--ttl", "1h", "--expires-at", "2099-01-01T00:00:00Z"], "", "cannot be used with");
    refused(None, &["--voucher-stdin", "--voucher-file", &good], VOUCHER, "cannot be used with");
    // A source that is named and gives no voucher is never taken for none, also when it would leave a request for an operator.
    for args in [&["--voucher-file", &empty][..], &["--voucher-file", &token], &["--voucher-file", &two], &["--voucher-stdin"]] {
        for label in [&[][..], &["--label", "x"], &["--template", "release"]] {
            refused(Some(VOUCHER), &[args, label].concat(), "kynes.alice.AAAA", "is not a voucher");
        }
    }
    refused(None, &["--voucher-file", "missing"], "", "cannot read the voucher file missing");
    refused(None, &["--voucher-stdin"], "", "what --voucher-stdin gives is not a voucher");
    for (text, says) in [("AAAA", "what KYNES_VOUCHER gives is not a voucher"), (&VOUCHER[..VOUCHER.len() - 1], "is not a voucher")] {
        refused(Some(text), &["--label", "x"], "", says);
    }
    let mut command = client.command(&["request", "--label", "x"]);
    command.env("KYNES_VOUCHER", <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff"));
    assert!(run_with_voucher(command, "", 2).contains("what KYNES_VOUCHER gives is not a voucher"));

    assert_eq!(service.requests(), [""; 0]);
    assert!(!client.dir.path().join(".local/state").exists());
}

/// Agents put things where they do not belong. The command refuses that, and what it says does not hold the voucher.
#[test]
fn no_command_accepts_a_voucher_as_an_argument_and_none_repeats_one() {
    let (service, client) = refusing_vouchers();
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(repository().join(CLI_JSON)).unwrap()).unwrap();
    let mut flags = Vec::new();
    for command in spec["commands"].as_array().unwrap() {
        for option in command["options"].as_array().into_iter().flatten() {
            if option["name"].as_str().unwrap().contains("voucher") {
                flags.push((command["name"].clone(), option["name"].clone(), option["value"]["type"].clone(), option["env-vars"].clone()));
            }
        }
    }
    let variable = json!(["KYNES_VOUCHER"]);
    let expected = [("voucher-file", json!("path")), ("voucher-stdin", Value::Null)];
    assert_eq!(flags, expected.map(|(name, takes)| (json!("request"), json!(name), takes, variable.clone())));

    let within = format!("Use {VOUCHER}, please");
    let assigned = format!("--voucher={VOUCHER}");
    let file = format!("--voucher-file={VOUCHER}");
    let grant = format!("merge={VOUCHER}");
    let subject = format!("other:{VOUCHER}");
    let url = format!("https://kynes.example.com/{VOUCHER}");
    let short = &VOUCHER[..VOUCHER.len() - 5];
    for args in [
        &["request", VOUCHER][..],
        &["request", "--label", "x", VOUCHER],
        &["request", "--voucher", VOUCHER],
        &["request", &assigned],
        &["request", "--voucher-file", VOUCHER],
        &["request", &file],
        &["request", "--voucher-stdin", VOUCHER],
        // As ordinary text, which would be sent, stored and signed.
        &["request", "--label", VOUCHER],
        &["request", "--label", &within],
        &["request", "--label", short],
        &["request", "--label", "x", "--directive", &within],
        &["request", "--label", "x", "--grant", &grant],
        &["request", "--label", "x", "--delegable-grant", &grant],
        &["request", "--label", "x", "--as", &subject],
        &["request", "--as", VOUCHER, "--label", "x"],
        &["request", "--grant", VOUCHER, "--label", "x"],
        &["request", "--label", "x", "--ttl", VOUCHER],
        // As a path or a URL.
        &["request", "--label", "x", "--config", VOUCHER],
        &["request", "--label", "x", "--credentials", VOUCHER],
        &["request", "--label", "x", "--service-url", &url],
        &["config", "show", "--mode", "client", "--config", VOUCHER],
        &["config", "validate", "--mode", "client", "--json", "--config", VOUCHER],
        &["config", "validate", "--mode", "server", "--config", VOUCHER],
        &["serve", "--config", VOUCHER],
        &["health", "--url", &url],
        &["collect", VOUCHER],
        &["templates", VOUCHER],
        &["request-template", "--file", VOUCHER],
        &["request", "--template", VOUCHER],
        &["verify", VOUCHER],
        &["verify", "--token-file", VOUCHER],
        &["attenuate", "--to", VOUCHER],
        &["attenuate", "--to", "other:x", "--directive", &within],
        &["whoami", VOUCHER],
        &["skill", VOUCHER],
        &[VOUCHER],
        &["--help", VOUCHER],
    ] {
        let printed = run_with_voucher(client.command(args), "", 2);
        assert!(printed.starts_with("error: an argument holds the text of a voucher"), "{args:?}: {printed}");
    }
    assert_eq!(service.requests(), [""; 0]);
    assert!(!client.dir.path().join(".local/state").exists(), "nothing is written either");
    // The name of a file that holds one is none.
    let printed = run_with_voucher(client.command(&["request", "--voucher-file", "kynes-voucher.txt"]), "", 2);
    assert!(printed.contains("cannot read the voucher file kynes-voucher.txt"), "{printed}");
    // Nor is it a token, whichever way it is given as one.
    let mut verify = client.command(&["verify", "--json"]);
    verify.env("KYNES_TOKEN", VOUCHER);
    assert!(run_with_voucher(verify, "", 1).contains("malformed"));
    assert!(run_with_voucher(client.command(&["verify", "--token-stdin"]), VOUCHER, 1).contains("malformed"));
    // It is no setting, so what prints the configuration leaves it out.
    for command in ["show", "validate"] {
        let mut config = client.command(&["config", command, "--mode", "client"]);
        config.env("KYNES_VOUCHER", VOUCHER);
        run_with_voucher(config, "", 0);
    }
    assert_eq!(service.requests(), [""; 0]);
}

/// A variable is no argument, and what reads it may repeat it.
#[test]
fn a_voucher_in_another_variable_or_a_file_is_not_repeated_or_sent() {
    let (service, client) = refusing_vouchers();
    let run = |args: &[&str], variables: &[(&str, &str)], code: i32| {
        let mut command = client.command(args);
        command.envs(variables.iter().copied());
        run_with_voucher(command, "", code)
    };
    let shown = "kynes-voucher.<redacted>";
    let request = ["request", "--label", "x"];
    // The paths of the configuration and of the credentials, wherever they are repeated.
    for args in [&request[..], &["verify"], &["config", "show", "--mode", "client"], &["config", "validate", "--mode", "client"]] {
        assert!(run(args, &[("KYNES_TOKEN", "kynes.alice.AAAA"), ("KYNES_CONFIG", VOUCHER)], 2).contains(shown), "{args:?}");
    }
    for args in [&request[..], &["config", "validate", "--mode", "client", "--json"], &["config", "show", "--mode", "client", "--json"]] {
        assert!(run(args, &[("KYNES_CREDENTIALS", VOUCHER)], 2).contains(shown), "{args:?}");
    }
    assert!(run(&["serve"], &[("KYNES_CONFIG", VOUCHER)], 2).contains(shown));
    // A setting, also when printing the configuration is what was asked for.
    let url = format!("https://kynes.example.com/{VOUCHER}");
    assert!(run(&["config", "show", "--mode", "client", "--json"], &[("KYNES_SERVICE_URL", &url)], 0).contains(shown));
    assert!(run(&request, &[("KYNES_SERVICE_URL", &url)], 2).contains(shown));
    // The holder's identity, which is the subject of what is asked for.
    for (name, value) in [("T3CODE_THREAD_ID", VOUCHER), ("DAG_NAME", VOUCHER)] {
        let identity = [("T3CODE_THREAD_ID", ""), ("DAG_NAME", ""), ("DAG_RUN_ID", "1"), (name, value)];
        assert!(run(&["whoami"], &identity, 0).contains(shown));
        let printed = run(&request, &identity, 2);
        assert!(printed.contains("the request's subject would hold the text of a voucher"), "{printed}");
    }
    let file = client.dir.path().join("proposal.json");
    std::fs::write(&file, r#"{"name":"draft","label":"Draft"}"#).unwrap();
    let proposal = ["request-template", "--file", file.to_str().unwrap()];
    let printed = run(&proposal, &[("T3CODE_THREAD_ID", VOUCHER), ("DAG_NAME", ""), ("DAG_RUN_ID", "")], 2);
    assert!(printed.contains("the request's requested-by would hold the text of a voucher"), "{printed}");
    assert_eq!(service.requests(), [""; 0]);
    assert!(!client.dir.path().join(".local/state").exists());
}

/// Standard input stays open and says nothing, and so does a file that is a pipe.
#[test]
fn the_time_given_with_timeout_covers_reading_the_voucher() {
    let (service, client) = refusing_vouchers();
    let pipe = client.dir.path().join("pipe");
    assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    let start = |args: &[&str]| {
        let mut command = client.command(&[&["request"], args].concat());
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    };
    for source in [&["--voucher-stdin"][..], &["--voucher-file", pipe.to_str().unwrap()]] {
        let started = std::time::Instant::now();
        let mut child = start(&[source, &["--wait", "--timeout", "1s"]].concat());
        // The pipe to it stays open until it has ended.
        let stdin = child.stdin.take();
        while child.try_wait().unwrap().is_none() && started.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        drop(stdin);
        assert!((0.9..5.0).contains(&started.elapsed().as_secs_f32()), "{source:?}: {:?}", started.elapsed());
        assert_exit(&output, 3);
        let said = text(&output.stderr);
        assert!(said.contains("before anything was sent, and nothing is stored: run the command again"), "{said}");
    }
    // Without a time to end it, whoever started it can. (Terminated, not interrupted, because a test that runs in the background ignores that.)
    let mut child = start(&["--voucher-stdin"]);
    let stdin = child.stdin.take();
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(child.try_wait().unwrap().is_none(), "it waits");
    assert!(Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap().success());
    assert_eq!(child.wait().unwrap().code(), None, "it is ended by the signal");
    drop(stdin);
    assert_eq!(service.requests(), [""; 0]);
    assert!(!client.dir.path().join(".local/state").exists());
}

#[test]
fn a_service_that_repeats_the_voucher_cannot_make_the_command_print_it() {
    let (service, client) = refusing_vouchers();
    let client = client.env("KYNES_VOUCHER", VOUCHER);
    let request = [&["request"][..], ONCE].concat();
    let shown = "got kynes-voucher.<redacted> and <redacted>";
    let echo = format!("got {VOUCHER} and {}", &VOUCHER["kynes-voucher.".len()..]);
    for (status, code, exit) in [(403, "voucher-unknown", 1), (422, "invalid-request", 1), (503, "storage-unavailable", 3)] {
        service.route("/api/agent/requests", status, json!({ "code": code, "message": echo, "field": VOUCHER }));
        let printed = run_with_voucher(client.command(&request), "", exit);
        assert!(printed.contains(shown), "{printed}");
    }
    // A successful answer is shown as it came or not at all, and the request can still be collected.
    let receipt = json!({ "id": REQUEST_ID, "status": "approved", "created-at": "2026-12-23T08:00:00Z", "review-url": format!("https://x/{VOUCHER}") });
    service.route("/api/agent/requests", 201, receipt);
    let printed = run_with_voucher(client.command(&request), "", 3);
    assert!(printed.contains("holds a secret of this client or a voucher"), "{printed}");
    let id = printed.split_once("Request ").unwrap().1.split_once(':').unwrap().0.to_owned();
    // One that holds another voucher is no better.
    let other = json!({ "id": REQUEST_ID, "status": "approved", "created-at": "2026-12-23T08:00:00Z", "review-url": format!("https://x/{}", other_voucher("a")) });
    service.route("/api/agent/requests", 201, other);
    assert!(run_with_voucher(client.command(&request), "", 3).contains("holds a secret of this client or a voucher"));
    // The command that resumes finds the voucher in the submission that was kept.
    let client = client.env("KYNES_VOUCHER", "");
    let printed = run_with_voucher(client.command(&["collect", &id]), "", 3);
    assert!(printed.contains("holds a secret of this client"), "{printed}");
    service.route("/api/agent/requests", 403, json!({ "code": "voucher-used-up", "message": echo }));
    let printed = run_with_voucher(client.command(&["collect", &id]), "", 1);
    assert!(printed.contains(shown), "{printed}");
}

#[test]
fn verify_and_attenuate_need_no_credentials_and_read_none() {
    let key = PrivateKey::new();
    let service = StandIn::start();
    service.publish("boblangley", &key);
    service.revoke(&[]);
    let token = release_night(&key, SUBJECT, now(), Some(now() + hours(24)));
    let without = Client::new(&service.url);
    let with = Client::new(&service.url).credentials(&service.url, MARKING);
    // Not even a file that is not valid stops them.
    let broken = Client::new(&service.url).credentials(&service.url, "nothing: here");
    for client in [&without, &with, &broken] {
        assert_exit(&client.run(token.as_str(), &["verify", "--as", SUBJECT]), 0);
        assert_exit(&client.run(token.as_str(), &["attenuate", "--as", SUBJECT, "--to", HELPER]), 0);
    }
    assert!(!secret_was_read(&with));
    assert!(service.authorizations().iter().all(Vec::is_empty), "{:?}", service.authorizations());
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

#[test]
fn templates_uses_agent_credentials_and_rejects_non_answers_without_printing_secrets() {
    let service = StandIn::start();
    let path = "/api/agent/templates";
    let bare = Client::new(&service.url);
    assert_exit(&bare.run("", &["templates"]), 2);
    let offline = Client::with_config(&format!("service-url: {}\noffline: true\n", service.url)).credentials(&service.url, MARKING);
    assert_exit(&offline.run("", &["templates"]), 2);
    assert!(!secret_was_read(&offline));
    assert!(service.requests().is_empty());

    let client = bare.credentials(&service.url, &literal());
    let token = release_night(&PrivateKey::new(), SUBJECT, now(), None);
    for args in [vec!["templates", token.as_str()], vec!["request", "--template", token.as_str()]] {
        let output = client.run("", &args);
        assert_exit(&output, 2);
        assert!(!text(&output.stderr).contains(token.as_str()));
    }
    assert!(service.requests().is_empty());
    service.route(path, 401, json!({ "code": "client-unauthorized", "message": "Check the client's credentials." }));
    assert_exit(&client.run("", &["templates"]), 2);
    assert_eq!(service.authorizations(), vec![[client_authorization()]]);
    service.route(path, 200, json!({ "templates": [] }));
    let malformed = client.run("", &["templates", "--json"]);
    assert_exit(&malformed, 3);
    assert!(malformed.stdout.is_empty());

    let template = json!({ "id": REQUEST_ID, "name": "release", "revision": 1, "label": CLIENT_SECRET });
    service.route(path, 200, json!([template]));
    let secret = client.run("", &["templates", "--json"]);
    assert_exit(&secret, 3);
    assert!(secret.stdout.is_empty());
    assert!(!text(&secret.stderr).contains(CLIENT_SECRET));

    service.route(path, 503, json!({ "code": "unavailable", "message": CLIENT_SECRET }));
    let error = client.run("", &["templates"]);
    assert_exit(&error, 3);
    assert!(!text(&error.stderr).contains(CLIENT_SECRET));
}

#[test]
fn the_template_listing_shows_invisible_characters_and_explains_token_and_voucher_limits() {
    let service = StandIn::start();
    let template = json!({
        "id": REQUEST_ID, "name": "release", "revision": 1, "label": "release\u{2028}night",
        "operator-choice": null, "lifetime-seconds": 28_800, "limits": { "max-tokens": 5, "valid-for-seconds": 86_400 },
        "grants": [{ "name": "merge", "value": "wyrd-company/ky\u{200b}nes", "delegable": false }],
        "directives": ["right\u{202e}left", "line\nbreak", "tag\u{e0001}end", "It's \"quoted\" with a \\."],
    });
    let mut no_expiry = template.clone();
    no_expiry["name"] = json!("no-expiry");
    no_expiry["lifetime-seconds"] = Value::Null;
    no_expiry["limits"] = Value::Null;
    let listing = json!([template, no_expiry]);
    service.route("/api/agent/templates", 200, listing.clone());
    let client = Client::new(&service.url).credentials(&service.url, &literal());
    let output = client.run("", &["templates"]);
    assert_exit(&output, 0);
    let shown = text(&output.stdout);
    for line in [
        r"  --label=$'release\u2028night'",
        r"  --grant=$'merge=wyrd-company/ky\u200bnes'",
        r"  --directive=$'right\u202eleft'",
        r"  --directive=$'line\x0abreak'",
        r"  --directive=$'tag\U000e0001end'",
        r#"  --directive='It'\''s "quoted" with a \.'"#,
        "  --ttl 8h",
        "    --valid-for 1d",
        "    --max-tokens 5",
        "  Voucher limits (ignored for token requests)",
        "  Tokens never expire.",
    ] {
        assert!(shown.contains(line), "missing {line:?} in {shown}");
    }
    assert!(!shown.contains(['\u{200b}', '\u{2028}', '\u{202e}', '\u{e0001}']));
    let raw = client.run("", &["templates", "--json"]);
    assert_exit(&raw, 0);
    assert_eq!(serde_json::from_slice::<Value>(&raw.stdout).unwrap(), listing);
}

#[test]
fn template_proposal_requires_configured_authorized_credentials_and_refuses_offline_mode() {
    let service = StandIn::start();
    let input = r#"{"name":"draft","label":"Draft"}"#;
    let run = |client: &Client| {
        let path = client.dir.path().join("proposal.json");
        std::fs::write(&path, input).unwrap();
        client.run("", &["request-template", "--file", path.to_str().unwrap(), "--as", SUBJECT])
    };
    let missing = Client::new(&service.url);
    let offline = Client::with_config(&format!("service-url: {}\noffline: true\n", service.url)).credentials(&service.url, MARKING);
    for client in [&missing, &offline] {
        assert_exit(&run(client), 2);
        assert!(!secret_was_read(client));
        assert!(!client.dir.path().join(".local/state/kynes/requests").exists());
    }
    assert!(service.requests().is_empty());

    service.route("/api/agent/requests", 401, json!({ "code": "client-unauthorized", "message": "Credentials refused." }));
    let refused = Client::new(&service.url).credentials(&service.url, &literal());
    assert_exit(&run(&refused), 2);
    let path = refused.dir.path().join(".local/state/kynes/requests");
    let one = std::fs::read_dir(path).unwrap().next().unwrap().unwrap().path();
    assert!(one.join("submission.json").is_file());
    assert!(one.join("kind").is_file());
}

#[test]
fn a_failed_template_lookup_says_nothing_was_submitted_and_to_run_again() {
    let service = StandIn::start();
    service.route("/api/agent/templates", 503, json!({ "code": "storage-unavailable", "message": "Temporarily unavailable." }));
    let client = Client::new(&service.url).credentials(&service.url, &literal());
    let path = client.dir.path().join("export.json");
    std::fs::write(&path, r#"{"id":"0123456789abcdef0123456789abcdef","revision":1,"name":"draft","label":"Draft"}"#).unwrap();
    let output = client.run("", &["request-template", "--file", path.to_str().unwrap(), "--as", SUBJECT, "--wait", "--timeout", "5s"]);
    assert_exit(&output, 3);
    assert!(output.stdout.is_empty());
    let error = text(&output.stderr);
    assert!(error.contains("Nothing was sent or stored") && error.contains("run the command again"), "{error}");
    assert_eq!(service.requests().len(), 1);
    assert!(!client.dir.path().join(".local/state/kynes/requests").exists());
}

#[test]
fn invalid_template_files_are_refused_before_creating_request_state() {
    let service = StandIn::start();
    let client = Client::new(&service.url).credentials(&service.url, &literal());
    let path = client.dir.path().join("proposal.json");
    let valid_revision = r#"{"id":"0123456789abcdef0123456789abcdef","name":"draft","label":"Draft","revision":1}"#;
    let oversized = " ".repeat(65_537);
    for (file, flags, expected) in [
        ("[]", &[][..], "expected one JSON object"),
        ("", &[], "expected one JSON object"),
        (&oversized, &[], "at most 64 KiB"),
        (r#"{"name":"draft","typo":"never print this value"}"#, &[], "unknown field \"typo\""),
        (r#"{"name":"draft","scope":"personal"}"#, &[], "use --scope"),
        (r#"{"name":"Invalid"}"#, &[], "give a template name"),
        (r#"{"name":"draft","id":"xxxxx","revision":1}"#, &[], "give the id of the template"),
        (r#"{"name":"draft","id":"0123456789abcdef0123456789abcdef"}"#, &[], "needs its current revision number"),
        (r#"{"name":"draft","id":"0123456789abcdef0123456789abcdef","revision":"1"}"#, &[], "needs its current revision number"),
        (valid_revision, &["--scope", "personal"], "--scope applies only to a new template"),
    ] {
        std::fs::write(&path, file).unwrap();
        let mut args = vec!["request-template", "--file", path.to_str().unwrap(), "--as", SUBJECT];
        args.extend_from_slice(flags);
        let output = client.run("", &args);
        assert_exit(&output, 2);
        assert!(output.stdout.is_empty());
        let error = text(&output.stderr);
        assert!(error.contains(expected), "{expected:?}: {error}");
        assert!(!error.contains("never print this value"));
        assert!(!client.dir.path().join(".local/state/kynes/requests").exists());
    }
    assert!(service.requests().is_empty());
}

#[test]
fn a_template_file_with_voucher_text_is_refused_before_any_lookup_or_saved_request() {
    let service = StandIn::start();
    let client = Client::new(&service.url).credentials(&service.url, &literal());
    let path = client.dir.path().join("proposal.json");
    let args = ["request-template", "--file", path.to_str().unwrap(), "--as", SUBJECT];
    for (field, value) in [
        ("directives", json!([format!("Use {VOUCHER}, please")])),
        ("grants", json!([{ "name": "merge", "value": VOUCHER }])),
        ("limits", json!({ VOUCHER: 1 })),
        (VOUCHER, json!(1)),
    ] {
        let mut body = json!({"id":"0123456789abcdef0123456789abcdef","revision":1,"name":"draft","label":"Draft"});
        body[field] = value;
        // The check runs on decoded JSON, including escaped text.
        std::fs::write(&path, body.to_string().replace("kynes-voucher.", r"kynes-voucher\u002e")).unwrap();
        let output = client.run("", &args);
        assert_exit(&output, 2);
        assert!(output.stdout.is_empty());
        let error = text(&output.stderr);
        assert!(error.contains("--file contains the text of a voucher"), "{error}");
        assert!(!error.contains(VOUCHER));
        assert!(service.requests().is_empty());
        assert!(!client.dir.path().join(".local/state/kynes/requests").exists());
    }
}
