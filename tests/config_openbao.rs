//! The OpenBao client: reading a secret through a Unix socket, trusting only
//! what the configuration says, and reading nothing from the process's
//! `BAO_*`, `VAULT_*` or proxy variables.
//!
//! Every check is in one test because it sets process environment
//! variables, which no other test in this binary may see change.

use std::path::Path;
use std::sync::{Arc, Mutex};

use kynes::config::secret::SecretSource;
use kynes::config::{Inputs, load_server};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, UnixListener};

/// Every request a fake server or proxy received, as text.
type Log = Arc<Mutex<Vec<String>>>;

/// Answers one HTTP request on `stream` the way OpenBao would: an AppRole
/// login or a KV version 2 read of `secret/kynes/service`.
async fn answer(mut stream: impl AsyncRead + AsyncWrite + Unpin, log: Log) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let Ok(read) = stream.read(&mut buffer).await else { return };
        if read == 0 {
            return;
        }
        request.extend_from_slice(&buffer[..read]);
        let text = String::from_utf8_lossy(&request);
        if let Some(end) = text.find("\r\n\r\n") {
            let length = text
                .lines()
                .find_map(|line| line.to_lowercase().strip_prefix("content-length:").map(|value| value.trim().parse::<usize>().unwrap()))
                .unwrap_or(0);
            if request.len() >= end + 4 + length {
                break;
            }
        }
    }
    let text = String::from_utf8_lossy(&request).into_owned();
    log.lock().unwrap().push(text.clone());
    let body = if text.starts_with("POST /v1/auth/approle/login ") {
        r#"{"auth":{"client_token":"approle-token"}}"#
    } else if text.starts_with("GET /v1/secret/data/kynes/service ") {
        r#"{"data":{"data":{"cookie-key":"from-openbao"}}}"#
    } else {
        r#"{"errors":["not found"]}"#
    };
    let status = if body.contains("errors") { "404 Not Found" } else { "200 OK" };
    let response =
        format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn serve_unix(path: &Path) -> Log {
    let listener = UnixListener::bind(path).unwrap();
    let log = Log::default();
    let served = log.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(answer(stream, served.clone()));
        }
    });
    log
}

async fn serve_tcp(tls: Option<tokio_rustls::TlsAcceptor>) -> (u16, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Log::default();
    let served = log.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let log = served.clone();
            match tls.clone() {
                Some(acceptor) => {
                    tokio::spawn(async move {
                        match acceptor.accept(stream).await {
                            Ok(stream) => answer(stream, log).await,
                            Err(error) => log.lock().unwrap().push(format!("TLS handshake failed: {error}")),
                        }
                    });
                }
                None => {
                    tokio::spawn(answer(stream, log));
                }
            }
        }
    });
    (port, log)
}

/// A listener that records any connection, standing in for a proxy.
async fn proxy() -> (String, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let log = Log::default();
    let seen = log.clone();
    tokio::spawn(async move {
        while let Ok((_, peer)) = listener.accept().await {
            seen.lock().unwrap().push(format!("connection from {peer}"));
        }
    });
    (address, log)
}

fn fixture(relative: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tls").join(relative)
}

fn acceptor() -> tokio_rustls::TlsAcceptor {
    let certificates: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(fixture("server.pem")).unwrap().map(Result::unwrap).collect();
    let key = PrivateKeyDer::from_pem_file(fixture("server-key.pem")).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .unwrap();
    tokio_rustls::TlsAcceptor::from(Arc::new(config))
}

const BASE: &str = "
public-url: https://kynes.example.com
oidc:
  issuer-url: https://id.example.com
  client-id: kynes
  client-secret: { value: unused }
cookie-key: { vault: { path: kynes/service, key: cookie-key } }
";

/// Loads `server.yml` from `dir` with `env` as the configuration's
/// environment, and reads the cookie key.
async fn read_cookie_key(dir: &Path, text: &str, env: &[(&str, &str)]) -> Result<String, String> {
    std::fs::write(dir.join("server.yml"), format!("{BASE}{text}")).unwrap();
    let inputs = Inputs {
        env: env.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect(),
        cwd: dir.to_path_buf(),
        config_path: Some(dir.join("server.yml")),
        ..Inputs::default()
    };
    let (config, _) = load_server(&inputs).map_err(|problems| problems.to_string())?;
    assert!(matches!(config.cookie_key.source, SecretSource::Vault(_)));
    config.cookie_key.resolve().await.map(|secret| secret.expose().to_owned()).map_err(|error| error.to_string())
}

const SENTINELS: &[(&str, &str)] = &[
    ("VAULT_TOKEN", "sentinel-vault-token"),
    ("BAO_TOKEN", "sentinel-bao-token"),
    ("VAULT_NAMESPACE", "sentinel-vault-namespace"),
    ("BAO_NAMESPACE", "sentinel-bao-namespace"),
    ("VAULT_HEADERS", "X-Sentinel: sentinel-header"),
    ("VAULT_SKIP_VERIFY", "true"),
    ("BAO_SKIP_VERIFY", "true"),
    ("VAULT_CACERT", "/nonexistent/sentinel-ca.pem"),
    ("BAO_CACERT", "/nonexistent/sentinel-ca.pem"),
    ("VAULT_CAPATH", "/nonexistent"),
    ("VAULT_CLIENT_CERT", "/nonexistent/sentinel-cert.pem"),
    ("VAULT_CLIENT_KEY", "/nonexistent/sentinel-key.pem"),
    ("VAULT_TLS_SERVER_NAME", "sentinel.invalid"),
];

#[tokio::test(flavor = "multi_thread")]
async fn the_openbao_client_uses_only_its_configuration() {
    let (proxy_address, proxy_log) = proxy().await;
    // SAFETY: this binary has one test, so no other thread reads the
    // environment while it changes.
    unsafe {
        for (name, value) in SENTINELS {
            std::env::set_var(name, value);
        }
        for name in [
            "VAULT_ADDR",
            "BAO_ADDR",
            "VAULT_PROXY_ADDR",
            "VAULT_HTTP_PROXY",
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "http_proxy",
            "https_proxy",
            "all_proxy",
        ] {
            std::env::set_var(name, &proxy_address);
        }
        std::env::remove_var("NO_PROXY");
        std::env::remove_var("no_proxy");
    }
    let leaked = |log: &Log| log.lock().unwrap().iter().any(|request| request.contains("sentinel"));
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();

    // A socket from a relative address in the file, with a CA file that does
    // not exist: the CA file is not read for a socket.
    std::fs::create_dir(dir.join("run")).unwrap();
    let socket_log = serve_unix(&dir.join("run/bao.sock"));
    let read =
        read_cookie_key(dir, "vault:\n  address: unix://run/bao.sock\n  ca-file: missing-ca.pem\n  auth: { mode: none }\n", &[]).await;
    assert_eq!(read.as_deref(), Ok("from-openbao"));
    let requests = socket_log.lock().unwrap().clone();
    assert!(
        requests[0].starts_with("GET /v1/secret/data/kynes/service HTTP/1.1\r\n"),
        "the socket receives an origin-form request: {requests:?}"
    );
    assert!(!requests[0].to_lowercase().contains("x-vault-token"), "auth `none` sends no token: {requests:?}");

    // The same socket from `BAO_ADDR`, relative to the working directory,
    // with `BAO_TOKEN` authenticating to it, and an AppRole login.
    let read = read_cookie_key(
        dir,
        "vault:\n  ca-file: missing-ca.pem\n",
        &[("BAO_ADDR", "unix://run/bao.sock"), ("BAO_TOKEN", "configured-token")],
    )
    .await;
    assert_eq!(read.as_deref(), Ok("from-openbao"));
    assert!(socket_log.lock().unwrap()[1].to_lowercase().contains("x-vault-token: configured-token"), "{:?}", socket_log.lock().unwrap());
    std::fs::write(dir.join("secret-id"), "the-secret-id\n").unwrap();
    let read = read_cookie_key(dir, "vault:\n  address: unix://run/bao.sock\n  namespace: team\n  auth: { mode: approle, role-id: the-role, secret-id: { file: secret-id } }\n", &[]).await;
    assert_eq!(read.as_deref(), Ok("from-openbao"));
    let requests = socket_log.lock().unwrap().clone();
    assert!(
        requests[2].starts_with("POST /v1/auth/approle/login ")
            && requests[2].contains(r#""role_id":"the-role""#)
            && requests[2].contains(r#""secret_id":"the-secret-id""#),
        "{requests:?}"
    );
    assert!(
        requests[3].to_lowercase().contains("x-vault-token: approle-token")
            && requests[3].to_lowercase().contains("x-vault-namespace: team"),
        "{requests:?}"
    );
    assert!(!leaked(&socket_log), "no sentinel reached the socket: {requests:?}");

    // Plain HTTP over TCP goes straight to the server, not to the proxy.
    let (port, http_log) = serve_tcp(None).await;
    let read = read_cookie_key(dir, &format!("vault:\n  address: http://127.0.0.1:{port}\n  auth: {{ mode: none }}\n"), &[]).await;
    assert_eq!(read.as_deref(), Ok("from-openbao"));
    assert!(!leaked(&http_log), "{:?}", http_log.lock().unwrap());

    // HTTPS with a certificate the system does not trust is refused, even
    // with `VAULT_SKIP_VERIFY=true` in the environment.
    let (port, https_log) = serve_tcp(Some(acceptor())).await;
    let read = read_cookie_key(dir, &format!("vault:\n  address: https://localhost:{port}\n  auth: {{ mode: none }}\n"), &[]).await;
    let error = read.expect_err("an untrusted certificate is refused");
    assert!(error.contains("cannot reach OpenBao"), "{error}");
    assert!(https_log.lock().unwrap().iter().all(|entry| entry.starts_with("TLS handshake failed")), "{:?}", https_log.lock().unwrap());

    // The configured CA file is trusted.
    let read = read_cookie_key(
        dir,
        &format!("vault:\n  address: https://localhost:{port}\n  ca-file: {}\n  auth: {{ mode: none }}\n", fixture("ca.pem").display()),
        &[],
    )
    .await;
    assert_eq!(read.as_deref(), Ok("from-openbao"));
    assert!(!leaked(&https_log), "{:?}", https_log.lock().unwrap());

    assert!(proxy_log.lock().unwrap().is_empty(), "nothing reaches the proxy: {:?}", proxy_log.lock().unwrap());
}
