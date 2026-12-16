//! Signing in through the whole OpenID Connect flow against the stand-in provider in `support/oidc.rs`: the service's router on one side, the provider on a loopback port on the other, and the test as the browser between them. Every exchange with the service is checked against `docs/specifications/http-api.openapi.yml`.

#[path = "support/oidc.rs"]
mod oidc;
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use kynes::config::OidcConfig;
use kynes::config::secret::{Secret, SecretSource, SecretString};
use kynes::server::auth::Sessions;
use kynes::server::auth::sign_in::SignIn;
use kynes::server::custody::Memory;
use kynes::server::store::Store;
use kynes::server::{Service, router};
use oidc::{Forgery, Options, Placement, StandIn, User};
use reqwest::Url;
use serde_json::{Value, json};
use support::OpenApi;
use tempfile::TempDir;
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

const PUBLIC_URL: &str = "https://kynes.example.com";
const COOKIE_KEY: &str = "a cookie key for the tests, at least 32 bytes";
const CLIENT_SECRET: &str = "the stand-in client secret";

fn secret(text: &str) -> Secret {
    Secret { source: SecretSource::Value(SecretString::new(text.to_owned())), dir: Default::default() }
}

/// A response from the service, already checked against the OpenAPI document.
#[derive(Debug)]
struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

impl Answer {
    fn location(&self) -> &str {
        self.headers.get(header::LOCATION).and_then(|value| value.to_str().ok()).unwrap_or_default()
    }

    fn set_cookies(&self) -> Vec<String> {
        self.headers.get_all(header::SET_COOKIE).iter().map(|value| value.to_str().unwrap().to_owned()).collect()
    }

    /// The `name=value` pair of the cookie `name` set by this response with a value, if any.
    fn cookie(&self, name: &str) -> Option<String> {
        self.set_cookies()
            .into_iter()
            .map(|set| set.split(';').next().unwrap().to_owned())
            .find(|pair| pair.strip_prefix(name).and_then(|rest| rest.strip_prefix('=')).is_some_and(|value| !value.is_empty()))
    }

    /// The query of the `Location` the browser is sent to.
    fn location_query(&self) -> Vec<(String, String)> {
        Url::parse("https://kynes.example.com").unwrap().join(self.location()).unwrap().query_pairs().into_owned().collect()
    }
}

/// The service, its clock, and the stand-in provider it signs in through.
struct Harness {
    router: Router,
    provider: StandIn,
    offset: Arc<Mutex<Duration>>,
    openapi: OpenApi,
    browser: reqwest::Client,
    _state_dir: TempDir,
}

struct Setup {
    claim: &'static str,
    client_secret: &'static str,
    /// The issuer the provider publishes, by its port: `None` for `http://127.0.0.1:<port>`.
    issuer: Option<fn(u16) -> String>,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup { claim: "operator", client_secret: CLIENT_SECRET, issuer: None }
    }
}

impl Harness {
    async fn new() -> Harness {
        Harness::with(Setup::default()).await
    }

    async fn with(setup: Setup) -> Harness {
        kynes::config::vault::ensure_tls_provider();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let options = Options {
            issuer: setup.issuer.map(|issuer| issuer(port)),
            client_secret: CLIENT_SECRET.to_owned(),
            redirect_uri: Some(format!("{PUBLIC_URL}/auth/callback")),
            claim: setup.claim.to_owned(),
            ..Options::default()
        };
        let provider = StandIn::start(SocketAddr::from(([127, 0, 0, 1], port)), options).await.unwrap();
        let oidc = OidcConfig {
            issuer_url: Url::parse(provider.issuer()).unwrap(),
            client_id: "kynes".to_owned(),
            client_secret: secret(setup.client_secret),
            claim: setup.claim.to_owned(),
            scopes: vec!["openid".to_owned(), "profile".to_owned()],
        };
        Harness::serving(provider, Some(oidc))
    }

    fn serving(provider: StandIn, oidc: Option<OidcConfig>) -> Harness {
        let state_dir = tempfile::tempdir().unwrap();
        let store = Store::open(state_dir.path()).unwrap();
        let public_url = Url::parse(PUBLIC_URL).unwrap();
        let sessions = Sessions::new(secret(COOKIE_KEY), &public_url);
        let offset = Arc::new(Mutex::new(Duration::ZERO));
        let read = offset.clone();
        let mut service = Service::new(store, Arc::new(Memory::new()), sessions)
            .with_clock(Arc::new(move || OffsetDateTime::now_utc() + *read.lock().unwrap()));
        if let Some(oidc) = oidc {
            service = service.with_sign_in(SignIn::new(oidc, &public_url));
        }
        let browser = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().build().unwrap();
        Harness { router: router(Arc::new(service)), provider, offset, openapi: OpenApi::load(), browser, _state_dir: state_dir }
    }

    /// Sends a request to the service and checks the exchange against the OpenAPI document.
    async fn send(&self, method: Method, uri: &str, headers: &[(header::HeaderName, &str)]) -> Answer {
        let mut request = Request::builder().method(method.clone()).uri(uri);
        for (name, value) in headers {
            request = request.header(name, *value);
        }
        let response = self.router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok());
        if let Err(error) = self.openapi.check(method.as_str(), uri, None, parts.status.as_u16(), content_type, &bytes) {
            panic!("the exchange differs from the OpenAPI document: {error}");
        }
        Answer { status: parts.status, headers: parts.headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null) }
    }

    /// Starts a sign-in: `GET /auth/login`, which must send the browser to the provider with the sign-in cookie.
    async fn login(&self) -> (Answer, String) {
        let login = self.send(Method::GET, "/auth/login", &[]).await;
        assert_eq!(login.status, StatusCode::SEE_OTHER);
        assert!(login.location().starts_with(&format!("{}/authorize?", self.provider.issuer().trim_end_matches('/'))), "{login:?}");
        let flow = login.cookie("kynes_sign_in").expect("the sign-in cookie is set");
        (login, flow)
    }

    /// The provider's answer to the browser that follows `location`: where it sends the browser back, as a path on the service.
    async fn authorize(&self, location: &str) -> String {
        let response = self.browser.get(location).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "{:?}", response.text().await);
        let back = response.headers()[header::LOCATION].to_str().unwrap().to_owned();
        let path = back.strip_prefix(PUBLIC_URL).unwrap_or_else(|| panic!("the provider sent the browser to {back}"));
        assert!(path.starts_with("/auth/callback?"), "{path}");
        path.to_owned()
    }

    async fn callback(&self, path: &str, flow: Option<&str>) -> Answer {
        match flow {
            Some(flow) => self.send(Method::GET, path, &[(header::COOKIE, flow)]).await,
            None => self.send(Method::GET, path, &[]).await,
        }
    }

    /// The whole flow as a browser goes through it, ending with the service's answer to the callback.
    async fn sign_in(&self) -> Answer {
        let (login, flow) = self.login().await;
        let back = self.authorize(login.location()).await;
        self.callback(&back, Some(&flow)).await
    }

    async fn me(&self, session: Option<&str>) -> Answer {
        match session {
            Some(session) => self.send(Method::GET, "/api/me", &[(header::COOKIE, session)]).await,
            None => self.send(Method::GET, "/api/me", &[]).await,
        }
    }

    fn advance(&self, by: Duration) {
        *self.offset.lock().unwrap() += by;
    }
}

/// Asserts the callback started no session, cleared the sign-in cookie, and sent the browser to the refusal page with `query`.
fn assert_refused(answer: &Answer, query: &[(&str, &str)]) {
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    let expected: Vec<(String, String)> = query.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
    assert!(answer.location().starts_with("/sign-in?"), "{}", answer.location());
    assert_eq!(answer.location_query(), expected);
    assert_eq!(answer.cookie("kynes_session"), None, "{:?}", answer.set_cookies());
    assert_clears_the_sign_in_cookie(answer);
}

fn assert_clears_the_sign_in_cookie(answer: &Answer) {
    assert!(
        answer.set_cookies().iter().any(|set| set.starts_with("kynes_sign_in=;") && set.contains("Max-Age=0")),
        "{:?}",
        answer.set_cookies()
    );
}

// The Definition of Done's cases.

#[tokio::test]
async fn a_user_with_the_claim_in_the_id_token_reaches_api_me_as_that_operator() {
    let harness = Harness::new().await;
    harness.provider.set_user(User::operator("alice"));
    let signed_in = harness.sign_in().await;
    assert_eq!((signed_in.status, signed_in.location()), (StatusCode::SEE_OTHER, "/"));
    assert_clears_the_sign_in_cookie(&signed_in);
    let session = signed_in.cookie("kynes_session").expect("a session cookie");
    let set = signed_in.set_cookies().into_iter().find(|set| set.starts_with("kynes_session=")).unwrap();
    for attribute in ["HttpOnly", "SameSite=Lax", "Secure", "Path=/;", "Max-Age=43200"] {
        assert!(set.contains(attribute), "{set}");
    }

    let me = harness.me(Some(&session)).await;
    assert_eq!((me.status, me.body["operator"].clone()), (StatusCode::OK, json!("alice")), "{me:?}");
    assert_eq!(harness.provider.user_info_requests(), 0, "the ID token had the claim");
}

#[tokio::test]
async fn the_claim_is_read_from_the_user_info_response_when_the_id_token_lacks_it() {
    let harness = Harness::new().await;
    harness.provider.set_user(User { placement: Placement::UserInfo, ..User::operator("bob") });
    let signed_in = harness.sign_in().await;
    assert_eq!((signed_in.status, signed_in.location()), (StatusCode::SEE_OTHER, "/"));
    let me = harness.me(signed_in.cookie("kynes_session").as_deref()).await;
    assert_eq!((me.status, me.body["operator"].clone()), (StatusCode::OK, json!("bob")), "{me:?}");
    assert_eq!(harness.provider.user_info_requests(), 1);
}

#[tokio::test]
async fn a_user_without_the_claim_is_refused_with_the_reason() {
    let harness = Harness::new().await;
    harness.provider.set_user(User::without_claim());
    let refused = harness.sign_in().await;
    assert_refused(&refused, &[("refused", "missing-claim"), ("claim", "operator")]);
    assert_eq!(harness.provider.user_info_requests(), 1, "the user-info response was asked too");
    assert_eq!(harness.me(None).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_claim_that_is_not_a_valid_handle_is_refused_with_the_reason() {
    let harness = Harness::new().await;
    for value in [json!("Alice Smith"), json!("<script>alert(1)</script>"), json!(""), json!(42), json!(["alice"])] {
        harness.provider.set_user(User { subject: "someone".to_owned(), claim: Some(value.clone()), placement: Placement::IdToken });
        let refused = harness.sign_in().await;
        assert_refused(&refused, &[("refused", "invalid-handle"), ("claim", "operator")]);
        assert!(!refused.location().contains("script"), "no value from the provider reaches the page: {}", refused.location());
    }
    harness.provider.set_user(User { subject: "someone".to_owned(), claim: Some(json!("Bob")), placement: Placement::UserInfo });
    assert_refused(&harness.sign_in().await, &[("refused", "invalid-handle"), ("claim", "operator")]);
}

#[tokio::test]
async fn the_refusal_names_the_configured_claim() {
    let harness = Harness::with(Setup { claim: "kynes-handle", ..Setup::default() }).await;
    harness.provider.set_user(User::without_claim());
    assert_refused(&harness.sign_in().await, &[("refused", "missing-claim"), ("claim", "kynes-handle")]);
    harness.provider.set_user(User::operator("carol"));
    let signed_in = harness.sign_in().await;
    let me = harness.me(signed_in.cookie("kynes_session").as_deref()).await;
    assert_eq!(me.body["operator"], json!("carol"));
}

/// The provider's page that asks which user signs in, for the authorization request at `location`, and the link it offers for `subject`.
async fn choose(harness: &Harness, location: &str, subject: &str) -> String {
    let page = harness.browser.get(location).send().await.unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    let page = page.text().await.unwrap();
    let links: Vec<String> = page.split("href=\"?").skip(1).map(|rest| rest.split('"').next().unwrap().replace("&amp;", "&")).collect();
    assert_eq!(links.len(), 2, "a link for each user: {page}");
    let link = links.iter().find(|link| link.contains(&format!("login_hint={subject}"))).unwrap_or_else(|| panic!("{page}"));
    format!("{}/authorize?{link}", harness.provider.issuer().trim_end_matches('/'))
}

#[tokio::test]
async fn a_provider_with_a_choice_of_users_signs_in_the_one_chosen() {
    let harness = Harness::new().await;
    harness.provider.set_user(User::operator("alice"));
    harness.provider.set_others(vec![User::without_claim()]);

    let (login, flow) = harness.login().await;
    let back = harness.authorize(&choose(&harness, login.location(), "stand-in-alice").await).await;
    let signed_in = harness.callback(&back, Some(&flow)).await;
    assert_eq!(harness.me(signed_in.cookie("kynes_session").as_deref()).await.body["operator"], json!("alice"));

    let (login, flow) = harness.login().await;
    let back = harness.authorize(&choose(&harness, login.location(), "stand-in-user").await).await;
    assert_refused(&harness.callback(&back, Some(&flow)).await, &[("refused", "missing-claim"), ("claim", "operator")]);
}

// The flow's own checks.

#[tokio::test]
async fn the_login_redirect_asks_for_a_code_with_pkce_state_nonce_and_the_configured_scopes() {
    let harness = Harness::new().await;
    let (login, flow) = harness.login().await;
    let query: std::collections::HashMap<String, String> = Url::parse(login.location()).unwrap().query_pairs().into_owned().collect();
    assert_eq!(query["response_type"], "code");
    assert_eq!(query["client_id"], "kynes");
    assert_eq!(query["redirect_uri"], "https://kynes.example.com/auth/callback");
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["scope"], "openid profile");
    for name in ["state", "nonce", "code_challenge"] {
        assert!(query[name].len() >= 22, "{name} is random: {query:?}");
    }
    let set = login.set_cookies().into_iter().find(|set| set.starts_with("kynes_sign_in=")).unwrap();
    for attribute in ["Path=/auth/callback", "HttpOnly", "SameSite=Lax", "Max-Age=600", "Secure"] {
        assert!(set.contains(attribute), "{set}");
    }
    for name in ["state", "nonce", "code_challenge"] {
        assert!(!flow.contains(&query[name]), "the sign-in cookie is sealed: {flow}");
    }
}

#[tokio::test]
async fn a_callback_this_browser_did_not_start_fails() {
    let harness = Harness::new().await;
    harness.provider.set_user(User::operator("alice"));
    let failed = [("refused", "failed")];

    // No sign-in cookie.
    let (login, _) = harness.login().await;
    let back = harness.authorize(login.location()).await;
    assert_refused(&harness.callback(&back, None).await, &failed);

    // Another sign-in's cookie, whose state differs.
    let (_, first_flow) = harness.login().await;
    let (second, _) = harness.login().await;
    let back = harness.authorize(second.location()).await;
    assert_refused(&harness.callback(&back, Some(&first_flow)).await, &failed);

    // This browser's own code and cookie, with the state changed: only the state check refuses it.
    let (login, flow) = harness.login().await;
    let back = harness.authorize(login.location()).await;
    let mut url = Url::parse(PUBLIC_URL).unwrap().join(&back).unwrap();
    let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(pairs.iter().map(|(name, value)| (name.as_str(), if name == "state" { "forged" } else { value.as_str() })));
    let forged = format!("{}?{}", url.path(), url.query().unwrap());
    assert_refused(&harness.callback(&forged, Some(&flow)).await, &failed);
    assert_eq!(harness.provider.exchanges(), 0, "the code was not exchanged");

    // An altered cookie.
    let (login, flow) = harness.login().await;
    let back = harness.authorize(login.location()).await;
    let altered = format!("{}A", flow.trim_end_matches('A'));
    let altered = if altered == flow { format!("{}B", flow.trim_end_matches('B')) } else { altered };
    assert_refused(&harness.callback(&back, Some(&altered)).await, &failed);

    // A session cookie presented as the sign-in cookie does not open: each cookie is sealed for its own name.
    let session = harness.sign_in().await.cookie("kynes_session").unwrap();
    let (login, _) = harness.login().await;
    let back = harness.authorize(login.location()).await;
    let posing = session.replacen("kynes_session=", "kynes_sign_in=", 1);
    assert_refused(&harness.callback(&back, Some(&posing)).await, &failed);
}

#[tokio::test]
async fn a_code_is_used_once() {
    let harness = Harness::new().await;
    harness.provider.set_user(User::operator("alice"));
    let (login, flow) = harness.login().await;
    let back = harness.authorize(login.location()).await;
    assert_eq!(harness.callback(&back, Some(&flow)).await.location(), "/");
    assert_refused(&harness.callback(&back, Some(&flow)).await, &[("refused", "failed")]);
    assert_eq!(harness.provider.exchanges(), 1);
}

#[tokio::test]
async fn a_sign_in_expires_after_ten_minutes() {
    let harness = Harness::new().await;
    harness.provider.set_user(User::operator("alice"));
    let (login, flow) = harness.login().await;
    let back = harness.authorize(login.location()).await;
    harness.advance(Duration::minutes(10));
    assert_refused(&harness.callback(&back, Some(&flow)).await, &[("refused", "failed")]);
    assert_eq!(harness.provider.exchanges(), 0, "the code was not exchanged");
}

#[tokio::test]
async fn a_provider_that_does_not_authorize_fails_the_sign_in() {
    let harness = Harness::new().await;
    harness.provider.set_user(User::operator("alice"));
    harness.provider.set_deny(true);
    assert_refused(&harness.sign_in().await, &[("refused", "failed")]);
    assert_eq!(harness.provider.exchanges(), 0);
}

#[tokio::test]
async fn an_answer_the_provider_did_not_sign_for_this_sign_in_fails_it() {
    let harness = Harness::new().await;
    let cases = [
        (Forgery::Issuer, Placement::IdToken),
        (Forgery::Audience, Placement::IdToken),
        (Forgery::Nonce, Placement::IdToken),
        (Forgery::Expired, Placement::IdToken),
        (Forgery::Key, Placement::IdToken),
        (Forgery::Hmac, Placement::IdToken),
        (Forgery::Unsigned, Placement::IdToken),
        (Forgery::UserInfoSubject, Placement::UserInfo),
    ];
    for (forgery, placement) in cases {
        harness.provider.set_user(User { placement, ..User::operator("alice") });
        harness.provider.set_forgery(forgery);
        let refused = harness.sign_in().await;
        assert_eq!(refused.location(), "/sign-in?refused=failed", "{forgery:?}");
        assert_refused(&refused, &[("refused", "failed")]);
    }
    harness.provider.set_forgery(Forgery::None);
    assert_eq!(harness.sign_in().await.location(), "/", "the same provider answering correctly signs in");
}

#[tokio::test]
async fn a_wrong_client_secret_fails_the_sign_in() {
    let harness = Harness::with(Setup { client_secret: "not the secret", ..Setup::default() }).await;
    harness.provider.set_user(User::operator("alice"));
    assert_refused(&harness.sign_in().await, &[("refused", "failed")]);
}

#[tokio::test]
async fn an_unreachable_provider_or_no_provider_fails_the_sign_in_at_login() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let unreachable = OidcConfig {
        issuer_url: Url::parse(&format!("http://{closed}")).unwrap(),
        client_id: "kynes".to_owned(),
        client_secret: secret(CLIENT_SECRET),
        claim: "operator".to_owned(),
        scopes: vec!["openid".to_owned()],
    };
    for oidc in [Some(unreachable), None] {
        let unused = StandIn::start(SocketAddr::from(([127, 0, 0, 1], 0)), Options::default()).await.unwrap();
        let harness = Harness::serving(unused, oidc);
        let login = harness.send(Method::GET, "/auth/login", &[]).await;
        assert_eq!((login.status, login.location()), (StatusCode::SEE_OTHER, "/sign-in?refused=failed"));
        assert!(login.set_cookies().is_empty(), "{:?}", login.set_cookies());
    }
}

#[tokio::test]
async fn an_issuer_written_with_a_trailing_slash_is_discovered() {
    let harness = Harness::with(Setup { issuer: Some(|port| format!("http://127.0.0.1:{port}/")), ..Setup::default() }).await;
    assert!(harness.provider.issuer().ends_with('/'));
    harness.provider.set_user(User::operator("alice"));
    assert_eq!(harness.sign_in().await.location(), "/");
}

// Signing out.

#[tokio::test]
async fn signing_out_clears_the_session_cookie_for_a_request_from_the_service_s_origin() {
    let harness = Harness::new().await;
    let json = (header::CONTENT_TYPE, "application/json");
    let origin = (header::ORIGIN, PUBLIC_URL);

    let out = harness.send(Method::POST, "/auth/logout", &[origin.clone(), json.clone()]).await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    let cleared = out.set_cookies();
    assert!(cleared.len() == 1 && cleared[0].starts_with("kynes_session=;") && cleared[0].contains("Max-Age=0"), "{cleared:?}");

    let elsewhere = harness.send(Method::POST, "/auth/logout", &[(header::ORIGIN, "https://elsewhere.example.com"), json]).await;
    assert_eq!((elsewhere.status, elsewhere.body["code"].clone()), (StatusCode::FORBIDDEN, json!("cross-origin")));
    assert!(elsewhere.set_cookies().is_empty());
    let not_json = harness.send(Method::POST, "/auth/logout", &[origin, (header::CONTENT_TYPE, "text/plain")]).await;
    assert_eq!((not_json.status, not_json.body["code"].clone()), (StatusCode::UNSUPPORTED_MEDIA_TYPE, json!("not-json")));
    let get = harness.send(Method::GET, "/auth/logout", &[]).await;
    assert_eq!((get.status, get.body["code"].clone()), (StatusCode::METHOD_NOT_ALLOWED, json!("method-not-allowed")));
}
