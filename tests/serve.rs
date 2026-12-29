//! `kynes serve`, run as an operator runs it: from the server configuration, and failing with a clear message when the configuration, the state directory, the cookie key or OpenBao is unusable. OpenBao is a stand-in on a Unix socket that answers the start-up check.

#[path = "support/oidc.rs"]
mod oidc;
#[path = "support/ssh.rs"]
mod ssh;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use kynes::config::secret::{Secret, SecretSource, SecretString};
use kynes::server::auth::Sessions;
use kynes::token::PrivateKey;
use reqwest::Url;
use ssh::{Identity, approve_in};
use tempfile::TempDir;
use time::OffsetDateTime;

const COOKIE_KEY: &str = "a-cookie-key-for-the-tests-of-at-least-32-bytes";

/// A stand-in OpenBao on a Unix socket that answers each request, by its first line, with the status and the body `answer` gives.
fn stand_in_openbao(path: &Path, answer: impl Fn(&str) -> (&'static str, String) + Send + 'static) {
    let listener = UnixListener::bind(path).unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => request.extend_from_slice(&buffer[..read]),
                }
            }
            let (status, body) = answer(String::from_utf8_lossy(&request).lines().next().unwrap_or_default());
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
}

/// A scratch directory with a server configuration whose relative paths are in it.
struct Setup {
    dir: TempDir,
    /// Where the service listens and is published, which are the same because a client signs for the URL that it calls.
    address: String,
}

impl Setup {
    /// With an OpenBao that answers everything with `openbao_status` and an empty object.
    fn new(openbao_status: &'static str) -> Setup {
        Setup::with_openbao(move |_| (openbao_status, "{}".to_owned()))
    }

    fn with_openbao(answer: impl Fn(&str) -> (&'static str, String) + Send + 'static) -> Setup {
        // The port is free again when this returns, and the system does not give it out soon.
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let setup = Setup { dir: tempfile::tempdir().unwrap(), address: free.to_string() };
        stand_in_openbao(&setup.path("openbao.sock"), answer);
        setup.configure(&[]);
        setup
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    /// Writes `server.yml`, with each `(from, to)` replacement applied.
    fn configure(&self, replacements: &[(&str, &str)]) {
        let mut text = format!(
            "listen-address: {address}\n\
             public-url: http://{address}\n\
             state-dir: state\n\
             oidc:\n  issuer-url: https://id.example.com\n  client-id: kynes\n  client-secret: {{ value: client-secret }}\n\
             cookie-key: {{ value: {COOKIE_KEY} }}\n\
             vault:\n  address: unix://openbao.sock\n  auth: {{ mode: token, token: {{ value: a-token }} }}\n",
            address = self.address,
        );
        for (from, to) in replacements {
            assert!(text.contains(from), "{from}");
            text = text.replace(from, to);
        }
        std::fs::write(self.path("server.yml"), text).unwrap();
    }

    fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The command line on this machine, signing with a key that the service of this setup trusts as `workspace`.
    fn client(&self) -> Command {
        let key = Identity::plain(1);
        std::fs::write(self.path("key"), key.file()).unwrap();
        approve_in(&self.path("state/kynes.db"), &key, "workspace");
        let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
        command.env_clear().env("HOME", self.dir.path()).current_dir(self.dir.path());
        command.envs([("KYNES_SERVICE_URL", self.url()), ("KYNES_SSH_IDENTITY", "file:key".to_owned())]);
        command
    }

    /// The operator alice's session cookie.
    fn cookie(&self) -> String {
        let key = Secret { source: SecretSource::Value(SecretString::new(COOKIE_KEY.to_owned())), dir: Default::default() };
        let sessions = Sessions::new(key, &Url::parse(&self.url()).unwrap());
        let cookie = tokio::runtime::Runtime::new().unwrap().block_on(sessions.start("alice", OffsetDateTime::now_utc())).unwrap();
        cookie.to_str().unwrap().split(';').next().unwrap().to_owned()
    }

    /// `kynes serve` with this configuration and an environment that names no other.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
        command.env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default()).current_dir(self.dir.path());
        command.args(["serve", "--config"]).arg(self.path("server.yml"));
        command
    }

    /// Runs `kynes serve` to the end, which it reaches only when it fails.
    fn fails(&self) -> (Output, String) {
        let output = self.command().stdin(Stdio::null()).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        (output, stderr)
    }
}

/// A running `kynes serve`, stopped when dropped.
struct Running {
    child: Child,
    stderr: Option<BufReader<ChildStderr>>,
    address: String,
}

impl Running {
    fn start(setup: &Setup) -> Running {
        Running::start_with(setup.command())
    }

    fn start_with(mut command: Command) -> Running {
        let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut line = String::new();
        stderr.read_line(&mut line).unwrap();
        let Some(address) = line.trim().strip_prefix("listening on http://") else {
            let _ = child.kill();
            panic!("unexpected start-up line: {line:?}");
        };
        Running { address: address.to_owned(), stderr: Some(stderr), child }
    }

    /// The status line and body of `GET path`, optionally carrying extra request headers.
    fn get_with_headers(&self, path: &str, headers: &[(&str, &str)]) -> (String, String) {
        let (head, body) = self.head_and_body(path, headers);
        (head.lines().next().unwrap().to_owned(), body)
    }

    /// The status line with the headers, and the body, of `GET path`.
    fn head_and_body(&self, path: &str, headers: &[(&str, &str)]) -> (String, String) {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        write!(stream, "GET {path} HTTP/1.0\r\nHost: {}\r\n", self.address).unwrap();
        for (name, value) in headers {
            write!(stream, "{name}: {value}\r\n").unwrap();
        }
        write!(stream, "\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (head.to_owned(), body.to_owned())
    }

    /// Sends `body` to `path` as the operator with this session cookie does, and returns the status line and the body, or `None` when the service ends first.
    fn post(&self, path: &str, cookie: &str, body: &str) -> Option<(String, String)> {
        let mut stream = TcpStream::connect(&self.address).ok()?;
        let head = format!(
            "POST {path} HTTP/1.0\r\nHost: {}\r\nOrigin: http://{}\r\nCookie: {cookie}\r\nKynes-Operator: alice",
            self.address, self.address
        );
        write!(stream, "{head}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).ok()?;
        let mut response = String::new();
        stream.read_to_string(&mut response).ok()?;
        let (head, body) = response.split_once("\r\n\r\n")?;
        Some((head.lines().next()?.to_owned(), body.to_owned()))
    }

    /// The status line and body of `GET path`.
    fn get(&self, path: &str) -> (String, String) {
        self.get_with_headers(path, &[])
    }

    /// Stops the service cleanly with SIGTERM and returns everything it wrote to stderr after startup.
    fn stop_and_read_stderr(mut self) -> String {
        let terminated = Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status().unwrap();
        assert!(terminated.success());
        let status = self.child.wait().unwrap();
        assert!(status.success(), "{status}");
        let mut output = String::new();
        if let Some(mut stderr) = self.stderr.take() {
            stderr.read_to_string(&mut output).unwrap();
        }
        output
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_service_starts_from_the_server_configuration_and_serves_the_interface_and_the_api() {
    let setup = Setup::new("200 OK");
    let service = Running::start(&setup);

    let (status, body) = service.get("/healthz");
    assert_eq!((status.as_str(), body.as_str()), ("HTTP/1.0 200 OK", r#"{"status":"ok"}"#));
    let (status, body) = service.get("/api/public/operators");
    assert_eq!((status.as_str(), body.as_str()), ("HTTP/1.0 200 OK", r#"{"operators":[]}"#));
    let (status, body) = service.get("/");
    assert_eq!(status, "HTTP/1.0 200 OK");
    assert!(body.contains(r#"<div id="root">"#), "run `task build:ui` first: {body}");
    assert!(setup.path("state/kynes.db").is_file(), "the database is in the state directory");
}

#[test]
fn the_service_stops_cleanly_when_terminated() {
    assert_stops_cleanly("-TERM");
}

#[test]
fn the_service_stops_cleanly_when_interrupted() {
    assert_stops_cleanly("-INT");
}

fn assert_stops_cleanly(signal: &str) {
    let setup = Setup::new("200 OK");
    let mut service = Running::start(&setup);
    let terminated = Command::new("kill").args([signal, &service.child.id().to_string()]).status().unwrap();
    assert!(terminated.success());
    let status = service.child.wait().unwrap();
    assert!(status.success(), "{status}");
}

#[test]
fn an_invalid_configuration_exits_2_and_names_the_setting() {
    let setup = Setup::new("200 OK");
    setup.configure(&[(&format!("public-url: {}\n", setup.url()), "")]);
    let (output, stderr) = setup.fails();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("public-url") && stderr.contains("is required"), "{stderr}");
}

#[test]
fn a_state_directory_that_cannot_be_used_exits_1_and_says_so() {
    let setup = Setup::new("200 OK");
    std::fs::write(setup.path("state"), "a file, not a directory").unwrap();
    let (output, stderr) = setup.fails();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    let expected = format!("error: the state directory {} is not usable", setup.path("state").display());
    assert!(stderr.starts_with(&expected), "{stderr}");
}

#[test]
fn openbao_that_cannot_be_reached_exits_1_and_says_so() {
    let setup = Setup::new("200 OK");
    setup.configure(&[("unix://openbao.sock", "unix://missing.sock")]);
    let (output, stderr) = setup.fails();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.starts_with("error: OpenBao is not usable: cannot reach OpenBao at unix://"), "{stderr}");
    assert!(stderr.contains("missing.sock"), "{stderr}");
}

#[test]
fn openbao_that_refuses_the_credentials_exits_1_and_says_so() {
    let setup = Setup::new("403 Forbidden");
    let (output, stderr) = setup.fails();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.starts_with("error: OpenBao is not usable:") && stderr.contains("403 Forbidden for /v1/auth/token/lookup-self"),
        "{stderr}"
    );
}

#[test]
fn a_cookie_key_that_is_too_short_exits_1_and_says_so() {
    let setup = Setup::new("200 OK");
    setup.configure(&[(COOKIE_KEY, "too-short")]);
    let (output, stderr) = setup.fails();
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.starts_with("error: the cookie key is not usable: it is 9 bytes long, and at least 32 are needed"), "{stderr}");
}

/// What an operator and an agent do, with the released form of both: a key is enrolled and approved, a CA is trusted, and nothing of it needs a restart.
#[test]
fn the_service_accepts_the_agents_that_an_operator_trusts_and_logs_no_proof() {
    let setup = Setup::new("200 OK");
    let service = Running::start(&setup);
    let cookie = setup.cookie();
    let kynes = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
        command.env_clear().env("HOME", setup.dir.path()).current_dir(setup.dir.path());
        let output = command.args(args).args(["--service-url", &setup.url()]).output().unwrap();
        (output.status.code().unwrap(), format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
    };
    let request = ["request", "--as", "other:x", "--label", "demo", "--wait", "--timeout", "1s", "--ssh-identity"];
    let as_identity = |identity: &'static str| kynes(&[&request[..], &[identity]].concat());
    for name in ["ed25519", "ed25519-cert.pub"] {
        std::fs::copy(ssh::fixture(name), setup.path(name)).unwrap();
    }
    for identity in ["file:ed25519", "cert-file:ed25519"] {
        let (code, text) = as_identity(identity);
        assert_eq!(code, 2, "{text}");
        assert!(text.contains("refused the SSH identity"), "{text}");
    }

    let (code, text) = kynes(&["enroll", "--label", "build-box", "--ssh-identity", "file:ed25519"]);
    assert_eq!(code, 0, "{text}");
    let (_, listed) = service.get_with_headers("/api/client-keys", &[("Cookie", &cookie)]);
    let listed: serde_json::Value = serde_json::from_str(&listed).unwrap();
    let key = &listed["client-keys"][0];
    assert!(text.contains(key["fingerprint"].as_str().unwrap()), "both show the same fingerprint: {text}");
    let approve = format!("/api/client-keys/{}/approve", key["id"].as_str().unwrap());
    assert_eq!(service.post(&approve, &cookie, r#"{"label":"build-box"}"#).unwrap().0, "HTTP/1.0 200 OK");
    let (code, text) = as_identity("file:ed25519");
    assert_eq!(code, 5, "nobody decides it: {text}");

    // Its certificate is trusted with the CA, and not before.
    assert_eq!(as_identity("cert-file:ed25519").0, 2);
    let ca = std::fs::read_to_string(ssh::fixture("ca.pub")).unwrap();
    let body = serde_json::json!({ "label": "Test CA", "public-key": ca }).to_string();
    assert_eq!(service.post("/api/client-cas", &cookie, &body).unwrap().0, "HTTP/1.0 201 Created");
    let (code, text) = as_identity("cert-file:ed25519");
    assert_eq!(code, 5, "{text}");
    // Plain HTTP is for tests of the library alone, also to this machine.
    let url = format!(r#"{{"label":"x","url":"{}/ca"}}"#, setup.url());
    assert_eq!(service.post("/api/client-cas", &cookie, &url).unwrap().0, "HTTP/1.0 422 Unprocessable Entity");

    let log = service.stop_and_read_stderr();
    assert_eq!(log, "", "a refused proof is no error of the service");
}

/// A web server for `localhost`, whose certificate the CA of `tests/fixtures/tls` signed, that publishes a client CA's public key.
fn https_publisher() -> String {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};

    let fixture = |name: &str| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls").join(name);
    let certificates = CertificateDer::pem_file_iter(fixture("server.pem")).unwrap().map(Result::unwrap).collect();
    #[allow(deprecated)]
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certificates, PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap())
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://localhost:{}/ssh/public_key", listener.local_addr().unwrap().port());
    let key = std::fs::read_to_string(ssh::fixture("ca.pub")).unwrap();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = rustls::StreamOwned::new(rustls::ServerConnection::new(config.clone()).unwrap(), stream);
            if stream.read(&mut [0; 4096]).is_ok() {
                let _ = write!(stream, "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{key}", key.len());
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
        }
    });
    url
}

/// The host may be on this machine or a private network. Its certificate has to be one that the system trusts, for the first fetch and every other.
#[test]
fn a_client_ca_is_fetched_over_https_that_the_system_trusts_and_the_vault_s_ca_file_counts_for_nothing() {
    let ca_file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls/ca.pem");
    let url = https_publisher();
    let body = serde_json::json!({ "label": "Tools", "url": url }).to_string();

    let setup = Setup::new("200 OK");
    setup.configure(&[("vault:\n", &format!("vault:\n  ca-file: {}\n", ca_file.display()))]);
    let service = Running::start(&setup);
    let (status, answer) = service.post("/api/client-cas", &setup.cookie(), &body).unwrap();
    assert_eq!(status, "HTTP/1.0 502 Bad Gateway", "{answer}");
    assert!(answer.contains("client-ca-fetch-failed"), "{answer}");
    let log = service.stop_and_read_stderr();
    assert!(log.contains("502 client-ca-fetch-failed") && log.contains("certificate"), "the operator finds the reason in the log: {log}");

    let setup = Setup::new("200 OK");
    let mut trusting = setup.command();
    trusting.env("SSL_CERT_FILE", &ca_file);
    // A proxy that is set is not used.
    trusting.envs([("https_proxy", "http://127.0.0.1:1"), ("HTTPS_PROXY", "http://127.0.0.1:1"), ("ALL_PROXY", "http://127.0.0.1:1")]);
    let service = Running::start_with(trusting);
    let (status, answer) = service.post("/api/client-cas", &setup.cookie(), &body).unwrap();
    assert_eq!(status, "HTTP/1.0 201 Created", "{answer}");
    let id = serde_json::from_str::<serde_json::Value>(&answer).unwrap()["id"].as_str().unwrap().to_owned();
    let refresh = format!("/api/client-cas/{id}/refresh");
    assert_eq!(service.post(&refresh, &setup.cookie(), "{}").unwrap().0, "HTTP/1.0 200 OK");
}

/// The service and the command are both processes here, so that a kill is one.
#[test]
fn a_waiting_command_outlasts_a_killed_and_a_stopped_service_and_no_log_line_holds_what_it_collects() {
    let key = PrivateKey::new();
    // OpenBao does not hand out the key for a signature while `stalls` is set, and says when it was asked.
    let stalls = Arc::new(AtomicBool::new(false));
    let (asked, was_asked) = mpsc::channel();
    let setup = Setup::with_openbao({
        let (key, stalls) = (key.to_prefixed_string(), stalls.clone());
        move |request| match request.contains("/operators/alice") {
            true if stalls.swap(false, Ordering::SeqCst) => {
                asked.send(()).unwrap();
                thread::sleep(Duration::from_secs(3));
                ("503 Service Unavailable", "{}".to_owned())
            }
            true => ("200 OK", serde_json::json!({ "data": { "data": { "private-key": key.as_str() } } }).to_string()),
            false => ("200 OK", "{}".to_owned()),
        }
    });
    let service = Running::start(&setup);
    let cookie = &setup.cookie();
    assert_eq!(service.post("/api/key", cookie, "").unwrap().0, "HTTP/1.0 201 Created");

    let kynes = |args: &[&str]| {
        let mut command = setup.client();
        command.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    };
    let request = ["request", "--as", "other:x", "--label", "demo", "--directive", "Be careful", "--wait", "--json"];
    // Starts a request and returns once it is stored, with its id and the content to approve.
    let start = || {
        let mut child = kynes(&request).spawn().unwrap();
        let mut stderr = BufReader::new(child.stderr.take().unwrap());
        let mut lines = [String::new(), String::new()];
        for line in &mut lines {
            stderr.read_line(line).unwrap();
        }
        assert!(lines[1].contains("An operator reviews it at"), "{lines:?}");
        let id = lines[0].split([' ', ':']).nth(1).unwrap().to_owned();
        (child, stderr, id)
    };
    let approval = r#"{"label":"demo","subject":{"kind":"other","id":"x"},"directives":["Be careful"]}"#;

    // Killed while it signs. The command that waits hears of it from the service that is started next.
    let (child, mut stderr, id) = start();
    stalls.store(true, Ordering::SeqCst);
    let mut service = thread::scope(|scope| {
        let approving = scope.spawn(|| service.post(&format!("/api/requests/{id}/approve"), cookie, approval));
        was_asked.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(Command::new("kill").args(["-KILL", &service.child.id().to_string()]).status().unwrap().success());
        assert_eq!(approving.join().unwrap(), None);
        Running::start(&setup)
    });
    let output = child.wait_with_output().unwrap();
    let mut said = String::new();
    stderr.read_to_string(&mut said).unwrap();
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains("the service stopped while it was signing the token"), "{said}");
    assert!(String::from_utf8(output.stdout).unwrap().contains(r#""status":"interrupted""#));

    // Stopped while the command waits: it does not keep the service from stopping.
    let (child, _stderr, id) = start();
    thread::sleep(Duration::from_millis(300));
    let started = Instant::now();
    let mut log = String::new();
    assert!(Command::new("kill").args(["-TERM", &service.child.id().to_string()]).status().unwrap().success());
    assert!(service.child.wait().unwrap().success());
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    service.stderr.take().unwrap().read_to_string(&mut log).unwrap();
    let service = Running::start(&setup);
    assert_eq!(service.post(&format!("/api/requests/{id}/approve"), cookie, approval).unwrap().0, "HTTP/1.0 201 Created");
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    let outcome: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let token_file = outcome["token-file"].as_str().unwrap();
    let verified = kynes(&["verify", "--as", "other:x", "--token-file", token_file]).output().unwrap();
    assert_eq!(verified.status.code(), Some(0), "{}", String::from_utf8_lossy(&verified.stdout));

    log.push_str(&service.stop_and_read_stderr());
    let token = std::fs::read_to_string(token_file).unwrap();
    let pickup_secret = std::fs::read_to_string(Path::new(token_file).with_file_name("pickup-secret")).unwrap();
    for secret in [token.trim(), &pickup_secret] {
        assert!(!log.contains(secret), "{log}");
    }
}

/// A voucher that is approved, refused in each way, fails to be signed and fails to be stored, so that everything the service writes about one is written.
#[test]
fn no_log_line_and_no_file_of_the_service_holds_a_voucher() {
    let key = PrivateKey::new().to_prefixed_string();
    let down = Arc::new(AtomicBool::new(false));
    let setup = Setup::with_openbao({
        let down = down.clone();
        move |request| match request.contains("/operators/alice") {
            true if down.load(Ordering::SeqCst) => ("503 Service Unavailable", "{}".to_owned()),
            true => ("200 OK", serde_json::json!({ "data": { "data": { "private-key": key.as_str() } } }).to_string()),
            false => ("200 OK", "{}".to_owned()),
        }
    });
    let service = Running::start(&setup);
    let cookie = &setup.cookie();
    assert_eq!(service.post("/api/key", cookie, "").unwrap().0, "HTTP/1.0 201 Created");
    let terms = r#"{"label":"demo","grants":[{"name":"merge","value":"x","delegable":false}],"limits":{"max-tokens":3}}"#;
    let (status, created) = service.post("/api/vouchers", cookie, terms).unwrap();
    assert_eq!(status, "HTTP/1.0 201 Created", "{created}");
    let created: serde_json::Value = serde_json::from_str(&created).unwrap();
    let voucher = created["text"].as_str().unwrap();

    let presents = |args: &[&str]| {
        let output = setup
            .client()
            .envs([("HOME", setup.path("home").to_str().unwrap()), ("KYNES_VOUCHER", voucher)])
            .args(["request", "--as", "other:x", "--wait", "--timeout", "2s"])
            .args(args)
            .output()
            .unwrap();
        (output.status.code(), String::from_utf8(output.stderr).unwrap())
    };
    let database = |sql: &str| rusqlite::Connection::open(setup.path("state/kynes.db")).unwrap().execute_batch(sql).unwrap();
    let fail = |what: &str| database(&format!("CREATE TRIGGER fail BEFORE {what} BEGIN SELECT RAISE(ABORT, 'disk full'); END;"));
    let expect = |args: &[&str], code: i32, says: &str| {
        let (ended, stderr) = presents(args);
        assert_eq!(ended, Some(code), "{stderr}");
        assert!(stderr.contains(says), "{stderr}");
    };
    expect(&[], 0, "Request ");
    expect(&["--grant", "merge=y"], 1, "rejected (grants[0])");
    down.store(true, Ordering::SeqCst);
    expect(&[], 3, "The key store could not be reached");
    down.store(false, Ordering::SeqCst);
    for (what, says) in [("INSERT ON requests", "database could not be reached"), ("INSERT ON tokens", "signed and could not be stored")] {
        fail(what);
        expect(&[], 3, says);
        database("DROP TRIGGER fail;");
    }
    // In places where it does not belong.
    let label = format!(r#"{{"label":"{voucher}","subject":{{"kind":"other","id":"x"}}}}"#);
    for (path, body) in [("/api/tokens", label.as_str()), (&format!("/api/tokens/{voucher}/revoke"), "{}"), ("/api/key", &label)] {
        let (status, answer) = service.post(path, cookie, body).unwrap();
        assert!(status.starts_with("HTTP/1.0 4") && !answer.contains(voucher), "{path}: {status} {answer}");
    }
    for path in [format!("/api/public/operators/{voucher}"), format!("/api/tokens?state={voucher}"), format!("/vouchers/{voucher}")] {
        assert!(!service.get_with_headers(&path, &[("Cookie", cookie)]).1.contains(voucher), "{path}");
    }
    let cancel = format!("/api/vouchers/{}/cancel", created["voucher"]["id"].as_str().unwrap());
    assert_eq!(service.post(&cancel, cookie, r#"{"revoke-tokens":true}"#).unwrap().0, "HTTP/1.0 200 OK");
    expect(&[], 1, "rejected (voucher-cancelled)");

    let secret = voucher.strip_prefix("kynes-voucher.").unwrap();
    let files: Vec<PathBuf> = std::fs::read_dir(setup.path("state")).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert!(files.contains(&setup.path("state/kynes.db")));
    for file in files {
        assert!(!String::from_utf8_lossy(&std::fs::read(&file).unwrap()).contains(secret), "{}", file.display());
    }
    let log = service.stop_and_read_stderr();
    for written in ["503 custody-unavailable", "503 storage-unavailable", "503 token-not-stored"] {
        assert!(log.contains(written), "{log}");
    }
    assert!(!log.contains(secret), "{log}");
}

/// What a sign-in provider sends is logged when it refuses, and so is a claim that is no handle.
#[test]
fn no_log_line_holds_a_voucher_that_the_sign_in_provider_sends() {
    const SECRET: &str = "Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3-_Ab3";
    let voucher = format!("kynes-voucher.{SECRET}");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let provider = runtime.block_on(oidc::StandIn::start(([127, 0, 0, 1], 0).into(), oidc::Options::default())).unwrap();
    provider.set_user(oidc::User::operator(&voucher));
    let setup = Setup::new("200 OK");
    let secret = oidc::Options::default().client_secret;
    setup.configure(&[("https://id.example.com", provider.issuer()), ("{ value: client-secret }", &format!("{{ value: {secret} }}"))]);
    let service = Running::start(&setup);
    let header = |head: &str, name: &str| {
        let found = head.lines().find_map(|line| line.to_lowercase().starts_with(name).then(|| line[name.len()..].trim().to_owned()));
        found.unwrap_or_else(|| panic!("no {name} in {head}"))
    };
    // Starts a sign-in as a browser does, and returns its cookie and where the provider is.
    let start = || {
        let (head, _) = service.head_and_body("/auth/login", &[]);
        let cookie = header(&head, "set-cookie:").split(';').next().unwrap().to_owned();
        (cookie, Url::parse(&header(&head, "location:")).unwrap())
    };
    let back = |cookie: &str, query: &str| {
        let (head, _) = service.head_and_body(&format!("/auth/callback?{query}"), &[("Cookie", cookie)]);
        assert!(header(&head, "location:").starts_with("/sign-in?refused="), "{head}");
        assert!(!head.contains(SECRET), "{head}");
    };
    let (cookie, authorize) = start();
    let state = authorize.query_pairs().find(|(name, _)| name == "state").unwrap().1.into_owned();
    back(&cookie, &format!("error=denied+for+{voucher}&state={state}"));

    let (cookie, authorize) = start();
    kynes::config::vault::ensure_tls_provider();
    let browser = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let answer = runtime.block_on(browser.get(authorize).send()).unwrap();
    let callback = Url::parse(answer.headers()["location"].to_str().unwrap()).unwrap();
    back(&cookie, callback.query().unwrap());

    let log = service.stop_and_read_stderr();
    assert!(log.contains(r#"the provider did not authorize: "denied for kynes-voucher.<redacted>""#), "{log}");
    assert!(log.contains(r#"is "kynes-voucher.<redacted>", which is not a valid handle"#), "{log}");
    assert!(!log.contains(SECRET), "{log}");
}

#[test]
fn five_xx_responses_redact_internal_paths_while_logging_diagnostics_to_stderr() {
    let setup = Setup::new("200 OK");
    let cookie_key_file = setup.path("cookie.key");
    std::fs::write(&cookie_key_file, COOKIE_KEY).unwrap();
    setup.configure(&[(&format!("cookie-key: {{ value: {COOKIE_KEY} }}"), "cookie-key: { file: cookie.key }")]);
    let service = Running::start(&setup);
    let state_dir = setup.dir.path().display().to_string();

    // 500 internal: removing the file-backed cookie key fails session verification without leaking the path.
    std::fs::remove_file(&cookie_key_file).unwrap();
    let (status, body) = service.get_with_headers("/api/me", &[("Cookie", "kynes_session=AAAAAAAAAAAAAAAA")]);
    assert_eq!(status, "HTTP/1.0 500 Internal Server Error", "{body}");
    assert!(body.contains(r#""code":"internal""#), "{body}");
    assert!(!body.contains("cookie.key") && !body.contains(&state_dir), "cookie key path leaked: {body}");

    // 503 custody-unavailable: removing the OpenBao socket fails /healthz without leaking the socket path.
    std::fs::remove_file(setup.path("openbao.sock")).unwrap();
    let (status, body) = service.get("/healthz");
    assert_eq!(status, "HTTP/1.0 503 Service Unavailable", "{body}");
    assert!(body.contains(r#""code":"custody-unavailable""#), "{body}");
    assert!(!body.contains("openbao.sock") && !body.contains(&state_dir), "OpenBao socket path leaked: {body}");

    // 503 storage-unavailable: dropping database tables fails public reads without leaking the database path.
    let db_path = setup.path("state/kynes.db");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute("DROP TABLE tokens", []).unwrap();
    conn.execute("DROP TABLE operators", []).unwrap();
    drop(conn);
    let (status, body) = service.get("/api/public/operators");
    assert_eq!(status, "HTTP/1.0 503 Service Unavailable", "{body}");
    assert!(body.contains(r#""code":"storage-unavailable""#), "{body}");
    assert!(!body.contains("kynes.db") && !body.contains(&state_dir), "database path leaked: {body}");

    let stderr = service.stop_and_read_stderr();
    assert!(stderr.contains("error: 500 internal:") && stderr.contains("cookie.key"), "missing 500 diagnostic in stderr:\n{stderr}");
    assert!(
        stderr.contains("error: 503 custody-unavailable:") && stderr.contains("openbao.sock"),
        "missing custody diagnostic in stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("error: 503 storage-unavailable:") && stderr.contains("kynes.db"),
        "missing storage diagnostic in stderr:\n{stderr}"
    );
}
