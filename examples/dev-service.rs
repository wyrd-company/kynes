//! A Kynes service for developing and testing the web interface, with no OpenBao and no sign-in provider.
//!
//! It keeps keys in memory and its database in a scratch directory that it removes when it stops, and it adds two routes the real service does not have. `GET /dev/sign-in?operator=<handle>` starts a session for that operator, the way the sign-in callback does, and sends the browser to `/`. `GET /dev/storing?works=false` makes storing a token fail, as a full disk does, and `works=true` ends that. It never reads the workspace's OpenBao settings.
//!
//! ```sh
//! cargo run --example dev-service              # http://127.0.0.1:8080
//! cargo run --example dev-service -- 127.0.0.1:0
//! ```
//!
//! The one argument is the address to listen on. It prints `listening on <url>` on standard error once it accepts requests. It trusts one client, `development`, whose private key is `examples/development-client-key`. It also takes the URL of a client CA on a loopback address over `http`.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use kynes::agent_auth::PublicKeyLine;
use kynes::config::secret::{Secret, SecretSource, SecretString};
use kynes::server::auth::Sessions;
use kynes::server::custody::Memory;
use kynes::server::store::Store;
use kynes::server::store::clients::{KeyRecord, KeyStatus};
use kynes::server::{Service, router};
use reqwest::Url;
use serde::Deserialize;
use tokio::net::TcpListener;

/// The key of the one client, `development`. The browser test and the documentation's captures submit requests with its private key, which is as public as this one.
const CLIENT_KEY: &str = include_str!("development-client-key.pub");

/// Trusts [`CLIENT_KEY`], as if it had enrolled and an operator had approved it.
async fn trust_the_client(store: &Store) {
    let PublicKeyLine { text, fingerprint } = PublicKeyLine::parse(CLIENT_KEY).expect("the committed key is a public key");
    let id = "0".repeat(32);
    let key = KeyRecord {
        id: id.clone(),
        public_key: text,
        fingerprint,
        status: KeyStatus::Pending,
        label: None,
        created_at: 0,
        approved_by: None,
        approved_at: None,
        revoked_by: None,
        revoked_at: None,
    };
    store.enroll_client_key(key, 1).await.expect("the scratch database takes the key");
    store.approve_client_key(&id, "development", "development", 0).await.expect("the scratch database approves the key");
}

/// A fixed cookie key: sessions from this service are worth nothing outside it.
const COOKIE_KEY: &str = "the development service's cookie key, not a secret";

#[derive(Deserialize)]
struct SignIn {
    operator: String,
}

async fn sign_in(State(service): State<Arc<Service>>, Query(query): Query<SignIn>) -> Response {
    match service.sessions().start(&query.operator, service.now()).await {
        Ok(cookie) => (StatusCode::SEE_OTHER, [(header::SET_COOKIE, cookie), (header::LOCATION, "/".parse().unwrap())]).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct Storing {
    works: bool,
}

async fn storing(State(service): State<Arc<Service>>, Query(Storing { works }): Query<Storing>) -> StatusCode {
    let fails =
        "CREATE TRIGGER storing_fails BEFORE INSERT ON tokens BEGIN SELECT RAISE(ABORT, 'the development service was told to fail'); END;";
    let change = format!("DROP TRIGGER IF EXISTS storing_fails; {}", if works { "" } else { fails });
    match rusqlite::Connection::open(service.store().path()).and_then(|database| database.execute_batch(&change)) {
        Ok(()) => StatusCode::NO_CONTENT,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[tokio::main]
async fn main() {
    let address: SocketAddr =
        std::env::args().nth(1).as_deref().unwrap_or("127.0.0.1:8080").parse().expect("the argument is an address such as 127.0.0.1:8080");
    let listener = TcpListener::bind(address).await.expect("the address is free");
    let bound = listener.local_addr().expect("the listener has an address");
    let public_url = Url::parse(&format!("http://{bound}")).expect("the address makes a URL");

    let state_dir = tempfile::tempdir().expect("a scratch directory can be created");
    let store = Store::open(state_dir.path()).expect("the scratch database opens");
    let fixed = |text: &str| Secret { source: SecretSource::Value(SecretString::new(text.to_owned())), dir: Default::default() };
    trust_the_client(&store).await;
    let sessions = Sessions::new(fixed(COOKIE_KEY), &public_url);
    let service = Arc::new(Service::new(store, Arc::new(Memory::new()), sessions).with_loopback_client_cas());

    let app = Router::new()
        .route("/dev/sign-in", get(sign_in))
        .route("/dev/storing", get(storing))
        .with_state(service.clone())
        .merge(router(service));
    eprintln!("listening on {public_url}");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            // Playwright stops its web server with a terminate signal, a person with an interrupt.
            let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signals can be handled");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
        })
        .await
        .expect("the service runs");
    drop(state_dir);
}
