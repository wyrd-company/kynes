//! A client's secret read from a real OpenBao by both sides: the service, which `kynes serve` runs as an operator runs it, and the command line, which `kynes request` runs as an agent does. Each authenticates with a token of its own whose policy reaches only what it reads.
//!
//! It is ignored by `task test` and `cargo test`, which need neither Docker nor the network. `task test:openbao` runs it.

#[path = "support/openbao.rs"]
mod openbao;

use std::path::Path;
use std::process::Command;

use openbao::{OpenBao, Running};
use reqwest::Method;
use serde_json::json;

const FIRST: &str = "the-first-secret-of-the-workspace-in-openbao";
const RENEWED: &str = "the-renewed-secret-of-the-workspace-in-openbao";

/// Writes a token that can read the paths under `secret/` in `readable`, and nothing else, to `file`.
async fn token(openbao: &OpenBao, name: &str, readable: &[&str], file: &Path) {
    let policy: String = readable.iter().map(|path| format!("path \"secret/data/{path}\" {{ capabilities = [\"read\"] }}\n")).collect();
    openbao.call(Method::PUT, &format!("sys/policies/acl/{name}"), Some(json!({ "policy": policy }))).await;
    let created = openbao.call(Method::POST, "auth/token/create", Some(json!({ "policies": [name], "ttl": "10m" }))).await;
    std::fs::write(file, created["auth"]["client_token"].as_str().unwrap()).unwrap();
}

#[tokio::test]
#[ignore = "needs an OpenBao development server in Docker: run `task test:openbao`"]
async fn the_service_and_the_command_line_each_read_a_client_s_secret_from_openbao() {
    let openbao = OpenBao::from_environment();
    let keep = async |client: &str, secret: &str| {
        let body = json!({ "data": { "secret": secret } });
        openbao.call(Method::POST, &format!("secret/data/kynes/clients/{client}"), Some(body)).await
    };
    keep("my-workspace", FIRST).await;
    keep("another", "the-secret-of-another-client-in-openbao").await;
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str| dir.path().join(name);
    token(&openbao, "kynes-service", &["kynes/operators/*", "kynes/clients/*"], &file("service-token")).await;
    token(&openbao, "kynes-my-workspace", &["kynes/clients/my-workspace"], &file("workspace-token")).await;

    let source = |client: &str| format!("{{ vault: {{ path: kynes/clients/{client}, key: secret }} }}");
    let config = format!(
        "listen-address: 127.0.0.1:0\n\
         public-url: http://kynes.test\n\
         state-dir: state\n\
         oidc:\n  issuer-url: https://id.example.com\n  client-id: kynes\n  client-secret: {{ value: client-secret }}\n\
         cookie-key: {{ value: a-cookie-key-for-this-test-of-at-least-32-bytes }}\n\
         clients:\n  my-workspace: {}\n  another: {}\n\
         vault:\n  address: {}\n  auth: {{ mode: token, token: {{ file: service-token }} }}\n",
        source("my-workspace"),
        source("another"),
        openbao.address
    );
    std::fs::write(file("server.yml"), config).unwrap();
    let kynes = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
        command.env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default()).env("HOME", dir.path()).current_dir(dir.path());
        command
    };
    let mut serve = kynes();
    serve.args(["serve", "--config", "server.yml"]);
    let service = Running::start(serve);
    let url = format!("http://{}", service.address);

    // The command line's own source, which reaches this client's secret alone.
    let from_openbao = |client: &str| {
        let auth = "{ mode: token, token: { file: workspace-token } }";
        format!("{{ vault: {{ address: '{}', path: kynes/clients/{client}, key: secret, auth: {auth} }} }}", openbao.address)
    };
    let mut printed = String::new();
    let mut request = |secret: String, name: &str| {
        std::fs::write(file("credentials.yml"), format!("{url}: {{ name: {name}, secret: {secret} }}\n")).unwrap();
        let output = kynes()
            .args(["request", "--as", "other:x", "--label", "demo", "--service-url", &url, "--credentials", "credentials.yml"])
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        printed.push_str(&text);
        (output.status.code().unwrap(), text)
    };
    let (code, text) = request(from_openbao("my-workspace"), "my-workspace");
    assert_eq!(code, 0, "{text}");
    let (code, text) = request(from_openbao("another"), "another");
    assert_eq!(code, 2, "its OpenBao token does not reach another client's secret: {text}");
    assert!(text.contains("OpenBao") && text.contains("403"), "{text}");

    // Both sides read a new secret at the next request, and the old one is refused.
    keep("my-workspace", RENEWED).await;
    let (code, text) = request(from_openbao("my-workspace"), "my-workspace");
    assert_eq!(code, 0, "{text}");
    let (code, text) = request(format!("{{ value: {FIRST} }}"), "my-workspace");
    assert_eq!(code, 2, "{text}");

    let log = service.stop();
    for secret in [FIRST, RENEWED] {
        assert!(!log.contains(secret) && !printed.contains(secret), "{log}{printed}");
    }
}
