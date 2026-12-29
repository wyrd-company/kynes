//! Sign-in with OpenID Connect, sessions, and client trust.
//!
//! A session is a cookie that holds the operator's handle and its expiry, sealed with AES-256-GCM under a key derived from the configured cookie key, so the service keeps no session state. The cookie key is read each time it is needed, so a rotated key takes effect without a restart and signs every operator out.
//!
//! Signing in through the OpenID Connect provider is in [`sign_in`], and the check of what signed an agent's call is in [`clients`].
//!
//! [`Sessions::start`] is the one way a session begins: the sign-in callback calls it once the provider has named the operator, and tests call it to act as a signed-in operator. The extractors [`Operator`] and [`Changing`] give a handler the signed-in operator's handle.

pub mod authorities;
pub mod clients;
pub mod replay;
pub mod sign_in;

use std::fmt;
use std::sync::Arc;

use axum::extract::{FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use super::Service;
use super::api::ApiError;
use crate::config::secret::Secret;
use crate::token;

/// The session cookie's name.
pub const COOKIE: &str = "kynes_session";

/// How long a session lasts.
pub const LIFETIME: Duration = Duration::hours(12);

/// The shortest cookie key accepted, in bytes.
pub const MIN_KEY_BYTES: usize = 32;

const SALT: &[u8] = b"kynes session cookie";
const INFO: &[u8] = b"aes-256-gcm";

/// Why a session could not be started or read.
#[derive(Debug, PartialEq, Eq)]
pub enum SessionError {
    /// The cookie key could not be read, or is too short.
    Key(String),
    /// The handle is not a valid handle, so no session is started for it.
    Handle(String),
    /// Sealing the cookie failed.
    Seal,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Key(message) => write!(f, "the cookie key is not usable: {message}"),
            SessionError::Handle(handle) => write!(f, "{handle:?} is not a valid operator handle"),
            SessionError::Seal => f.write_str("the session cookie could not be sealed"),
        }
    }
}

impl std::error::Error for SessionError {}

/// What a session cookie holds.
#[derive(Serialize, Deserialize)]
struct Claims {
    operator: String,
    /// When the session ends, in Unix seconds.
    expires: i64,
}

/// Starts, reads and ends sessions, and checks that a changing request comes from the service's own origin.
#[derive(Clone, Debug)]
pub struct Sessions {
    key: Secret,
    origin: String,
    public_url: String,
    secure: bool,
}

impl Sessions {
    /// Sessions sealed with `key` for the service at `public_url`. Cookies are `Secure` when the URL is HTTPS.
    pub fn new(key: Secret, public_url: &Url) -> Sessions {
        let origin = public_url.origin().ascii_serialization();
        let path = public_url.path().trim_end_matches('/');
        Sessions { key, public_url: format!("{origin}{path}"), origin, secure: public_url.scheme() == "https" }
    }

    /// The service's own origin, which a changing request's `Origin` header must equal.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The service's public base URL with no trailing slash, query, or fragment.
    pub fn public_url(&self) -> &str {
        &self.public_url
    }

    /// The path the service is published under, without a trailing slash: empty when it has none.
    pub fn path(&self) -> &str {
        &self.public_url[self.origin.len()..]
    }

    async fn sealing_key(&self) -> Result<LessSafeKey, SessionError> {
        let secret = self.key.resolve().await.map_err(|error| SessionError::Key(error.to_string()))?;
        let bytes = secret.expose().as_bytes();
        if bytes.len() < MIN_KEY_BYTES {
            return Err(SessionError::Key(format!("it is {} bytes long, and at least {MIN_KEY_BYTES} are needed", bytes.len())));
        }
        let pseudorandom = Salt::new(HKDF_SHA256, SALT).extract(bytes);
        let derived = pseudorandom.expand(&[INFO], &AES_256_GCM).map_err(|_| SessionError::Seal)?;
        Ok(LessSafeKey::new(UnboundKey::from(derived)))
    }

    /// Checks that the cookie key can be read and is long enough, for start-up.
    pub async fn check_key(&self) -> Result<(), SessionError> {
        self.sealing_key().await.map(drop)
    }

    /// Starts a session for `operator` at `now`, and returns the `Set-Cookie` header that holds it. A handle that is not valid starts no session.
    pub async fn start(&self, operator: &str, now: OffsetDateTime) -> Result<HeaderValue, SessionError> {
        if !token::is_handle(operator) {
            return Err(SessionError::Handle(operator.to_owned()));
        }
        let claims = Claims { operator: operator.to_owned(), expires: (now + LIFETIME).unix_timestamp() };
        let sealed = self.seal(COOKIE, &serde_json::to_vec(&claims).map_err(|_| SessionError::Seal)?).await?;
        let cookie = format!("{COOKIE}={sealed}; {}; Max-Age={}", self.attributes(), LIFETIME.whole_seconds());
        HeaderValue::from_str(&cookie).map_err(|_| SessionError::Seal)
    }

    /// Encrypts `plain` for the cookie `name` with a fresh nonce, and returns the cookie's value. A value sealed for one cookie does not open as another.
    pub(crate) async fn seal(&self, name: &str, plain: &[u8]) -> Result<String, SessionError> {
        let key = self.sealing_key().await?;
        let mut sealed = plain.to_vec();
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(|_| SessionError::Seal)?;
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(name.as_bytes()), &mut sealed)
            .map_err(|_| SessionError::Seal)?;
        let mut value = nonce.to_vec();
        value.extend_from_slice(&sealed);
        Ok(URL_SAFE_NO_PAD.encode(value))
    }

    /// Decrypts the value of the cookie `name`, or returns `None` when it was sealed with another key or for another cookie, or altered.
    pub(crate) async fn open(&self, name: &str, value: &str) -> Result<Option<Vec<u8>>, SessionError> {
        let Ok(mut sealed) = URL_SAFE_NO_PAD.decode(value) else { return Ok(None) };
        if sealed.len() < NONCE_LEN {
            return Ok(None);
        }
        let key = self.sealing_key().await?;
        let mut contents = sealed.split_off(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(&sealed).map_err(|_| SessionError::Seal)?;
        let Ok(plain) = key.open_in_place(nonce, Aad::from(name.as_bytes()), &mut contents) else { return Ok(None) };
        Ok(Some(plain.to_vec()))
    }

    /// The `Set-Cookie` header that ends a session.
    pub fn end(&self) -> HeaderValue {
        HeaderValue::from_str(&format!("{COOKIE}=; {}; Max-Age=0", self.attributes())).expect("the cookie attributes are ASCII")
    }

    /// Whether cookies are `Secure`, because the public URL is HTTPS.
    pub fn is_secure(&self) -> bool {
        self.secure
    }

    fn attributes(&self) -> &'static str {
        if self.secure { "Path=/; HttpOnly; SameSite=Lax; Secure" } else { "Path=/; HttpOnly; SameSite=Lax" }
    }

    /// The signed-in operator named by the session cookie in `headers` at `now`, or `None` when there is no session, or it was sealed with another key, altered or has expired.
    pub async fn operator(&self, headers: &HeaderMap, now: OffsetDateTime) -> Result<Option<String>, SessionError> {
        let Some(value) = cookie(headers, COOKIE) else { return Ok(None) };
        let Some(plain) = self.open(COOKIE, value).await? else { return Ok(None) };
        let Ok(claims) = serde_json::from_slice::<Claims>(&plain) else { return Ok(None) };
        if claims.expires <= now.unix_timestamp() || !token::is_handle(&claims.operator) {
            return Ok(None);
        }
        Ok(Some(claims.operator))
    }
}

/// The value of the cookie `name` from the request's `Cookie` headers.
pub(crate) fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(found, _)| *found == name)
        .map(|(_, value)| value)
        .filter(|value| !value.is_empty())
}

/// The signed-in operator's handle. Without a session the request is answered 401 `signed-out`.
pub struct Operator(pub String);

impl FromRequestParts<Arc<Service>> for Operator {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, service: &Arc<Service>) -> Result<Self, ApiError> {
        match service.sessions().operator(&parts.headers, service.now()).await {
            Ok(Some(operator)) => Ok(Operator(operator)),
            Ok(None) => Err(ApiError::signed_out()),
            Err(error) => Err(ApiError::internal(error.to_string())),
        }
    }
}

/// The session operator that [`require_page_operator`] compared with the page's header. The layer reads the cookie once and the handler takes this identity from the request extensions.
#[derive(Clone)]
pub struct Changing(pub String);

impl FromRequestParts<Arc<Service>> for Changing {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _service: &Arc<Service>) -> Result<Self, ApiError> {
        parts.extensions.get::<Changing>().cloned().ok_or_else(|| ApiError::internal("Missing page operator check."))
    }
}

/// Checks the origin, content type and page operator before a session handler reads the body.
pub(super) async fn require_page_operator(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    check_change(request.method(), request.headers(), service.sessions().origin())?;
    let mut named = request.headers().get_all("kynes-operator").iter();
    if named.next().map(HeaderValue::as_bytes) != Some(operator.as_bytes()) || named.next().is_some() {
        return Err(ApiError::operator_changed());
    }
    request.extensions_mut().insert(Changing(operator));
    Ok(next.run(request).await)
}

/// Refuses a request that is not a GET unless it comes from `origin` with a JSON content type.
pub fn check_change(method: &Method, headers: &HeaderMap, origin: &str) -> Result<(), ApiError> {
    if method == Method::GET || method == Method::HEAD {
        return Ok(());
    }
    if headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()) != Some(origin) {
        return Err(ApiError::cross_origin(origin));
    }
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"));
    if !json {
        return Err(ApiError::not_json());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::secret::{SecretSource, SecretString};

    fn sessions(key: &str, url: &str) -> Sessions {
        let key = Secret { source: SecretSource::Value(SecretString::new(key.to_owned())), dir: Default::default() };
        Sessions::new(key, &Url::parse(url).unwrap())
    }

    const KEY: &str = "a cookie key that is at least 32 bytes long";

    fn request_cookie(set_cookie: &HeaderValue) -> HeaderMap {
        let pair = set_cookie.to_str().unwrap().split(';').next().unwrap().to_owned();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(&format!("other=1; {pair}")).unwrap());
        headers
    }

    #[tokio::test]
    async fn a_session_names_its_operator_until_it_expires() {
        let sessions = sessions(KEY, "https://kynes.example.com");
        let now = OffsetDateTime::now_utc();
        let set_cookie = sessions.start("alice", now).await.unwrap();
        let text = set_cookie.to_str().unwrap();
        for attribute in ["HttpOnly", "SameSite=Lax", "Secure", "Path=/", "Max-Age=43200"] {
            assert!(text.contains(attribute), "{text}");
        }
        assert!(!text.contains("alice"), "the handle is encrypted: {text}");
        let headers = request_cookie(&set_cookie);
        assert_eq!(sessions.operator(&headers, now).await.unwrap().as_deref(), Some("alice"));
        assert_eq!(sessions.operator(&headers, now + LIFETIME).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_cookie_is_secure_only_for_https() {
        let set_cookie = sessions(KEY, "http://127.0.0.1:8080").start("alice", OffsetDateTime::now_utc()).await.unwrap();
        assert!(!set_cookie.to_str().unwrap().contains("Secure"));
    }

    #[tokio::test]
    async fn another_key_or_an_altered_cookie_names_no_one() {
        let now = OffsetDateTime::now_utc();
        let set_cookie = sessions(KEY, "https://kynes.example.com").start("alice", now).await.unwrap();
        let other = sessions("another cookie key that is at least 32 bytes", "https://kynes.example.com");
        assert_eq!(other.operator(&request_cookie(&set_cookie), now).await.unwrap(), None);

        let value = set_cookie.to_str().unwrap().split(';').next().unwrap().strip_prefix("kynes_session=").unwrap().to_owned();
        let mut bytes = value.into_bytes();
        bytes[20] = if bytes[20] == b'A' { b'B' } else { b'A' };
        let altered = HeaderValue::from_str(&format!("kynes_session={}", String::from_utf8(bytes).unwrap())).unwrap();
        let ours = sessions(KEY, "https://kynes.example.com");
        assert_eq!(ours.operator(&request_cookie(&altered), now).await.unwrap(), None);
        assert_eq!(ours.operator(&HeaderMap::new(), now).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_short_key_and_an_invalid_handle_start_no_session() {
        let now = OffsetDateTime::now_utc();
        let short = sessions("short", "https://kynes.example.com");
        assert!(matches!(short.start("alice", now).await, Err(SessionError::Key(_))));
        assert!(matches!(short.check_key().await, Err(SessionError::Key(_))));
        let sessions = sessions(KEY, "https://kynes.example.com");
        assert_eq!(sessions.start("Alice", now).await, Err(SessionError::Handle("Alice".to_owned())));
    }

    #[test]
    fn a_change_needs_the_service_s_origin_and_a_json_content_type() {
        let origin = "https://kynes.example.com";
        let mut headers = HeaderMap::new();
        assert!(check_change(&Method::GET, &headers, origin).is_ok());
        assert_eq!(check_change(&Method::POST, &headers, origin).unwrap_err().code(), "cross-origin");
        headers.insert(header::ORIGIN, HeaderValue::from_static("https://elsewhere.example.com"));
        assert_eq!(check_change(&Method::POST, &headers, origin).unwrap_err().code(), "cross-origin");
        headers.insert(header::ORIGIN, HeaderValue::from_static("https://kynes.example.com"));
        assert_eq!(check_change(&Method::POST, &headers, origin).unwrap_err().code(), "not-json");
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        assert_eq!(check_change(&Method::PUT, &headers, origin).unwrap_err().code(), "not-json");
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
        assert!(check_change(&Method::POST, &headers, origin).is_ok());
    }
}
