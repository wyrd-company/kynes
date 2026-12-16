//! A stand-in OpenID Connect provider, for tests and for running Kynes by hand.
//!
//! It publishes discovery metadata and a key set, and signs every user in as the one user it is configured with, without asking anything: `/authorize` sends the browser straight back with a code. When it is configured with more than one user, `/authorize` first shows a page that asks which of them signs in, unless the request's `login_hint` names one by its subject. It checks what a strict provider checks (the client id and secret, the registered redirect URI, PKCE with S256, a code used once), signs ID tokens with an ES256 key it generates at start, and serves a user-info endpoint. The user's `operator` claim, or another claim name, can be put in the ID token, in the user-info response only, or left out, and it can hold any JSON value, so a value that is not a valid handle can be tried. A [`Forgery`] makes it answer as a broken or hostile provider would, so tests can show that the client refuses each such answer.
//!
//! The integration tests start it in-process with [`StandIn::start`]. `cargo run --example oidc-stand-in -- --help` runs it as a process.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::Url;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Map, Value, json};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// How long a code and an ID token last, in seconds.
const LIFETIME: u64 = 300;
const KEY_ID: &str = "stand-in";

/// Where the user's claim is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// In the ID token, and not in the user-info response.
    IdToken,
    /// In the user-info response only.
    UserInfo,
}

/// A fault in the provider's answers, for testing that the client refuses them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Forgery {
    /// Answer correctly.
    #[default]
    None,
    /// An ID token whose `iss` is another issuer.
    Issuer,
    /// An ID token whose `aud` is another client.
    Audience,
    /// An ID token with another nonce than the authorization request's.
    Nonce,
    /// An ID token that expired before it was issued.
    Expired,
    /// An ID token signed with a key the key set does not hold.
    Key,
    /// An ID token signed with HMAC under the client secret.
    Hmac,
    /// An ID token with no signature, `alg: none`.
    Unsigned,
    /// A user-info response for another subject than the ID token's.
    UserInfoSubject,
}

/// A user the provider signs in.
#[derive(Clone, Debug)]
pub struct User {
    /// The `sub` claim.
    pub subject: String,
    /// The claim's value, or `None` to leave the claim out.
    pub claim: Option<Value>,
    pub placement: Placement,
}

impl User {
    /// A user whose claim, in the ID token, is `operator`.
    pub fn operator(operator: &str) -> User {
        User { subject: format!("stand-in-{operator}"), claim: Some(Value::String(operator.to_owned())), placement: Placement::IdToken }
    }

    /// A user without the claim.
    pub fn without_claim() -> User {
        User { subject: "stand-in-user".to_owned(), claim: None, placement: Placement::IdToken }
    }
}

/// How the provider is set up.
#[derive(Clone, Debug)]
pub struct Options {
    /// The issuer as published, such as `http://127.0.0.1:9000`. `None` uses `http://` and the address it listens on.
    pub issuer: Option<String>,
    pub client_id: String,
    pub client_secret: String,
    /// The only redirect URI accepted, or `None` to accept any.
    pub redirect_uri: Option<String>,
    /// The name of the claim that carries the user's handle.
    pub claim: String,
    pub user: User,
    /// More users to offer besides `user`. With any, `/authorize` asks which user signs in, unless `login_hint` is one's subject.
    pub others: Vec<User>,
    /// Answer every authorization request with `access_denied`.
    pub deny: bool,
    /// A fault to put in the answers.
    pub forgery: Forgery,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            issuer: None,
            client_id: "kynes".to_owned(),
            client_secret: "stand-in-secret".to_owned(),
            redirect_uri: None,
            claim: "operator".to_owned(),
            user: User::without_claim(),
            others: Vec::new(),
            deny: false,
            forgery: Forgery::None,
        }
    }
}

/// An authorization code waiting to be exchanged.
struct Grant {
    user: User,
    nonce: Option<String>,
    challenge: String,
    redirect_uri: String,
    expires: u64,
}

struct Provider {
    issuer: String,
    options: Mutex<Options>,
    key: EcdsaKeyPair,
    codes: Mutex<HashMap<String, Grant>>,
    access_tokens: Mutex<HashMap<String, User>>,
    exchanges: Mutex<u32>,
    user_info_requests: Mutex<u32>,
}

/// A running stand-in provider. Dropping it stops it.
pub struct StandIn {
    provider: Arc<Provider>,
    address: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
}

impl StandIn {
    /// Starts the provider on `listen`, such as `127.0.0.1:0` for any free port.
    pub async fn start(listen: SocketAddr, options: Options) -> std::io::Result<StandIn> {
        let listener = TcpListener::bind(listen).await?;
        let address = listener.local_addr()?;
        let issuer = options.issuer.clone().unwrap_or_else(|| format!("http://{address}"));
        let random = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
            .map_err(|_| std::io::Error::other("cannot generate a key"))?;
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &random)
            .map_err(|_| std::io::Error::other("cannot read the key"))?;
        let provider = Arc::new(Provider {
            issuer,
            options: Mutex::new(options),
            key,
            codes: Mutex::default(),
            access_tokens: Mutex::default(),
            exchanges: Mutex::default(),
            user_info_requests: Mutex::default(),
        });
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/jwks", get(jwks))
            .route("/authorize", get(authorize))
            .route("/token", post(exchange))
            .route("/userinfo", get(user_info))
            .with_state(provider.clone());
        let (stop, stopped) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await;
        });
        Ok(StandIn { provider, address, stop: Some(stop) })
    }

    /// The issuer URL to configure Kynes with.
    pub fn issuer(&self) -> &str {
        &self.provider.issuer
    }

    /// The address it listens on.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Signs in `user` from the next authorization on.
    pub fn set_user(&self, user: User) {
        self.provider.options.lock().unwrap().user = user;
    }

    /// Offers `others` besides the user from the next authorization on, or no choice when it is empty.
    pub fn set_others(&self, others: Vec<User>) {
        self.provider.options.lock().unwrap().others = others;
    }

    /// Answers authorization requests with `access_denied`, or stops doing so.
    pub fn set_deny(&self, deny: bool) {
        self.provider.options.lock().unwrap().deny = deny;
    }

    /// Puts `forgery` in the answers from now on.
    pub fn set_forgery(&self, forgery: Forgery) {
        self.provider.options.lock().unwrap().forgery = forgery;
    }

    /// How many codes have been exchanged for tokens.
    pub fn exchanges(&self) -> u32 {
        *self.provider.exchanges.lock().unwrap()
    }

    /// How many user-info requests have been answered.
    pub fn user_info_requests(&self) -> u32 {
        *self.provider.user_info_requests.lock().unwrap()
    }

    /// Runs until the process is interrupted.
    pub async fn run_until_interrupted(mut self) {
        let _ = tokio::signal::ctrl_c().await;
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for StandIn {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Provider {
    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.issuer.trim_end_matches('/'))
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("the clock is after 1970").as_secs()
}

fn random_text() -> String {
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).expect("the system has randomness");
    URL_SAFE_NO_PAD.encode(bytes)
}

/// An OAuth 2 error response.
fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    (status, Json(json!({ "error": error, "error_description": description }))).into_response()
}

async fn discovery(State(provider): State<Arc<Provider>>) -> Json<Value> {
    let claim = provider.options.lock().unwrap().claim.clone();
    Json(json!({
        "issuer": provider.issuer,
        "authorization_endpoint": provider.endpoint("/authorize"),
        "token_endpoint": provider.endpoint("/token"),
        "userinfo_endpoint": provider.endpoint("/userinfo"),
        "jwks_uri": provider.endpoint("/jwks"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["ES256"],
        "scopes_supported": ["openid", "profile"],
        "claims_supported": ["sub", "iss", "aud", "exp", "iat", "nonce", claim],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
    }))
}

async fn jwks(State(provider): State<Arc<Provider>>) -> Json<Value> {
    let point = provider.key.public_key().as_ref();
    Json(json!({ "keys": [{
        "kty": "EC",
        "crv": "P-256",
        "x": URL_SAFE_NO_PAD.encode(&point[1..33]),
        "y": URL_SAFE_NO_PAD.encode(&point[33..65]),
        "kid": KEY_ID,
        "use": "sig",
        "alg": "ES256",
    }] }))
}

/// Signs the user in at once and sends the browser back with a code, or with `access_denied`. With more than one user, and no `login_hint` naming one, it answers with a page that asks which user signs in.
async fn authorize(State(provider): State<Arc<Provider>>, Query(query): Query<HashMap<String, String>>) -> Response {
    let options = provider.options.lock().unwrap().clone();
    let field = |name: &str| query.get(name).map(String::as_str).unwrap_or_default();
    if field("client_id") != options.client_id {
        return (StatusCode::BAD_REQUEST, "unknown client_id").into_response();
    }
    let redirect_uri = field("redirect_uri");
    let registered = options.redirect_uri.as_deref().is_none_or(|registered| registered == redirect_uri);
    let Ok(mut back) = Url::parse(redirect_uri) else { return (StatusCode::BAD_REQUEST, "redirect_uri is not a URL").into_response() };
    if !registered {
        return (StatusCode::BAD_REQUEST, "redirect_uri is not registered").into_response();
    }
    let problem = if field("response_type") != "code" {
        Some("response_type must be code")
    } else if !field("scope").split(' ').any(|scope| scope == "openid") {
        Some("scope must include openid")
    } else if field("code_challenge_method") != "S256" || field("code_challenge").is_empty() {
        Some("PKCE with S256 is required")
    } else {
        None
    };
    let chosen = if options.others.is_empty() {
        Some(options.user.clone())
    } else {
        let hint = query.get("login_hint");
        std::iter::once(&options.user).chain(&options.others).find(|user| hint == Some(&user.subject)).cloned()
    };
    let user = match chosen {
        Some(user) => user,
        None if problem.is_none() && !options.deny => return choose_user(&options, &query),
        // The browser goes back with the error, and no code is issued for anyone.
        None => options.user.clone(),
    };
    {
        let mut pairs = back.query_pairs_mut();
        if let Some(problem) = problem {
            pairs.append_pair("error", "invalid_request").append_pair("error_description", problem);
        } else if options.deny {
            pairs.append_pair("error", "access_denied");
        } else {
            let code = random_text();
            let grant = Grant {
                user,
                nonce: query.get("nonce").cloned(),
                challenge: field("code_challenge").to_owned(),
                redirect_uri: redirect_uri.to_owned(),
                expires: now() + LIFETIME,
            };
            provider.codes.lock().unwrap().insert(code.clone(), grant);
            pairs.append_pair("code", &code);
        }
        if let Some(state) = query.get("state") {
            pairs.append_pair("state", state);
        }
    }
    (StatusCode::SEE_OTHER, [(header::LOCATION, back.to_string())]).into_response()
}

/// The page that asks which of the configured users signs in: a link for each, to the same authorization request with the user's subject as `login_hint`.
fn choose_user(options: &Options, query: &HashMap<String, String>) -> Response {
    let mut items = String::new();
    for user in std::iter::once(&options.user).chain(&options.others) {
        let mut url = Url::parse("http://authorize.invalid/authorize").expect("a fixed URL");
        {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query.iter().filter(|(name, _)| name.as_str() != "login_hint") {
                pairs.append_pair(name, value);
            }
            pairs.append_pair("login_hint", &user.subject);
        }
        let claim = match &user.claim {
            Some(value) => format!("{} {value}", options.claim),
            None => format!("no {} claim", options.claim),
        };
        let place = match (&user.claim, user.placement) {
            (Some(_), Placement::UserInfo) => " in the user-info response",
            _ => "",
        };
        items.push_str(&format!(
            "<li><a href=\"?{}\">{}</a>: {}{place}</li>\n",
            html_escaped(url.query().unwrap_or_default()),
            html_escaped(&user.subject),
            html_escaped(&claim),
        ));
    }
    let page = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head><meta charset=\"utf-8\"><title>Stand-in sign-in</title></head>\n<body>\n<h1>Sign in to the stand-in provider</h1>\n<p>Choose the user to sign in as. This provider is for tests and local runs only.</p>\n<ul>\n{items}</ul>\n</body>\n</html>\n"
    );
    (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], page).into_response()
}

fn html_escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// Decodes one form-urlencoded component, as a client writes the id and secret in HTTP Basic authentication.
fn form_decoded(text: &str) -> String {
    let mut url = Url::parse("http://decode.invalid/").expect("a fixed URL");
    url.set_query(Some(&format!("v={text}")));
    url.query_pairs().next().map(|(_, value)| value.into_owned()).unwrap_or_default()
}

/// The client id and secret from HTTP Basic authentication, or from the form.
fn client_credentials(headers: &HeaderMap, form: &HashMap<String, String>) -> Option<(String, String)> {
    if let Some(basic) =
        headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()).and_then(|value| value.strip_prefix("Basic "))
    {
        let decoded = String::from_utf8(STANDARD.decode(basic.trim()).ok()?).ok()?;
        let (id, secret) = decoded.split_once(':')?;
        return Some((form_decoded(id), form_decoded(secret)));
    }
    Some((form.get("client_id")?.clone(), form.get("client_secret")?.clone()))
}

/// Exchanges a code for an access token and an ID token, after checking the client, the redirect URI and the PKCE verifier.
async fn exchange(State(provider): State<Arc<Provider>>, headers: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Response {
    let options = provider.options.lock().unwrap().clone();
    if client_credentials(&headers, &form) != Some((options.client_id.clone(), options.client_secret.clone())) {
        return oauth_error(StatusCode::UNAUTHORIZED, "invalid_client", "the client id or secret is wrong");
    }
    if form.get("grant_type").map(String::as_str) != Some("authorization_code") {
        return oauth_error(StatusCode::BAD_REQUEST, "unsupported_grant_type", "only authorization_code is supported");
    }
    let code = form.get("code").cloned().unwrap_or_default();
    let Some(grant) = provider.codes.lock().unwrap().remove(&code) else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", "the code is unknown or was already used");
    };
    if grant.expires <= now() {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", "the code has expired");
    }
    if form.get("redirect_uri") != Some(&grant.redirect_uri) {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", "the redirect_uri differs from the authorization request's");
    }
    let verifier = form.get("code_verifier").cloned().unwrap_or_default();
    let challenge = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
    if verifier.is_empty() || challenge != grant.challenge {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", "the PKCE code_verifier does not match the code_challenge");
    }

    let forgery = options.forgery;
    let issued = now();
    let mut claims = Map::new();
    let issuer = if forgery == Forgery::Issuer { "https://another-issuer.example.com".to_owned() } else { provider.issuer.clone() };
    claims.insert("iss".to_owned(), json!(issuer));
    claims.insert("sub".to_owned(), json!(grant.user.subject));
    let audience = if forgery == Forgery::Audience { "another-client".to_owned() } else { options.client_id.clone() };
    claims.insert("aud".to_owned(), json!(audience));
    claims.insert("iat".to_owned(), json!(issued));
    let expires = if forgery == Forgery::Expired { issued - 600 } else { issued + LIFETIME };
    claims.insert("exp".to_owned(), json!(expires));
    if let Some(nonce) = &grant.nonce {
        let nonce = if forgery == Forgery::Nonce { random_text() } else { nonce.clone() };
        claims.insert("nonce".to_owned(), json!(nonce));
    }
    if grant.user.placement == Placement::IdToken
        && let Some(value) = &grant.user.claim
    {
        claims.insert(options.claim.clone(), value.clone());
    }
    let alg = match forgery {
        Forgery::Hmac => "HS256",
        Forgery::Unsigned => "none",
        _ => "ES256",
    };
    let header = json!({ "alg": alg, "typ": "JWT", "kid": KEY_ID });
    let signing_input =
        format!("{}.{}", URL_SAFE_NO_PAD.encode(header.to_string()), URL_SAFE_NO_PAD.encode(Value::Object(claims).to_string()));
    let signature = match forgery {
        Forgery::Hmac => {
            let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, options.client_secret.as_bytes());
            ring::hmac::sign(&key, signing_input.as_bytes()).as_ref().to_vec()
        }
        Forgery::Unsigned => Vec::new(),
        Forgery::Key => {
            let random = SystemRandom::new();
            let Ok(other) = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
                .map_err(|_| ())
                .and_then(|pkcs8| EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &random).map_err(|_| ()))
            else {
                return oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "cannot generate a key");
            };
            match other.sign(&random, signing_input.as_bytes()) {
                Ok(signature) => signature.as_ref().to_vec(),
                Err(_) => return oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "signing failed"),
            }
        }
        _ => match provider.key.sign(&SystemRandom::new(), signing_input.as_bytes()) {
            Ok(signature) => signature.as_ref().to_vec(),
            Err(_) => return oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "signing failed"),
        },
    };
    let id_token = format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature));

    let access_token = random_text();
    provider.access_tokens.lock().unwrap().insert(access_token.clone(), grant.user);
    *provider.exchanges.lock().unwrap() += 1;
    let body = json!({ "access_token": access_token, "token_type": "Bearer", "expires_in": LIFETIME, "id_token": id_token });
    (StatusCode::OK, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

/// The user's claims for a bearer access token.
async fn user_info(State(provider): State<Arc<Provider>>, headers: HeaderMap) -> Response {
    let token = headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()).and_then(|value| value.strip_prefix("Bearer "));
    let Some(user) = token.and_then(|token| provider.access_tokens.lock().unwrap().get(token).cloned()) else {
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer error=\"invalid_token\"")]).into_response();
    };
    *provider.user_info_requests.lock().unwrap() += 1;
    let (claim, forgery) = {
        let options = provider.options.lock().unwrap();
        (options.claim.clone(), options.forgery)
    };
    let mut body = Map::new();
    let subject = if forgery == Forgery::UserInfoSubject { format!("{}-other", user.subject) } else { user.subject };
    body.insert("sub".to_owned(), json!(subject));
    if user.placement == Placement::UserInfo
        && let Some(value) = &user.claim
    {
        body.insert(claim, value.clone());
    }
    Json(Value::Object(body)).into_response()
}
