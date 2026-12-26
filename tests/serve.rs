//! `kynes serve`, run as an operator runs it: from the server configuration, and failing with a clear message when the configuration, the state directory, the cookie key or OpenBao is unusable. OpenBao is a stand-in on a Unix socket that answers the start-up check.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Output, Stdio};
use std::thread;

use tempfile::TempDir;

const COOKIE_KEY: &str = "a-cookie-key-for-the-tests-of-at-least-32-bytes";

/// A stand-in OpenBao on a Unix socket that answers each request with `status` and an empty JSON object.
fn stand_in_openbao(path: &Path, status: &'static str) {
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
            let response =
                format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
            let _ = stream.write_all(response.as_bytes());
        }
    });
}

/// A scratch directory with a server configuration whose relative paths are in it.
struct Setup {
    dir: TempDir,
}

impl Setup {
    fn new(openbao_status: &'static str) -> Setup {
        let setup = Setup { dir: tempfile::tempdir().unwrap() };
        stand_in_openbao(&setup.path("openbao.sock"), openbao_status);
        setup.configure(&[]);
        setup
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    /// Writes `server.yml`, with each `(from, to)` replacement applied.
    fn configure(&self, replacements: &[(&str, &str)]) {
        let mut text = format!(
            "listen-address: 127.0.0.1:0\n\
             public-url: http://kynes.test\n\
             state-dir: state\n\
             oidc:\n  issuer-url: https://id.example.com\n  client-id: kynes\n  client-secret: {{ value: client-secret }}\n\
             cookie-key: {{ value: {COOKIE_KEY} }}\n\
             vault:\n  address: unix://openbao.sock\n  auth: {{ mode: token, token: {{ value: a-token }} }}\n"
        );
        for (from, to) in replacements {
            assert!(text.contains(from), "{from}");
            text = text.replace(from, to);
        }
        std::fs::write(self.path("server.yml"), text).unwrap();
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
        let mut child = setup.command().stderr(Stdio::piped()).spawn().unwrap();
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
        let mut stream = TcpStream::connect(&self.address).unwrap();
        write!(stream, "GET {path} HTTP/1.0\r\nHost: {}\r\n", self.address).unwrap();
        for (name, value) in headers {
            write!(stream, "{name}: {value}\r\n").unwrap();
        }
        write!(stream, "\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (head.lines().next().unwrap().to_owned(), body.to_owned())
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
    setup.configure(&[("public-url: http://kynes.test\n", "")]);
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

#[test]
fn the_service_accepts_the_agents_of_its_clients_and_no_log_line_holds_a_secret() {
    const SECRET: &str = "the-workspace-secret-of-at-least-32-characters";
    const WRONG: &str = "another-secret-that-has-at-least-32-characters";
    let setup = Setup::new("200 OK");
    std::fs::write(setup.path("workspace.secret"), format!("{SECRET}\n")).unwrap();
    let clients = "clients: { workspace: { file: workspace.secret }, broken: { file: missing.secret } }\ncookie-key:";
    setup.configure(&[("cookie-key:", clients)]);
    let service = Running::start(&setup);
    let url = format!("http://{}", service.address);
    let request = |name: &str, secret: &str| {
        let credentials = format!("{url}: {{ name: {name}, secret: {{ value: {secret} }} }}\n");
        std::fs::write(setup.path("credentials.yml"), credentials).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_kynes"))
            .env_clear()
            .env("HOME", setup.dir.path())
            .current_dir(setup.dir.path())
            .args(["request", "--as", "other:x", "--label", "demo", "--service-url", &url, "--credentials", "credentials.yml"])
            .output()
            .unwrap();
        (output.status.code(), String::from_utf8(output.stderr).unwrap())
    };
    let (code, stderr) = request("workspace", SECRET);
    assert_eq!(code, Some(0), "{stderr}");
    for (name, secret) in [("workspace", WRONG), ("unknown", SECRET)] {
        let (code, stderr) = request(name, secret);
        assert_eq!(code, Some(2), "{name}: {stderr}");
    }
    let (code, stderr) = request("broken", SECRET);
    assert_eq!(code, Some(3), "{stderr}");
    assert!(stderr.contains("The client's secret could not be read."), "{stderr}");
    assert!(!stderr.contains("missing.secret"), "{stderr}");

    let log = service.stop_and_read_stderr();
    assert!(log.contains("error: 503 client-secret-unavailable: the secret of client broken") && log.contains("missing.secret"), "{log}");
    assert!(!log.contains(SECRET) && !log.contains(WRONG), "{log}");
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
