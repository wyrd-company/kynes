//! Who sent an agent call: the SSH key or certificate that signed it, and whether an operator trusts that.
//!
//! [`require`] is one layer around every path under `/api/agent/`, so a route added there cannot be left open. It checks the proof over the bytes and the target as they arrived, and hands the same bytes on. A handler that waited calls [`Clients::recheck`] before it answers.
//!
//! [`crate::agent_auth`] says what a proof is, [`super::replay`] keeps one from being used twice, and [`super::authorities`] fetches the keys of certificate authorities.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::authorities::Authorities;
use super::replay::{Nonce, Refusal, Replays, is_fresh};
use crate::agent_auth::{Call, ClientKey, Envelope, NONCE_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, check_certificate, fingerprint};
use crate::server::Service;
use crate::server::api::{ApiError, check_json_header};
use crate::server::store::clients::{KeyStatus, Trust};

/// The largest body of an agent call, in bytes.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// The one path that takes a proof from a key nobody approved, by GET and POST.
pub const ENROLL_PATH: &str = "/api/agent/enroll";

/// How many proofs of trusted clients are remembered.
const MOST_AUTHENTICATED: usize = 65_536;

/// How many proofs of enrolling keys are remembered, and how many of one key. Anyone can make keys, so these take no room from trusted clients.
const MOST_ENROLLING: usize = 32_768;
const MOST_ENROLLING_PER_KEY: usize = 128;

/// The name of the client that sent an agent call, which [`require`] gives the handler.
#[derive(Clone, Debug)]
pub struct Client(pub String);

/// What signed an agent call, which [`require`] gives the handler.
#[derive(Clone, Debug)]
pub struct Signer {
    pub key: ClientKey,
    pub fingerprint: String,
    /// The certificate authority that vouches for it, by its id.
    ca: Option<String>,
}

impl Signer {
    /// How long its certificate is still valid at `now`, in Unix seconds, when it has one that ends.
    pub fn ends_in(&self, now: i64) -> Option<Duration> {
        let ClientKey::Certificate(certificate) = &self.key else { return None };
        let end = i64::try_from(certificate.valid_before()).ok()?;
        Some(Duration::from_secs(u64::try_from(end.saturating_sub(now)).unwrap_or_default()))
    }
}

/// Checks who sent agent calls.
#[derive(Debug)]
pub struct Clients {
    authenticated: Replays,
    enrolling: Replays,
    authorities: Authorities,
}

impl Default for Clients {
    fn default() -> Clients {
        Clients::new(Authorities::default())
    }
}

/// A proof as its headers give it, which says nothing before it is checked.
struct Proof {
    timestamp: String,
    at: i64,
    nonce_text: String,
    nonce: Nonce,
    envelope: Envelope,
}

impl Proof {
    /// Reads the three headers, each of which has to be there once, in its one form.
    fn read(headers: &HeaderMap) -> Option<Proof> {
        let one = |name: &str| {
            let mut values = headers.get_all(name).iter();
            let value = values.next()?.to_str().ok()?;
            values.next().is_none().then_some(value)
        };
        let (timestamp, nonce, signature) = (one(TIMESTAMP_HEADER)?, one(NONCE_HEADER)?, one(SIGNATURE_HEADER)?);
        let is_decimal = timestamp.bytes().all(|byte| byte.is_ascii_digit()) && (timestamp == "0" || !timestamp.starts_with('0'));
        Some(Proof {
            at: timestamp.parse().ok().filter(|_| is_decimal)?,
            timestamp: timestamp.to_owned(),
            nonce: URL_SAFE_NO_PAD.decode(nonce).ok()?.try_into().ok()?,
            nonce_text: nonce.to_owned(),
            envelope: Envelope::from_header(signature)?,
        })
    }
}

impl Clients {
    pub fn new(authorities: Authorities) -> Clients {
        Clients {
            authenticated: Replays::new(MOST_AUTHENTICATED, MOST_AUTHENTICATED),
            enrolling: Replays::new(MOST_ENROLLING, MOST_ENROLLING_PER_KEY),
            authorities,
        }
    }

    /// The same with room for only `most` proofs of enrolling keys, so that a test can fill it.
    pub fn with_enrolling_room(self, most: usize) -> Clients {
        Clients { enrolling: Replays::new(most, MOST_ENROLLING_PER_KEY), ..self }
    }

    pub fn authorities(&self) -> &Authorities {
        &self.authorities
    }

    /// Checks a call, and returns it as the handler takes it: with the bytes that were signed, and who signed them.
    async fn admit(&self, service: &Arc<Service>, request: Request) -> Result<Request, ApiError> {
        let now = || service.now().unix_timestamp();
        let proof = Proof::read(request.headers()).filter(|proof| is_fresh(proof.at, now())).ok_or_else(ApiError::client_unauthorized)?;
        let (mut parts, body) = request.into_parts();
        let body = axum::body::to_bytes(body, MAX_BODY_BYTES)
            .await
            .map_err(|_| ApiError::bad_request(format!("The request body is larger than {MAX_BODY_BYTES} bytes or could not be read.")))?;
        let (path, query) = (parts.uri.path(), parts.uri.query());
        let call = Call {
            method: parts.method.as_str(),
            origin: service.sessions().origin(),
            target: &format!("{}{path}{}", service.sessions().path(), query.map(|query| format!("?{query}")).unwrap_or_default()),
            body: &body,
            timestamp: &proof.timestamp,
            nonce: &proof.nonce_text,
        };
        if !proof.envelope.proves(&call) {
            return Err(ApiError::client_unauthorized());
        }
        let enrolls = path == ENROLL_PATH && (parts.method == Method::GET || parts.method == Method::POST);
        let key = proof.envelope.into_key();
        let mut signer = Signer { fingerprint: key.fingerprint(), key, ca: None };
        let replays = if enrolls {
            if !matches!(signer.key, ClientKey::Plain(_)) {
                return Err(ApiError::client_unauthorized());
            }
            &self.enrolling
        } else {
            let name = self.identify(service, &mut signer).await?;
            parts.extensions.insert(Client(name));
            &self.authenticated
        };
        replays.accept(&signer.fingerprint, proof.nonce, proof.at, now).map_err(|refusal| match refusal {
            Refusal::Stale | Refusal::Repeated => ApiError::client_unauthorized(),
            Refusal::Full => ApiError::replay_cache_full(),
        })?;
        check_content(&parts.method, &parts.headers, &body)?;
        parts.extensions.insert(signer);
        Ok(Request::from_parts(parts, Body::from(body)))
    }

    /// The name of the client that `signer` is, when an operator trusts its key or the authority that signed its certificate.
    async fn identify(&self, service: &Arc<Service>, signer: &mut Signer) -> Result<String, ApiError> {
        let refused = ApiError::client_unauthorized;
        let ClientKey::Certificate(certificate) = &signer.key else {
            return match service.store().client_trust(&signer.fingerprint, None).await?.key {
                Some(key) if key.status == KeyStatus::Approved => key.label.ok_or_else(refused),
                _ => Err(refused()),
            };
        };
        let authority = fingerprint(certificate.signature_key());
        let mut refreshed = Ok(());
        for again in [false, true] {
            let now = service.now().unix_timestamp();
            let principal = check_certificate(certificate, now).map_err(|_| refused())?.to_owned();
            let Trust { key, ca } = service.store().client_trust(&signer.fingerprint, Some(&authority)).await?;
            if key.is_some_and(|key| key.status == KeyStatus::Revoked) {
                return Err(refused());
            }
            if let Some(ca) = ca {
                if !ca.allows(&principal) {
                    return Err(refused());
                }
                signer.ca = Some(ca.id);
                return Ok(principal);
            }
            if !again {
                // Everything else about the certificate is good, so its authority may have a new key.
                refreshed = self.authorities.refresh_for(service, &principal).await;
            }
        }
        // A new key that could not be stored may be the one that is missing, so this is no refusal.
        refreshed?;
        Err(refused())
    }

    /// Checks that the signer of a call that waited is trusted still, by what is stored now.
    pub async fn recheck(&self, service: &Service, signer: &Signer) -> Result<(), ApiError> {
        let (authority, principal) = match &signer.key {
            ClientKey::Plain(_) => (None, None),
            ClientKey::Certificate(certificate) => {
                (Some(fingerprint(certificate.signature_key())), certificate.valid_principals().first().cloned())
            }
        };
        let Trust { key, ca } = service.store().client_trust(&signer.fingerprint, authority.as_deref()).await?;
        // The time counts when what is stored has been read.
        let now = service.now().unix_timestamp();
        let trusted = match principal {
            None => key.is_some_and(|key| key.status == KeyStatus::Approved),
            Some(principal) => {
                key.is_none_or(|key| key.status != KeyStatus::Revoked)
                    && ca.is_some_and(|ca| Some(&ca.id) == signer.ca.as_ref() && ca.allows(&principal))
                    && signer.ends_in(now) != Some(Duration::ZERO)
            }
        };
        if trusted { Ok(()) } else { Err(ApiError::client_unauthorized()) }
    }
}

/// Checks that a proven call has a body where one belongs, in a form that is read.
fn check_content(method: &Method, headers: &HeaderMap, body: &[u8]) -> Result<(), ApiError> {
    if headers.contains_key(header::CONTENT_ENCODING) {
        return Err(ApiError::bad_request("Send the body without a Content-Encoding."));
    }
    if method.is_safe() && !body.is_empty() {
        return Err(ApiError::bad_request(format!("A {method} request takes no body.")));
    }
    if method == Method::POST { check_json_header(headers) } else { Ok(()) }
}

/// Answers a call without a good proof before anything else about it is looked at, and gives the handler of any other the bytes that were signed and who signed them.
pub async fn require(State(service): State<Arc<Service>>, request: Request, next: Next) -> Response {
    let mut response = match service.clients().admit(&service, request).await {
        Ok(request) => next.run(request).await,
        Err(error) => error.into_response(),
    };
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
