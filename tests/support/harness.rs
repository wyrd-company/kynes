//! The service under test: its router on a clock the test moves, with keys in memory and a database in a scratch directory. Every exchange a test makes is held to `docs/specifications/http-api.openapi.yml`.

#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use kynes::config::secret::{Secret, SecretSource, SecretString};
use kynes::server::auth::Sessions;
use kynes::server::custody::{Custody, Memory};
use kynes::server::store::{FILE_NAME, Store};
use kynes::server::{Service, router};
use kynes::token::PublicKey;
use reqwest::Url;
use serde_json::{Value, json};
use tempfile::TempDir;
use time::OffsetDateTime;
use time::macros::datetime;
use tower::ServiceExt;

use crate::support::OpenApi;
use crate::support::ssh::{Identity, approve_in};

pub const PUBLIC_URL: &str = "https://kynes.example.com";
pub const COOKIE_KEY: &str = "a cookie key for the tests, at least 32 bytes";

/// A service on a clock the test moves, with its keys in memory and its database in a scratch directory.
pub struct Harness {
    pub router: Router,
    pub service: Arc<Service>,
    pub custody: Arc<Memory>,
    pub clock: Arc<Mutex<OffsetDateTime>>,
    pub openapi: OpenApi,
    pub state_dir: TempDir,
}

/// A response, already checked against the OpenAPI document.
#[derive(Debug)]
pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub text: String,
    pub body: Value,
}

impl Answer {
    pub fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or_default()
    }
}

/// A signed-in operator and their cookie.
#[derive(Clone)]
pub struct Session {
    pub operator: String,
    pub cookie: String,
}

/// A client of the services under test, whose key an operator has approved.
#[derive(Clone, Copy, Debug)]
pub struct Client {
    pub name: &'static str,
    seed: u8,
}

pub const WORKSPACE: Client = Client { name: "workspace", seed: 1 };
pub const OTHER: Client = Client { name: "other", seed: 2 };

impl Client {
    pub fn identity(self) -> Identity {
        Identity::plain(self.seed)
    }
}

pub fn key_secret(text: &str) -> Secret {
    Secret { source: SecretSource::Value(SecretString::new(text.to_owned())), dir: Default::default() }
}

impl Harness {
    pub fn new() -> Harness {
        Harness::open(tempfile::tempdir().unwrap())
    }

    /// A service on the state in `state_dir`.
    pub fn open(state_dir: TempDir) -> Harness {
        let custody = Arc::new(Memory::new());
        Harness { custody: custody.clone(), ..Harness::with_custody(state_dir, custody) }
    }

    /// A service on the state in `state_dir` that signs with `custody`.
    pub fn with_custody(state_dir: TempDir, signer: Arc<dyn Custody>) -> Harness {
        Harness::at(PUBLIC_URL, state_dir, signer)
    }

    /// The same, published at `public_url`.
    pub fn at(public_url: &str, state_dir: TempDir, signer: Arc<dyn Custody>) -> Harness {
        Harness::with_service(public_url, state_dir, signer, |service| service)
    }

    /// The same, with what `change` makes of the service.
    pub fn with_service(
        public_url: &str,
        state_dir: TempDir,
        signer: Arc<dyn Custody>,
        change: impl FnOnce(Service) -> Service,
    ) -> Harness {
        let store = Store::open(state_dir.path()).unwrap();
        for client in [WORKSPACE, OTHER] {
            approve_in(store.path(), &client.identity(), client.name);
        }
        let sessions = Sessions::new(key_secret(COOKIE_KEY), &Url::parse(public_url).unwrap());
        let clock = Arc::new(Mutex::new(datetime!(2026-12-16 08:00 UTC)));
        let read = clock.clone();
        let service = Service::new(store, signer, sessions).with_loopback_client_cas().with_clock(Arc::new(move || *read.lock().unwrap()));
        let service = Arc::new(change(service));
        let custody = Arc::new(Memory::new());
        Harness { router: router(service.clone()), service, custody, clock, openapi: OpenApi::load(), state_dir }
    }

    /// The state directory, once this service has stopped.
    pub fn stop(self) -> TempDir {
        let Harness { router, service, state_dir, .. } = self;
        drop((router, service));
        state_dir
    }

    pub fn now(&self) -> OffsetDateTime {
        *self.clock.lock().unwrap()
    }

    pub fn advance(&self, by: time::Duration) {
        *self.clock.lock().unwrap() += by;
    }

    /// Acts as a signed-in operator, the way the sign-in callback starts a session.
    pub async fn sign_in(&self, operator: &str) -> Session {
        let set_cookie = self.service.sessions().start(operator, self.now()).await.unwrap();
        Session { operator: operator.to_owned(), cookie: set_cookie.to_str().unwrap().split(';').next().unwrap().to_owned() }
    }

    /// Sends a request as the web interface does: a changing request from the service's own origin with a JSON body.
    pub async fn call(&self, method: Method, uri: &str, session: Option<&Session>, body: Option<Value>) -> Answer {
        let mut request = Request::builder().method(method.clone()).uri(uri);
        if let Some(session) = session {
            request = request.header(header::COOKIE, &session.cookie);
            if !method.is_safe() {
                request = request.header("kynes-operator", &session.operator);
            }
        }
        if method != Method::GET {
            request = request.header(header::ORIGIN, PUBLIC_URL).header(header::CONTENT_TYPE, "application/json");
        }
        let body_text = body.as_ref().map(Value::to_string).unwrap_or_default();
        self.send(request.body(Body::from(body_text)).unwrap(), body.as_ref()).await
    }

    pub async fn get(&self, uri: &str, session: Option<&Session>) -> Answer {
        self.call(Method::GET, uri, session, None).await
    }

    pub async fn post(&self, uri: &str, session: &Session, body: Value) -> Answer {
        self.call(Method::POST, uri, Some(session), Some(body)).await
    }

    /// Calls an agent endpoint, signed with the key of `client`, as the command line does.
    pub async fn agent_call(&self, method: Method, uri: &str, client: Option<&Client>, body: Option<Value>) -> Answer {
        self.signed_call(method, uri, client.map(|client| client.identity()).as_ref(), body).await
    }

    /// Calls an agent endpoint, signed by `signer`.
    pub async fn signed_call(&self, method: Method, uri: &str, signer: Option<&Identity>, body: Option<Value>) -> Answer {
        let text = body.as_ref().map(Value::to_string).unwrap_or_default();
        let mut request = Request::builder().method(method.clone()).uri(uri).header(header::CONTENT_TYPE, "application/json");
        for (name, value) in signer.into_iter().flat_map(|signer| self.proof(signer, &method, uri, text.as_bytes())) {
            request = request.header(name, value);
        }
        self.send(request.body(Body::from(text)).unwrap(), body.as_ref()).await
    }

    /// The headers that prove that `signer` makes this call now.
    pub fn proof(&self, signer: &Identity, method: &Method, uri: &str, body: &[u8]) -> [(&'static str, String); 3] {
        signer.headers(method.as_str(), PUBLIC_URL, uri, body, self.now().unix_timestamp())
    }

    /// Submits a request for the token that `proposed` describes, from the client `workspace`.
    pub async fn submit(&self, proposed: &Value) -> Answer {
        self.agent_call(Method::POST, "/api/agent/requests", Some(&WORKSPACE), Some(submission(proposed))).await
    }

    /// Submits a request for the token that `proposed` describes, and returns what collects it.
    pub async fn submit_to_collect(&self, proposed: &Value) -> Pickup {
        let pickup = Pickup::new();
        let submitted = self.submit_body(&pickup.submission(proposed)).await;
        assert_eq!((submitted.status, &submitted.body["id"]), (StatusCode::CREATED, &json!(pickup.id())), "{}", submitted.text);
        pickup
    }

    /// Submits exactly `body`, from the client `workspace`.
    pub async fn submit_body(&self, body: &Value) -> Answer {
        self.agent_call(Method::POST, "/api/agent/requests", Some(&WORKSPACE), Some(body.clone())).await
    }

    /// Collects what `pickup` is for, waiting for up to `wait` seconds, from the client `workspace`.
    pub async fn collect(&self, pickup: &Pickup, wait: u64) -> Answer {
        let body = json!({ "pickup-secret": pickup.secret, "wait-seconds": wait });
        self.agent_call(Method::POST, &pickup.uri(), Some(&WORKSPACE), Some(body)).await
    }

    pub async fn approve(&self, pickup: &Pickup, session: &Session, content: &Value) -> Answer {
        self.post(&format!("/api/requests/{}/approve", pickup.id()), session, content.clone()).await
    }

    pub async fn deny(&self, pickup: &Pickup, session: &Session) -> Answer {
        self.call(Method::POST, &format!("/api/requests/{}/deny", pickup.id()), Some(session), None).await
    }

    /// Makes storing a token fail, or work again.
    pub fn fail_storing(&self, fail: bool) {
        let connection = rusqlite::Connection::open(self.state_dir.path().join(FILE_NAME)).unwrap();
        let sql = if fail {
            "CREATE TRIGGER fail_token_insert BEFORE INSERT ON tokens BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        } else {
            "DROP TRIGGER fail_token_insert;"
        };
        connection.execute_batch(sql).unwrap();
    }

    /// Sends any request and checks the exchange against the OpenAPI document.
    pub async fn send(&self, request: Request<Body>, sent: Option<&Value>) -> Answer {
        let (method, uri) = (request.method().clone(), request.uri().to_string());
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok());
        if let Err(error) = self.openapi.check(method.as_str(), &uri, sent, parts.status.as_u16(), content_type, &bytes) {
            panic!("the exchange differs from the OpenAPI document: {error}");
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Answer { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), text }
    }

    /// Signs `operator` in and creates their keypair.
    pub async fn operator_with_keypair(&self, operator: &str) -> Session {
        let session = self.sign_in(operator).await;
        let created = self.call(Method::POST, "/api/key", Some(&session), None).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
        session
    }

    /// Every row of every table in the database, as text.
    pub fn database_text(&self) -> String {
        let connection = rusqlite::Connection::open(self.state_dir.path().join(FILE_NAME)).unwrap();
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
        text
    }
}

/// The token request of the issue's acceptance scenario.
pub fn release_night(expires_at: &str) -> Value {
    json!({
        "label": "Kynes release night",
        "subject": { "kind": "t3-thread", "id": "lead-thread" },
        "operator-choice": { "delegable": true },
        "grants": [
            { "name": "merge", "value": "wyrd-company/kynes", "delegable": true },
            { "name": "release", "value": "wyrd-company/kynes", "delegable": false }
        ],
        "directives": ["Do not merge until CI is green"],
        "expires-at": expires_at
    })
}

/// A token request as an agent submits it, with a pickup secret of its own.
pub fn submission(proposed: &Value) -> Value {
    Pickup::new().submission(proposed)
}

/// The pickup secret that a client makes for one request.
pub struct Pickup {
    pub secret: String,
}

impl Pickup {
    pub fn new() -> Pickup {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        Pickup { secret: format!("pickup-secret-{}", MADE.fetch_add(1, Ordering::SeqCst)) }
    }

    pub fn hash(&self) -> String {
        let digest = ring::digest::digest(&ring::digest::SHA256, self.secret.as_bytes());
        digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    pub fn id(&self) -> String {
        self.hash()[..32].to_owned()
    }

    pub fn uri(&self) -> String {
        format!("/api/agent/requests/{}/pickup", self.id())
    }

    pub fn submission(&self, proposed: &Value) -> Value {
        let mut submission = proposed.clone();
        if submission.get("kind").is_none() {
            submission["kind"] = json!("token");
        }
        submission["pickup-hash"] = json!(self.hash());
        submission
    }
}

pub fn public_key(text: &str) -> PublicKey {
    text.parse().unwrap()
}
