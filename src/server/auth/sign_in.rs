//! Signing in through the configured OpenID Connect provider: the authorization code flow with PKCE, as a confidential client, against any provider that publishes discovery metadata.
//!
//! The service keeps no state, so a sign-in in progress lives in the browser: `/auth/login` seals its PKCE verifier, `state` and nonce into the short-lived cookie `kynes_sign_in`, scoped to `/auth/callback`, with the same key as the session cookie, and the callback opens it. The callback reads the operator's handle from the configured claim in the ID token, and asks the user-info endpoint only when the ID token lacks the claim. It then starts a session with [`Sessions::start`](super::Sessions::start).
//!
//! A refused or failed sign-in sends the browser to `/sign-in?refused=<reason>`, where the web interface says why. The reasons are a fixed set, so no text from the provider reaches the page; for `missing-claim` and `invalid-handle` the redirect also names the configured claim in `claim`. The details go to the service's log.
//!
//! The provider's metadata is discovered on each sign-in and the client secret and cookie key are read each time they are used, so a rotated secret or provider key takes effect without a restart. The HTTP client to the provider follows no redirects, as OAuth 2 requires, and uses no proxy.

use std::fmt;
use std::sync::{Arc, OnceLock};

use axum::extract::rejection::QueryRejection;
use axum::extract::{FromRequest, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use openidconnect::core::{
    CoreAuthDisplay, CoreAuthPrompt, CoreAuthenticationFlow, CoreErrorResponseType, CoreGenderClaim, CoreJsonWebKey,
    CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm, CoreProviderMetadata, CoreRevocableToken, CoreRevocationErrorResponse,
    CoreTokenIntrospectionResponse, CoreTokenType,
};
use openidconnect::{
    AdditionalClaims, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EmptyExtraTokenFields, EndpointMaybeSet, EndpointNotSet,
    EndpointSet, IdTokenFields, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    StandardErrorResponse, StandardTokenResponse, TokenResponse, UserInfoClaims,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::Duration;

use super::{Service, cookie};
use crate::config::OidcConfig;
use crate::config::vault::ensure_tls_provider;
use crate::server::api::NoInput;
use crate::server::log::log;
use crate::token;

/// The cookie that holds a sign-in in progress.
pub const FLOW_COOKIE: &str = "kynes_sign_in";

/// How long a sign-in may take between `/auth/login` and the callback.
pub const FLOW_LIFETIME: Duration = Duration::minutes(10);

/// Where the provider sends the browser back.
pub const CALLBACK_PATH: &str = "/auth/callback";

/// Where a refused sign-in sends the browser.
pub const REFUSED_PATH: &str = "/sign-in";

/// How long one request to the provider may take.
const PROVIDER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Discovery documents, key sets, token and user-info responses are a few KiB.
const MAX_PROVIDER_RESPONSE: usize = 1024 * 1024;

/// The ID token signatures accepted: the asymmetric ones, never HMAC with the client secret.
const SIGNING_ALGORITHMS: [CoreJwsSigningAlgorithm; 10] = [
    CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
    CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha384,
    CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha512,
    CoreJwsSigningAlgorithm::RsaSsaPssSha256,
    CoreJwsSigningAlgorithm::RsaSsaPssSha384,
    CoreJwsSigningAlgorithm::RsaSsaPssSha512,
    CoreJwsSigningAlgorithm::EcdsaP256Sha256,
    CoreJwsSigningAlgorithm::EcdsaP384Sha384,
    CoreJwsSigningAlgorithm::EcdsaP521Sha512,
    CoreJwsSigningAlgorithm::EdDsa,
];

/// Why a sign-in was refused, as the web interface reads it from `refused`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The provider sent no value for the configured claim.
    MissingClaim,
    /// The claim's value is not a valid operator handle.
    InvalidHandle,
    /// The sign-in did not complete: the provider could not be reached or refused, the sign-in expired or was started in another browser, or a check failed.
    Failed,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Refusal::MissingClaim => "missing-claim",
            Refusal::InvalidHandle => "invalid-handle",
            Refusal::Failed => "failed",
        }
    }
}

/// The provider's settings and the callback URL, for building a client on each sign-in.
#[derive(Clone, Debug)]
pub struct SignIn {
    oidc: OidcConfig,
    redirect: Url,
}

impl SignIn {
    /// Sign-in through the provider in `oidc`, for the service at `public_url`, whose callback is `/auth/callback` on that origin.
    pub fn new(oidc: OidcConfig, public_url: &Url) -> SignIn {
        let mut redirect = public_url.clone();
        redirect.set_path(CALLBACK_PATH);
        redirect.set_query(None);
        redirect.set_fragment(None);
        SignIn { oidc, redirect }
    }

    /// The redirect URI to register with the provider.
    pub fn redirect_uri(&self) -> &Url {
        &self.redirect
    }

    /// The issuer as the provider may write it. A URL type always ends a bare host with `/`, and most providers write their issuer without it, so both are tried, in that order; discovery fails unless the metadata names the issuer exactly.
    fn issuers(&self) -> Vec<String> {
        let text = self.oidc.issuer_url.as_str();
        match text.strip_suffix('/') {
            Some(bare) if self.oidc.issuer_url.path() == "/" && self.oidc.issuer_url.query().is_none() => {
                vec![bare.to_owned(), text.to_owned()]
            }
            _ => vec![text.to_owned()],
        }
    }

    async fn discover(&self) -> Result<CoreProviderMetadata, String> {
        let mut first = None;
        for issuer in self.issuers() {
            let url = IssuerUrl::new(issuer.clone()).map_err(|error| format!("the issuer URL {issuer} is not usable: {error}"))?;
            match CoreProviderMetadata::discover_async(url, &send).await {
                Ok(metadata) => return Ok(metadata),
                Err(openidconnect::DiscoveryError::Validation(message)) if first.is_none() => {
                    first = Some(format!("the provider's metadata is not valid for {issuer}: {message}"));
                }
                Err(error) => return Err(first.unwrap_or_else(|| format!("discovery at {issuer} failed: {}", chain(&error)))),
            }
        }
        Err(first.unwrap_or_else(|| "discovery failed".to_owned()))
    }

    fn client(&self, metadata: CoreProviderMetadata, secret: Option<ClientSecret>) -> Result<Client, String> {
        let redirect = RedirectUrl::new(self.redirect.to_string()).map_err(|error| format!("the callback URL is not usable: {error}"))?;
        Ok(Client::from_provider_metadata(metadata, ClientId::new(self.oidc.client_id.clone()), secret).set_redirect_uri(redirect))
    }
}

/// Every claim the provider sent besides the standard ones, so the configured claim can be read by name.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct OtherClaims {
    #[serde(flatten)]
    claims: Map<String, Value>,
}

impl AdditionalClaims for OtherClaims {}

type IdTokenResponse = StandardTokenResponse<
    IdTokenFields<OtherClaims, EmptyExtraTokenFields, CoreGenderClaim, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm>,
    CoreTokenType,
>;

/// `CoreClient` with every other claim kept, as built from discovery.
type Client = openidconnect::Client<
    OtherClaims,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    IdTokenResponse,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointMaybeSet,
    EndpointMaybeSet,
>;

/// What the sign-in cookie holds between `/auth/login` and the callback.
#[derive(Serialize, Deserialize)]
struct Flow {
    state: String,
    nonce: String,
    verifier: String,
    /// When the sign-in expires, in Unix seconds.
    expires: i64,
}

/// An error from the provider's HTTP exchange.
#[derive(Debug)]
pub struct ProviderError(String);

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProviderError {}

/// The HTTP client to the provider. It follows no redirects, as OAuth 2 requires, and uses no proxy.
fn http_client() -> Result<&'static reqwest::Client, ProviderError> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    ensure_tls_provider();
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PROVIDER_TIMEOUT)
        .build()
        .map_err(|error| ProviderError(format!("cannot build the HTTP client: {error}")))?;
    Ok(CLIENT.get_or_init(|| client))
}

/// Sends one request to the provider, refusing a response larger than [`MAX_PROVIDER_RESPONSE`].
async fn send(request: openidconnect::HttpRequest) -> Result<openidconnect::HttpResponse, ProviderError> {
    let (parts, body) = request.into_parts();
    let mut response = http_client()?
        .request(parts.method, parts.uri.to_string())
        .headers(parts.headers)
        .body(body)
        .send()
        .await
        .map_err(|error| ProviderError(format!("the request to {} failed: {}", parts.uri, chain(&error))))?;
    let mut answer = axum::http::Response::builder().status(response.status());
    if let Some(headers) = answer.headers_mut() {
        *headers = response.headers().clone();
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| ProviderError(format!("reading the response failed: {error}")))? {
        if bytes.len() + chunk.len() > MAX_PROVIDER_RESPONSE {
            return Err(ProviderError("the provider's response is too large".to_owned()));
        }
        bytes.extend_from_slice(&chunk);
    }
    answer.body(bytes).map_err(|error| ProviderError(format!("the provider's response is not usable: {error}")))
}

/// An error and its sources, on one line.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

fn see_other(location: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response
}

/// Sends the browser to the page that says why the sign-in was refused, and logs the detail.
fn refuse(refusal: Refusal, claim: &str, detail: &str) -> Response {
    log!("sign-in refused ({}): {detail}", refusal.code());
    let mut location = Url::parse("http://kynes.invalid").expect("a fixed URL");
    location.set_path(REFUSED_PATH);
    {
        let mut query = location.query_pairs_mut();
        query.append_pair("refused", refusal.code());
        if refusal != Refusal::Failed {
            query.append_pair("claim", claim);
        }
    }
    let query = location.query().unwrap_or_default();
    see_other(&format!("{REFUSED_PATH}?{query}"))
}

impl Service {
    fn flow_cookie(&self, value: &str, max_age: i64) -> Result<HeaderValue, String> {
        let secure = if self.sessions().is_secure() { "; Secure" } else { "" };
        HeaderValue::from_str(&format!("{FLOW_COOKIE}={value}; Path={CALLBACK_PATH}; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"))
            .map_err(|_| "the sign-in cookie is not a header value".to_owned())
    }
}

/// `GET /auth/login`: sends the browser to the provider with a fresh PKCE challenge, `state` and nonce, which the sign-in cookie keeps.
pub async fn login(State(service): State<Arc<Service>>) -> Response {
    let Some(sign_in) = service.sign_in() else {
        return refuse(Refusal::Failed, "", "sign-in is not configured");
    };
    let started = async {
        let metadata = sign_in.discover().await?;
        let client = sign_in.client(metadata, None)?;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client
            .authorize_url(CoreAuthenticationFlow::AuthorizationCode, CsrfToken::new_random, Nonce::new_random)
            .set_pkce_challenge(challenge);
        for scope in sign_in.oidc.scopes.iter().filter(|scope| *scope != "openid") {
            request = request.add_scope(Scope::new(scope.clone()));
        }
        let (url, state, nonce) = request.url();
        let flow = Flow {
            state: state.secret().clone(),
            nonce: nonce.secret().clone(),
            verifier: verifier.secret().clone(),
            expires: (service.now() + FLOW_LIFETIME).unix_timestamp(),
        };
        let plain = serde_json::to_vec(&flow).map_err(|error| error.to_string())?;
        let sealed = service.sessions().seal(FLOW_COOKIE, &plain).await.map_err(|error| error.to_string())?;
        let cookie = service.flow_cookie(&sealed, FLOW_LIFETIME.whole_seconds())?;
        Ok::<_, String>((url, cookie))
    };
    match started.await {
        Ok((url, cookie)) => {
            let mut response = see_other(url.as_str());
            response.headers_mut().insert(header::SET_COOKIE, cookie);
            response
        }
        Err(detail) => refuse(Refusal::Failed, "", &format!("the sign-in could not start: {detail}")),
    }
}

/// The query the provider sends the browser back with.
#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// `GET /auth/callback`: completes the sign-in this browser started, and starts a session for the operator the claim names. The sign-in cookie is cleared whatever the outcome.
pub async fn callback(State(service): State<Arc<Service>>, headers: HeaderMap, query: Result<Query<Callback>, QueryRejection>) -> Response {
    let claim = service.sign_in().map(|sign_in| sign_in.oidc.claim.clone()).unwrap_or_default();
    let mut response = match complete(&service, &headers, query).await {
        Ok(set_cookie) => {
            let mut response = see_other("/");
            response.headers_mut().insert(header::SET_COOKIE, set_cookie);
            response
        }
        Err((refusal, detail)) => refuse(refusal, &claim, &detail),
    };
    if let Ok(clear) = service.flow_cookie("", 0) {
        response.headers_mut().append(header::SET_COOKIE, clear);
    }
    response
}

type Refused = (Refusal, String);

fn failed(detail: impl Into<String>) -> Refused {
    (Refusal::Failed, detail.into())
}

/// Checks the callback against the sign-in cookie, exchanges the code, reads the claim, and returns the session's `Set-Cookie` header.
async fn complete(service: &Service, headers: &HeaderMap, query: Result<Query<Callback>, QueryRejection>) -> Result<HeaderValue, Refused> {
    let sign_in = service.sign_in().ok_or_else(|| failed("sign-in is not configured"))?;
    let Query(query) = query.map_err(|error| failed(format!("the callback's query is not usable: {error}")))?;
    let value = cookie(headers, FLOW_COOKIE).ok_or_else(|| failed("no sign-in was started in this browser, or it expired"))?;
    let plain = service
        .sessions()
        .open(FLOW_COOKIE, value)
        .await
        .map_err(|error| failed(error.to_string()))?
        .ok_or_else(|| failed("the sign-in cookie was sealed with another key or altered"))?;
    let flow: Flow = serde_json::from_slice(&plain).map_err(|_| failed("the sign-in cookie is not usable"))?;
    if flow.expires <= service.now().unix_timestamp() {
        return Err(failed("the sign-in expired before the provider sent the browser back"));
    }
    if query.state.as_deref() != Some(flow.state.as_str()) {
        return Err(failed("the callback's state does not match the sign-in started in this browser"));
    }
    if let Some(error) = &query.error {
        return Err(failed(format!("the provider did not authorize: {error:?}")));
    }
    let code = query.code.ok_or_else(|| failed("the callback has no code"))?;

    let metadata = sign_in.discover().await.map_err(failed)?;
    let secret = sign_in.oidc.client_secret.resolve().await.map_err(|error| failed(format!("the client secret is not usable: {error}")))?;
    let client = sign_in.client(metadata, Some(ClientSecret::new(secret.expose().to_owned()))).map_err(failed)?;
    let tokens = client
        .exchange_code(AuthorizationCode::new(code))
        .map_err(|error| failed(format!("the code cannot be exchanged: {error}")))?
        .set_pkce_verifier(PkceCodeVerifier::new(flow.verifier))
        .request_async(&send)
        .await
        .map_err(|error| failed(format!("the provider did not exchange the code: {}", chain(&error))))?;
    let id_token = tokens.id_token().ok_or_else(|| failed("the provider sent no ID token"))?;
    let verifier = client.id_token_verifier().set_allowed_algs(SIGNING_ALGORITHMS);
    let id_claims = id_token
        .claims(&verifier, &Nonce::new(flow.nonce))
        .map_err(|error| failed(format!("the ID token is not valid: {}", chain(&error))))?;

    let claim = &sign_in.oidc.claim;
    let mut value = present(id_claims.additional_claims().claims.get(claim)).cloned();
    if value.is_none() && client.user_info_url().is_some() {
        let request = client
            .user_info(tokens.access_token().clone(), Some(id_claims.subject().clone()))
            .map_err(|error| failed(format!("the user-info request cannot be made: {error}")))?;
        let user_info: UserInfoClaims<OtherClaims, CoreGenderClaim> =
            request.request_async(&send).await.map_err(|error| failed(format!("the user-info request failed: {}", chain(&error))))?;
        value = present(user_info.additional_claims().claims.get(claim)).cloned();
    }
    let handle = match value {
        None => {
            return Err((
                Refusal::MissingClaim,
                format!("neither the ID token nor the user-info response of {:?} has the claim {claim:?}", id_claims.subject().as_str()),
            ));
        }
        Some(Value::String(handle)) if token::is_handle(&handle) => handle,
        Some(other) => {
            return Err((
                Refusal::InvalidHandle,
                format!("the claim {claim:?} of {:?} is {other}, which is not a valid handle", id_claims.subject().as_str()),
            ));
        }
    };
    let set_cookie = service.sessions().start(&handle, service.now()).await.map_err(|error| failed(error.to_string()))?;
    log!("signed in: {handle}");
    Ok(set_cookie)
}

/// A claim's value, unless it is absent or null.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

/// `POST /auth/logout`: ends the session, if there is one. Like every changing request, it is accepted only from the service's own origin with a JSON content type.
pub async fn logout(State(service): State<Arc<Service>>, request: Request) -> Response {
    if let Err(error) = super::check_change(request.method(), request.headers(), service.sessions().origin()) {
        return error.into_response();
    }
    if let Err(error) = NoInput::from_request(request, &()).await {
        return error.into_response();
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(header::SET_COOKIE, service.sessions().end());
    response
}
