//! The credentials of the clients whose agents call the service: HTTP Basic, with a client's name and the secret it shares with the service.
//!
//! [`require`] is one layer around every path under `/api/agent/`, so a route added there cannot be left open. [`Clients::authenticate`] is the check itself, which a handler that waited calls again before it answers. It is the seam for a stronger proof of who is calling.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::hmac;
use ring::rand::SystemRandom;

use crate::config::secret::Secret;
use crate::server::Service;
use crate::server::api::ApiError;

/// What a 401 from an agent endpoint asks for.
const CHALLENGE: HeaderValue = HeaderValue::from_static("Basic realm=\"Kynes agent endpoints\", charset=\"UTF-8\"");

/// The clients the service accepts, by name, each with the source of its secret.
#[derive(Clone, Debug, Default)]
pub struct Clients(BTreeMap<String, Secret>);

/// The name of the client that sent a request to an agent endpoint, which [`require`] gives the handler.
#[derive(Clone, Debug)]
pub struct Client(pub String);

impl Clients {
    pub fn new(secrets: BTreeMap<String, Secret>) -> Clients {
        Clients(secrets)
    }

    /// The client whose name and secret are in `headers`. Only that client's secret is read, each time, so a changed one takes effect at once.
    pub async fn authenticate(&self, headers: &HeaderMap) -> Result<Client, ApiError> {
        let (name, given) = credentials(headers).ok_or_else(ApiError::client_unauthorized)?;
        let source = self.0.get(&name).ok_or_else(ApiError::client_unauthorized)?;
        let secret = source
            .resolve_client_secret()
            .await
            .map_err(|error| ApiError::client_secret_unavailable(format!("the secret of client {name} could not be read: {error}")))?;
        if same(&given, secret.expose()) { Ok(Client(name)) } else { Err(ApiError::client_unauthorized()) }
    }
}

/// The name and secret of an `Authorization: Basic` header, or `None` when there is no such header or it does not hold both.
fn credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let (scheme, encoded) = headers.get(header::AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let text = String::from_utf8(STANDARD.decode(encoded.trim()).ok()?).ok()?;
    let (name, secret) = text.split_once(':')?;
    Some((name.to_owned(), secret.to_owned()))
}

/// Whether the two are equal. The time it takes says nothing about where they differ: the comparison is of their digests under a key made for it.
fn same(given: &str, secret: &str) -> bool {
    let Ok(key) = hmac::Key::generate(hmac::HMAC_SHA256, &SystemRandom::new()) else { return false };
    hmac::verify(&key, given.as_bytes(), hmac::sign(&key, secret.as_bytes()).as_ref()).is_ok()
}

/// Answers a request without a client's credentials before anything else about it is looked at, and gives any other the client's name.
pub async fn require(State(service): State<Arc<Service>>, mut request: Request, next: Next) -> Response {
    let mut response = match service.clients().authenticate(request.headers()).await {
        Ok(client) => {
            request.extensions_mut().insert(client);
            next.run(request).await
        }
        Err(error) => error.into_response(),
    };
    if response.status() == StatusCode::UNAUTHORIZED {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, CHALLENGE);
    }
    response
}
