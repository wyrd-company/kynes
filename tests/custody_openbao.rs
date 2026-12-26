//! Key custody against a real OpenBao: the development server that `task test:openbao` starts in Docker and removes. The test runs `kynes serve` as an operator runs it, authenticating with an AppRole whose policy reaches only the keys' path. A keypair is created and a token signed through the HTTP interface, and the private key, read back from OpenBao, is then looked for in every response, the service's output and the database.
//!
//! It is ignored by `task test` and `cargo test`, which need neither Docker nor the network.

#[path = "support/openbao.rs"]
mod openbao;
mod support;

use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::str::FromStr;

use base64::Engine;
use kynes::config::secret::{Secret, SecretSource, SecretString};
use kynes::server::auth::Sessions;
use kynes::token::{self, Context, PrivateKey, PublicKey, Reason};
use openbao::{OpenBao, Running};
use reqwest::{Method, Url};
use serde_json::{Value, json};
use support::OpenApi;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const PUBLIC_URL: &str = "http://kynes.test";
const COOKIE_KEY: &str = "a-cookie-key-for-the-custody-test-of-at-least-32-bytes";

/// Every exchange with the service, checked against the OpenAPI document and kept to search afterwards.
struct Client {
    http: reqwest::Client,
    base: String,
    cookie: String,
    openapi: OpenApi,
    seen: Vec<String>,
}

impl Client {
    async fn call(&mut self, method: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = self.http.request(method.clone(), format!("{}{path}", self.base)).header("Cookie", &self.cookie);
        if method != Method::GET {
            request = request.header("Origin", PUBLIC_URL).header("Content-Type", "application/json").header("Kynes-Operator", "alice");
        }
        if let Some(body) = &body {
            request = request.body(body.to_string());
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let headers = format!("{:?}", response.headers());
        let content_type = response.headers().get("content-type").and_then(|value| value.to_str().ok()).map(str::to_owned);
        let bytes = response.bytes().await.unwrap();
        if let Err(error) = self.openapi.check(method.as_str(), path, body.as_ref(), status, content_type.as_deref(), &bytes) {
            panic!("the exchange differs from the OpenAPI document: {error}");
        }
        self.seen.push(format!("{headers}\n{}", String::from_utf8_lossy(&bytes)));
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
}

/// Every row of every table in the database, as text, and the file's raw bytes.
fn database(path: &std::path::Path) -> (String, Vec<u8>) {
    let connection = rusqlite::Connection::open(path).unwrap();
    let tables: Vec<String> = connection
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut text = String::new();
    for table in tables {
        let mut statement = connection.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = statement.column_count();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for column in 0..columns {
                let value: rusqlite::types::Value = row.get(column).unwrap();
                text.push_str(&format!("{value:?}\n"));
            }
        }
    }
    drop(connection);
    (text, std::fs::read(path).unwrap())
}

#[tokio::test]
#[ignore = "needs an OpenBao development server in Docker: run `task test:openbao`"]
async fn openbao_custody_signs_with_a_key_that_appears_in_no_response_log_line_or_database_row() {
    let openbao = OpenBao::from_environment();
    let http = openbao.http.clone();
    let (role_id, secret_id) = openbao.approle().await;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("secret-id"), format!("{secret_id}\n")).unwrap();
    let config = format!(
        "listen-address: 127.0.0.1:0\n\
         public-url: {PUBLIC_URL}\n\
         state-dir: state\n\
         oidc:\n  issuer-url: https://id.example.com\n  client-id: kynes\n  client-secret: {{ value: client-secret }}\n\
         cookie-key: {{ value: {COOKIE_KEY} }}\n\
         vault:\n  address: {}\n  auth:\n    mode: approle\n    role-id: {role_id}\n    secret-id: {{ file: secret-id }}\n",
        openbao.address
    );
    std::fs::write(dir.path().join("server.yml"), config).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
    command.env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default()).current_dir(dir.path());
    command.args(["serve", "--config"]).arg(dir.path().join("server.yml"));
    let service = Running::start(command);

    let sessions = Sessions::new(
        Secret { source: SecretSource::Value(SecretString::new(COOKIE_KEY.to_owned())), dir: Default::default() },
        &Url::parse(PUBLIC_URL).unwrap(),
    );
    let set_cookie = sessions.start("alice", OffsetDateTime::now_utc()).await.unwrap();
    let mut client = Client {
        http,
        base: format!("http://{}", service.address),
        cookie: set_cookie.to_str().unwrap().split(';').next().unwrap().to_owned(),
        openapi: OpenApi::load(),
        seen: Vec::new(),
    };

    // A keypair is created once.
    let (status, created) = client.call(Method::POST, "/api/key", None).await;
    assert_eq!(status, 201, "{created}");
    let published = created["public-key"].as_str().unwrap().to_owned();
    assert_eq!(client.call(Method::POST, "/api/key", None).await.0, 409);

    // The private key is in OpenBao, where the configuration says, and matches the published key.
    let stored = openbao.call(Method::GET, "secret/data/kynes/operators/alice", None).await;
    let prefixed = stored["data"]["data"]["private-key"].as_str().unwrap().to_owned();
    let private = PrivateKey::from_str(&prefixed).unwrap();
    assert_eq!(private.public(), PublicKey::from_str(&published).unwrap());

    // A token is signed with it, verifies with the published key, and is revoked.
    let expires = (OffsetDateTime::now_utc() + time::Duration::days(1)).replace_nanosecond(0).unwrap().format(&Rfc3339).unwrap();
    let request = json!({
        "label": "Kynes release night",
        "subject": { "kind": "t3-thread", "id": "lead-thread" },
        "operator-choice": { "delegable": true },
        "grants": [{ "name": "merge", "value": "wyrd-company/kynes", "delegable": true }],
        "directives": ["Do not merge until CI is green"],
        "expires-at": expires
    });
    let (status, entry) = client.call(Method::POST, "/api/tokens", Some(request)).await;
    assert_eq!(status, 201, "{entry}");
    let text = entry["token"].as_str().unwrap().to_owned();
    for path in ["/api/me", "/api/tokens?state=all", "/api/public/operators", "/api/public/operators/alice"] {
        assert_eq!(client.call(Method::GET, path, None).await.0, 200, "{path}");
    }
    let (_, operator) = client.call(Method::GET, "/api/public/operators/alice", None).await;
    let keys = HashMap::from([("alice".to_owned(), PublicKey::from_str(operator["public-key"].as_str().unwrap()).unwrap())]);
    let verify = |revoked: &Value| {
        let revoked: HashSet<String> = revoked["revoked"].as_array().unwrap().iter().map(|id| id.as_str().unwrap().to_owned()).collect();
        let context = Context { now: OffsetDateTime::now_utc(), keys: &keys, revoked: Some(revoked), holder: None, asked: Vec::new() };
        token::verify(&text, &context)
    };
    let (_, revoked) = client.call(Method::GET, "/api/public/revocations", None).await;
    assert!(verify(&revoked).valid, "{:?}", verify(&revoked));
    let (status, _) = client.call(Method::POST, &format!("/api/tokens/{}/revoke", entry["id"].as_str().unwrap()), None).await;
    assert_eq!(status, 200);
    let (_, revoked) = client.call(Method::GET, "/api/public/revocations", None).await;
    assert_eq!(verify(&revoked).reason, Some(Reason::Revoked));

    // The private key appears nowhere outside OpenBao.
    let output = service.stop();
    let (rows, file) = database(&dir.path().join("state/kynes.db"));
    assert!(rows.contains(&text), "the database holds the token, so the search reads it");
    let bytes = private.to_bytes();
    let needles = [
        private.to_bytes_hex(),
        prefixed.clone(),
        base64::engine::general_purpose::STANDARD.encode(&*bytes),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&*bytes),
    ];
    for needle in &needles {
        for (place, haystack) in
            [("a response", client.seen.join("\n")), ("the service's output", output.clone()), ("a database row", rows.clone())]
        {
            assert!(!haystack.contains(needle.as_str()), "the private key is in {place}:\n{haystack}");
        }
        assert!(!file.windows(needle.len()).any(|window| window == needle.as_bytes()), "the private key is in kynes.db");
    }
    assert!(!file.windows(bytes.len()).any(|window| window == &bytes[..]), "the private key's bytes are in kynes.db");
    println!("checked {} responses, {} bytes of output and {} bytes of database", client.seen.len(), output.len(), file.len());
}
