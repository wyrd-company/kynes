//! The HTTP interface: one function for each endpoint of the HTTP specification.
//!
//! A handler reads its input into the `token` module's types and maps that module's errors to responses, so no token rule is repeated here. `docs/specifications/http-api.openapi.yml` defines every route and body, and the test suite holds the service to it.

use std::collections::HashSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Path, RawQuery, Request, State};
use axum::handler::Handler;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, any};
use axum::{Extension, Json, Router, middleware};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

use super::Service;
use super::auth::clients::{self, Client};
use super::auth::{Changing, Operator, sign_in};
use super::custody::SignError;
use super::store::{ClaimOutcome, DenyOutcome, OperatorRecord, RequestKind, RequestRecord, StoreError, TokenRecord};
use crate::identity::{Identity, IdentityError, Kind};
use crate::token::{self, Grant, GrantEntry, OPERATOR_GRANT, RequestError, TokenRequest};

/// Maximum JSON body size of a submitted request.
const MAX_SUBMISSION_BYTES: usize = 64 * 1024;

/// Maximum number of grants or directives accepted in a submitted request.
const MAX_REQUEST_ROWS: usize = 100;

/// An error response: a status and an `Error` body with a `code` and a `message`, and for `invalid-request` the `field`.
/// Server-error responses keep internal diagnostics in `detail` for stderr logs only and send a generic message to callers.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    field: Option<String>,
    detail: Option<String>,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> ApiError {
        ApiError { status, code, message: message.into(), field: None, detail: None }
    }

    fn server_error(status: StatusCode, code: &'static str, message: &'static str, detail: impl Into<String>) -> ApiError {
        ApiError { status, code, message: message.to_owned(), field: None, detail: Some(detail.into()) }
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn signed_out() -> ApiError {
        ApiError::new(StatusCode::UNAUTHORIZED, "signed-out", "Sign in to Kynes first.")
    }

    pub fn client_unauthorized() -> ApiError {
        ApiError::new(
            StatusCode::UNAUTHORIZED,
            "client-unauthorized",
            "Send the name and secret of a client that this service is configured with, as HTTP Basic credentials.",
        )
    }

    pub fn client_secret_unavailable(detail: impl Into<String>) -> ApiError {
        ApiError::server_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "client-secret-unavailable",
            "The client's secret could not be read. Try again, or check the service logs.",
            detail,
        )
    }

    pub fn cross_origin(origin: &str) -> ApiError {
        ApiError::new(StatusCode::FORBIDDEN, "cross-origin", format!("A request that changes something is accepted only from {origin}."))
    }

    pub fn not_json() -> ApiError {
        ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "not-json", "Send the request with the header Content-Type: application/json.")
    }

    pub fn not_found(message: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::NOT_FOUND, "not-found", message)
    }

    pub fn bad_request(message: impl Into<String>) -> ApiError {
        ApiError::new(StatusCode::BAD_REQUEST, "bad-request", message)
    }

    /// The request does not conform: `field` names the field, and `message` says why.
    pub fn invalid(field: impl Into<String>, message: impl Into<String>) -> ApiError {
        let field = field.into();
        let mut error = ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid-request", message);
        error.field = (!field.is_empty()).then_some(field);
        error
    }

    pub fn internal(detail: impl Into<String>) -> ApiError {
        ApiError::server_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Kynes could not complete the request. Try again, or check the service logs.",
            detail,
        )
    }

    fn custody(detail: impl Into<String>) -> ApiError {
        ApiError::server_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "custody-unavailable",
            "The key store could not be reached. Try again, or check the service logs.",
            detail,
        )
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> ApiError {
        ApiError::server_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage-unavailable",
            "The Kynes database could not be reached. Try again, or check the service logs.",
            error.0,
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.status.is_server_error() {
            eprintln!("error: {} {}: {}", self.status.as_u16(), self.code, self.detail.as_deref().unwrap_or(&self.message));
        }
        let mut body = json!({ "code": self.code, "message": self.message });
        if let Some(field) = self.field {
            body["field"] = Value::String(field);
        }
        (self.status, Json(body)).into_response()
    }
}

/// The response for a token request the `token` module refused. A handle that is not valid, or a failure to sign, is not the request's fault.
fn refused(error: RequestError) -> ApiError {
    match error {
        RequestError::Operator | RequestError::Signing(_) => ApiError::internal(error.to_string()),
        _ => ApiError::invalid(error.field(), error.to_string()),
    }
}

/// A JSON body. One that is not JSON is answered 400 `bad-request`, and one that does not have the request's shape 422 `invalid-request` with the field it fails at.
pub struct JsonBody<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        let bytes = Bytes::from_request(request, state)
            .await
            .map_err(|rejection| ApiError::bad_request(format!("The body could not be read: {}", rejection.body_text())))?;
        parse_json(&bytes).map(JsonBody)
    }
}

/// Reads a JSON body as [`JsonBody`] says.
fn parse_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ApiError> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let value = serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
        let path = error.path().to_string();
        let inner = error.into_inner();
        let message = without_position(&inner);
        if !inner.is_data() {
            return ApiError::bad_request(format!("The body is not JSON: {message}."));
        }
        // The path ends at an unknown field, but at the object that lacks a missing one.
        let mut field = if path == "." { String::new() } else { path };
        if let Some(name) = message.strip_prefix("missing field `") {
            let name = name.split('`').next().unwrap_or_default();
            field = if field.is_empty() { name.to_owned() } else { format!("{field}.{name}") };
        }
        ApiError::invalid(field, message)
    })?;
    deserializer.end().map_err(|error| ApiError::bad_request(format!("The body is not JSON: {}.", without_position(&error))))?;
    Ok(value)
}

/// A serde_json error's message without the line and column, which say nothing to a person filling in a form.
fn without_position(error: &serde_json::Error) -> String {
    let text = error.to_string();
    match text.rfind(" at line ") {
        Some(at) => text[..at].to_owned(),
        None => text,
    }
}

/// The one parameter in a route's path. One that cannot be decoded is answered 400 `bad-request`.
pub struct Segment(pub String);

impl<S: Send + Sync> FromRequestParts<S> for Segment {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let Path(segment) = Path::<String>::from_request_parts(parts, state)
            .await
            .map_err(|rejection| ApiError::bad_request(format!("The path could not be read: {}", rejection.body_text())))?;
        Ok(Segment(segment))
    }
}

/// A token's subject in a request or a response.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubjectBody {
    pub kind: String,
    pub id: String,
}

/// The operator choice in a request or a response.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperatorChoiceBody {
    pub delegable: bool,
}

/// A grant row in a request or a response.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantRow {
    pub name: String,
    pub value: String,
    pub delegable: bool,
}

/// A token request as the HTTP interface takes it, and as it is stored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct TokenRequestBody {
    pub label: String,
    pub subject: SubjectBody,
    #[serde(default)]
    pub operator_choice: Option<OperatorChoiceBody>,
    #[serde(default)]
    pub grants: Vec<GrantRow>,
    #[serde(default)]
    pub directives: Vec<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
}

impl TokenRequestBody {
    /// The `token` module's request. Only the subject is checked here, because the module takes it already parsed; the module checks the rest.
    fn to_request(&self) -> Result<TokenRequest, ApiError> {
        let kind: Kind = self.subject.kind.parse().map_err(|error: IdentityError| ApiError::invalid("subject.kind", error.to_string()))?;
        let subject = Identity::new(kind, self.subject.id.clone()).map_err(|error| ApiError::invalid("subject.id", error.to_string()))?;
        Ok(TokenRequest {
            label: self.label.clone(),
            subject,
            operator_choice: self.operator_choice.map(|choice| choice.delegable),
            grants: self
                .grants
                .iter()
                .map(|row| GrantEntry { grant: Grant::new(&row.name, &row.value), delegable: row.delegable })
                .collect(),
            directives: self.directives.clone(),
            expires: self.expires_at,
        })
    }
}

/// A stored token as the HTTP interface returns it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
struct TokenEntry {
    id: String,
    label: String,
    subject: SubjectBody,
    operator_choice: Option<OperatorChoiceBody>,
    grants: Vec<GrantRow>,
    directives: Vec<String>,
    issued_at: String,
    expires_at: Option<String>,
    revoked_at: Option<String>,
    state: &'static str,
    token: String,
}

fn rfc3339(seconds: i64) -> String {
    OffsetDateTime::from_unix_timestamp(seconds).ok().and_then(|at| at.format(&Rfc3339).ok()).unwrap_or_else(|| seconds.to_string())
}

fn entry(record: TokenRecord, now: OffsetDateTime) -> Result<TokenEntry, ApiError> {
    let request: TokenRequestBody = serde_json::from_str(&record.request)
        .map_err(|error| ApiError::internal(format!("The stored request of token {} could not be read: {error}.", record.id)))?;
    let state = if record.revoked.is_some() {
        "revoked"
    } else if record.expires.is_some_and(|at| at < now.unix_timestamp()) {
        "expired"
    } else {
        "live"
    };
    Ok(TokenEntry {
        id: record.id,
        label: record.label,
        subject: request.subject,
        operator_choice: request.operator_choice,
        grants: request.grants,
        directives: request.directives,
        issued_at: rfc3339(record.issued),
        expires_at: record.expires.map(rfc3339),
        revoked_at: record.revoked.map(rfc3339),
        state,
        token: record.token,
    })
}

/// A stored request as the HTTP interface returns it to a signed-in operator.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
struct RequestEntry {
    id: String,
    kind: RequestKind,
    status: String,
    client: Option<String>,
    created_at: String,
    decided_by: Option<String>,
    decided_at: Option<String>,
    token_id: Option<String>,
    requested: TokenRequestBody,
    approved: Option<TokenRequestBody>,
}

fn request_entry(record: RequestRecord) -> Result<RequestEntry, ApiError> {
    let requested: TokenRequestBody = serde_json::from_str(&record.request)
        .map_err(|error| ApiError::internal(format!("The stored request {} could not be read: {error}.", record.id)))?;
    let approved = match record.final_request {
        Some(text) => Some(
            serde_json::from_str(&text)
                .map_err(|error| ApiError::internal(format!("The approved request {} could not be read: {error}.", record.id)))?,
        ),
        None => None,
    };
    Ok(RequestEntry {
        id: record.id,
        kind: record.kind,
        status: record.status,
        client: record.client,
        created_at: rfc3339(record.created),
        decided_by: record.decided_by,
        decided_at: record.decided_at.map(rfc3339),
        token_id: record.token_id,
        requested,
        approved,
    })
}

/// An operator and their public key: the public data about them.
fn operator_body(record: &OperatorRecord) -> Value {
    json!({ "operator": record.handle, "public-key": record.public_key })
}

/// The path that every agent endpoint is under.
const AGENT_PATH: &str = "/api/agent/";

/// The routes, and every method and path they serve as the OpenAPI document writes them.
struct Routes {
    router: Router<Arc<Service>>,
    /// The routes under [`AGENT_PATH`], which [`router`] puts behind the check of the client's credentials.
    agent: Router<Arc<Service>>,
    endpoints: Vec<(Method, &'static str)>,
}

impl Routes {
    fn add(mut self, method: Method, path: &'static str, route: MethodRouter<Arc<Service>>) -> Routes {
        self.endpoints.push((method, path));
        let router = if path.starts_with(AGENT_PATH) { &mut self.agent } else { &mut self.router };
        *router = std::mem::take(router).route(path, route);
        self
    }

    fn get<H: Handler<T, Arc<Service>>, T: 'static>(self, path: &'static str, handler: H) -> Routes {
        self.add(Method::GET, path, axum::routing::get(handler))
    }

    fn post<H: Handler<T, Arc<Service>>, T: 'static>(self, path: &'static str, handler: H) -> Routes {
        self.add(Method::POST, path, axum::routing::post(handler))
    }

    fn put<H: Handler<T, Arc<Service>>, T: 'static>(self, path: &'static str, handler: H) -> Routes {
        self.add(Method::PUT, path, axum::routing::put(handler))
    }
}

fn routes() -> Routes {
    Routes { router: Router::new(), agent: Router::new(), endpoints: Vec::new() }
        .get("/healthz", health)
        .get("/api/public/operators", list_operators)
        .get("/api/public/operators/{operator}", get_operator)
        .get("/api/public/revocations", list_revocations)
        .post("/api/agent/requests", submit_request)
        .get("/auth/login", sign_in::login)
        .get("/auth/callback", sign_in::callback)
        .post("/auth/logout", sign_in::logout)
        .get("/api/me", me)
        .post("/api/key", create_keypair)
        .get("/api/tokens", list_tokens)
        .post("/api/tokens", create_token)
        .post("/api/tokens/preview", preview_token)
        .get("/api/tokens/{id}", get_token)
        .post("/api/tokens/{id}/revoke", revoke_token)
        .get("/api/requests", list_requests)
        .get("/api/requests/{id}", get_request)
        .post("/api/requests/{id}/approve", approve_request)
        .post("/api/requests/{id}/deny", deny_request)
        .get("/api/grant-names", get_grant_names)
        .put("/api/grant-names", set_grant_names)
}

/// Every method and path the HTTP interface serves, as the OpenAPI document writes them.
pub fn endpoints() -> Vec<(Method, &'static str)> {
    routes().endpoints
}

/// The HTTP interface's routes. Any other path under `/api/` answers 404, and a route called with a method it does not serve answers 405, both with an `Error` body. Under `/api/agent/` even those need a client's credentials.
pub fn router(service: Arc<Service>) -> Router {
    let Routes { router, agent, .. } = routes();
    let agent = agent
        .route("/api/agent/{*rest}", any(unknown_path))
        .method_not_allowed_fallback(method_not_allowed)
        .route_layer(middleware::from_fn_with_state(service.clone(), clients::require));
    router.route("/api/{*rest}", any(unknown_path)).method_not_allowed_fallback(method_not_allowed).merge(agent).with_state(service)
}

async fn unknown_path() -> ApiError {
    ApiError::not_found("There is no such endpoint in the Kynes HTTP interface.")
}

async fn method_not_allowed(method: Method) -> ApiError {
    ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "method-not-allowed", format!("This endpoint does not take {method} requests."))
}

async fn health(State(service): State<Arc<Service>>) -> Result<Json<Value>, ApiError> {
    service.store().check().await?;
    service.custody().check().await.map_err(|error| ApiError::custody(error.0))?;
    Ok(Json(json!({ "status": "ok" })))
}

async fn list_operators(State(service): State<Arc<Service>>) -> Result<Json<Value>, ApiError> {
    let operators = service.store().operators().await?;
    Ok(Json(json!({ "operators": operators.iter().map(operator_body).collect::<Vec<_>>() })))
}

async fn get_operator(State(service): State<Arc<Service>>, Segment(handle): Segment) -> Result<Json<Value>, ApiError> {
    match service.store().operator(&handle).await? {
        Some(record) => Ok(Json(operator_body(&record))),
        None => Err(ApiError::not_found(format!("No operator named {handle:?} has a keypair."))),
    }
}

async fn list_revocations(State(service): State<Arc<Service>>) -> Result<Json<Value>, ApiError> {
    let revoked = service.store().revoked(service.now().unix_timestamp()).await?;
    Ok(Json(json!({ "revoked": revoked })))
}

fn check_json_header(headers: &HeaderMap) -> Result<(), ApiError> {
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

fn normalize_request_body(body: &mut TokenRequestBody) {
    body.expires_at = body.expires_at.map(|at| at.to_offset(UtcOffset::UTC).replace_nanosecond(0).unwrap_or(at));
}

/// The kind of a submitted request, which decides what else it holds.
#[derive(Deserialize)]
struct SubmittedKind {
    kind: RequestKind,
}

/// A submitted request of the kind `token`: the fields of a token request beside the kind.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct SubmittedToken {
    #[serde(rename = "kind")]
    _kind: RequestKind,
    label: String,
    subject: SubjectBody,
    #[serde(default)]
    operator_choice: Option<OperatorChoiceBody>,
    #[serde(default)]
    grants: Vec<GrantRow>,
    #[serde(default)]
    directives: Vec<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    expires_at: Option<OffsetDateTime>,
}

impl From<SubmittedToken> for TokenRequestBody {
    fn from(submitted: SubmittedToken) -> TokenRequestBody {
        let SubmittedToken { _kind, label, subject, operator_choice, grants, directives, expires_at } = submitted;
        TokenRequestBody { label, subject, operator_choice, grants, directives, expires_at }
    }
}

async fn submit_request(
    State(service): State<Arc<Service>>,
    Extension(Client(client)): Extension<Client>,
    request: Request,
) -> Result<Response, ApiError> {
    check_json_header(request.headers())?;
    let bytes = axum::body::to_bytes(request.into_body(), MAX_SUBMISSION_BYTES).await.map_err(|_| {
        ApiError::bad_request(format!("The request body is larger than {MAX_SUBMISSION_BYTES} bytes or could not be read."))
    })?;
    let SubmittedKind { kind } = parse_json(&bytes)?;
    let mut body = match kind {
        RequestKind::Token => TokenRequestBody::from(parse_json::<SubmittedToken>(&bytes)?),
        RequestKind::Voucher | RequestKind::Template => {
            return Err(ApiError::invalid("kind", format!("this service does not take {} requests, only token requests", kind.as_str())));
        }
    };

    if body.grants.len() > MAX_REQUEST_ROWS {
        return Err(ApiError::invalid("grants", format!("at most {MAX_REQUEST_ROWS} grants may be requested at once")));
    }
    if body.directives.len() > MAX_REQUEST_ROWS {
        return Err(ApiError::invalid("directives", format!("at most {MAX_REQUEST_ROWS} directives may be requested at once")));
    }
    let request = body.to_request()?;
    let now = service.now();
    // Reuse the token module's authority-block validation with a syntactically valid handle.
    token::preview(&request, "kynes", now).map_err(refused)?;
    normalize_request_body(&mut body);
    let stored = serde_json::to_string(&body).map_err(|error| ApiError::internal(format!("The request could not be stored: {error}.")))?;
    let id = random_id().map_err(ApiError::internal)?;
    let record = RequestRecord {
        id: id.clone(),
        kind,
        client: Some(client),
        status: "pending".to_owned(),
        request: stored,
        created: now.unix_timestamp(),
        decided_by: None,
        decided_at: None,
        token_id: None,
        final_request: None,
    };
    service.store().add_request(record).await?;
    let review_url = format!("{}/requests/{id}", service.sessions().public_url());
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "status": "pending",
            "created-at": rfc3339(now.unix_timestamp()),
            "review-url": review_url,
        })),
    )
        .into_response())
}

async fn me(State(service): State<Arc<Service>>, Operator(operator): Operator) -> Result<Json<Value>, ApiError> {
    let record = service.store().operator(&operator).await?;
    Ok(Json(json!({
        "operator": operator,
        "has-keypair": record.is_some(),
        "public-key": record.map(|record| record.public_key),
    })))
}

async fn create_keypair(State(service): State<Arc<Service>>, Changing(operator): Changing) -> Result<Response, ApiError> {
    let exists = || ApiError::new(StatusCode::CONFLICT, "keypair-exists", "You already have a keypair.");
    if service.store().operator(&operator).await?.is_some() {
        return Err(exists());
    }
    let public_key = service.custody().create(&operator).await.map_err(|error| ApiError::custody(error.0))?;
    let record = OperatorRecord { handle: operator, public_key: public_key.to_string(), created: service.now().unix_timestamp() };
    if !service.store().add_operator(record.clone()).await? {
        return Err(exists());
    }
    Ok((StatusCode::CREATED, Json(operator_body(&record))).into_response())
}

/// `state=live`, the default, or `state=all`.
fn wants_all(query: Option<&str>) -> Result<bool, ApiError> {
    let mut all = false;
    for pair in query.unwrap_or_default().split('&').filter(|pair| !pair.is_empty()) {
        match pair.split_once('=').unwrap_or((pair, "")) {
            ("state", "live") => all = false,
            ("state", "all") => all = true,
            ("state", other) => return Err(ApiError::bad_request(format!("The state {other:?} is not one of live or all."))),
            _ => {}
        }
    }
    Ok(all)
}

async fn list_tokens(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    RawQuery(query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let now = service.now();
    let live_at = (!wants_all(query.as_deref())?).then_some(now.unix_timestamp());
    let tokens = service.store().tokens(&operator, live_at).await?;
    let entries = tokens.into_iter().map(|record| entry(record, now)).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "tokens": entries })))
}

async fn create_token(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    JsonBody(mut body): JsonBody<TokenRequestBody>,
) -> Result<Response, ApiError> {
    let request = body.to_request()?;
    if service.store().operator(&operator).await?.is_none() {
        return Err(no_keypair());
    }
    let now = service.now();
    let token = service.custody().sign(&operator, &request, now).await.map_err(|error| match error {
        SignError::NoKeypair => no_keypair(),
        SignError::Request(error) => refused(error),
        SignError::Custody(error) => ApiError::custody(error.0),
    })?;
    body.expires_at = body.expires_at.map(|at| at.to_offset(UtcOffset::UTC).replace_nanosecond(0).unwrap_or(at));
    let stored = serde_json::to_string(&body).map_err(|error| ApiError::internal(format!("The request could not be stored: {error}.")))?;
    let record = TokenRecord {
        id: random_id().map_err(ApiError::internal)?,
        operator,
        label: request.label,
        subject: request.subject.to_string(),
        request: stored,
        token: token.as_str().to_owned(),
        revocation_id: token.revocation_id().to_owned(),
        issued: now.unix_timestamp(),
        expires: request.expires.map(OffsetDateTime::unix_timestamp),
        revoked: None,
    };
    service.store().add_token(record.clone()).await?;
    Ok((StatusCode::CREATED, Json(entry(record, now)?)).into_response())
}

fn no_keypair() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "no-keypair", "Create your keypair before you sign a token.")
}

/// 16 random bytes in lower-case hexadecimal.
fn random_id() -> Result<String, String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| "The system's random number generator failed.".to_owned())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

async fn preview_token(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    JsonBody(body): JsonBody<TokenRequestBody>,
) -> Result<Json<Value>, ApiError> {
    let request = body.to_request()?;
    let datalog = token::preview(&request, &operator, service.now()).map_err(refused)?;
    Ok(Json(json!({ "datalog": datalog })))
}

fn no_token() -> ApiError {
    ApiError::not_found("You have no token with that id.")
}

async fn get_token(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    Segment(id): Segment,
) -> Result<Json<TokenEntry>, ApiError> {
    let record = service.store().token(&operator, &id).await?.ok_or_else(no_token)?;
    Ok(Json(entry(record, service.now())?))
}

async fn revoke_token(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
) -> Result<Json<TokenEntry>, ApiError> {
    let now = service.now();
    let record = service.store().revoke(&operator, &id, now.unix_timestamp()).await?.ok_or_else(no_token)?;
    Ok(Json(entry(record, now)?))
}

fn no_request() -> ApiError {
    ApiError::not_found("There is no request with that id.")
}

fn already_decided(status: &str, decided_by: Option<&str>, caller: &str) -> ApiError {
    let message = if decided_by == Some(caller) {
        match status {
            "approved" => "This request has already been approved and issued.",
            "denied" => "This request has already been denied.",
            "issuing" => "This request is already being approved or could not finish saving after signing; it cannot be signed again.",
            _ => "This request has already been decided.",
        }
    } else {
        "This request has already been decided."
    };
    ApiError::new(StatusCode::CONFLICT, "request-already-decided", message)
}

/// `state=pending`, the default, or `state=all`.
fn wants_all_requests(query: Option<&str>) -> Result<bool, ApiError> {
    let mut all = false;
    for pair in query.unwrap_or_default().split('&').filter(|pair| !pair.is_empty()) {
        match pair.split_once('=').unwrap_or((pair, "")) {
            ("state", "pending") => all = false,
            ("state", "all") => all = true,
            ("state", other) => return Err(ApiError::bad_request(format!("The state {other:?} is not one of pending or all."))),
            _ => {}
        }
    }
    Ok(all)
}

async fn list_requests(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    RawQuery(query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let include_decided = wants_all_requests(query.as_deref())?;
    let records = service.store().requests(&operator, include_decided).await?;
    let requests = records.into_iter().map(request_entry).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "requests": requests })))
}

async fn get_request(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    Segment(id): Segment,
) -> Result<Json<RequestEntry>, ApiError> {
    let record = service.store().request(&operator, &id).await?.ok_or_else(no_request)?;
    Ok(Json(request_entry(record)?))
}

async fn approve_request(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
    JsonBody(mut body): JsonBody<TokenRequestBody>,
) -> Result<Response, ApiError> {
    let request = body.to_request()?;
    let now = service.now();
    // Validate and prepare all local inputs before claiming or signing so post-sign work only persists.
    token::preview(&request, &operator, now).map_err(refused)?;
    normalize_request_body(&mut body);
    let stored = serde_json::to_string(&body).map_err(|error| ApiError::internal(format!("The request could not be stored: {error}.")))?;
    let token_id = random_id().map_err(ApiError::internal)?;
    if service.store().operator(&operator).await?.is_none() {
        return Err(no_keypair());
    }

    // Run claim, signing, and persistence inside a detached task so a client disconnect cannot strand a claimed request.
    let task = tokio::spawn(async move {
        match service.take_pending_approval(&id, &operator, &stored) {
            super::PendingApprovalLookup::Matched(pending) => return persist_approval(&service, &id, *pending).await,
            super::PendingApprovalLookup::EditedMismatch => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "request-already-decided",
                    "This request was already signed with different terms before saving failed; retry with the original terms to finish saving it, or submit a new request.",
                ));
            }
            super::PendingApprovalLookup::OtherOperator => return Err(already_decided("issuing", None, &operator)),
            super::PendingApprovalLookup::None => {}
        }
        match service.store().claim_request(&id, &operator).await? {
            ClaimOutcome::Claimed => {}
            ClaimOutcome::NotFound => return Err(no_request()),
            ClaimOutcome::AlreadyDecided { status, decided_by } => {
                return Err(already_decided(&status, decided_by.as_deref(), &operator));
            }
        }
        let signed = match service.custody().sign(&operator, &request, now).await {
            Ok(token) => token,
            Err(error) => {
                // Signing did not produce a token, so releasing the claim lets an operator retry safely.
                let _ = service.store().release_request_claim(&id, &operator).await;
                return Err(match error {
                    SignError::NoKeypair => no_keypair(),
                    SignError::Request(error) => refused(error),
                    SignError::Custody(error) => ApiError::custody(error.0),
                });
            }
        };
        let pending = super::PendingApproval {
            operator: operator.clone(),
            decided_at: now,
            final_request: stored.clone(),
            token: TokenRecord {
                id: token_id,
                operator,
                label: request.label,
                subject: request.subject.to_string(),
                request: stored,
                token: signed.as_str().to_owned(),
                revocation_id: signed.revocation_id().to_owned(),
                issued: now.unix_timestamp(),
                expires: request.expires.map(OffsetDateTime::unix_timestamp),
                revoked: None,
            },
        };
        persist_approval(&service, &id, pending).await
    });

    let (updated, token_record, decided_at) =
        task.await.map_err(|error| ApiError::internal(format!("Approval task failed: {error}.")))??;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "request": request_entry(updated)?,
            "token": entry(token_record, decided_at)?,
        })),
    )
        .into_response())
}

async fn persist_approval(
    service: &Arc<Service>,
    id: &str,
    pending: super::PendingApproval,
) -> Result<(RequestRecord, TokenRecord, OffsetDateTime), ApiError> {
    match service
        .store()
        .complete_approval(id, &pending.operator, pending.decided_at.unix_timestamp(), pending.final_request.clone(), pending.token.clone())
        .await
    {
        Ok(Some(record)) => Ok((record, pending.token, pending.decided_at)),
        Ok(None) => Err(already_decided("decided", None, &pending.operator)),
        Err(error) => {
            // Never release the claim back to pending after signing succeeded; retain the signed token for idempotent retry.
            service.store_pending_approval(id.to_owned(), pending);
            Err(error.into())
        }
    }
}

async fn deny_request(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
) -> Result<Json<RequestEntry>, ApiError> {
    let now = service.now();
    match service.store().deny_request(&id, &operator, now.unix_timestamp()).await? {
        DenyOutcome::Denied(record) => Ok(Json(request_entry(record)?)),
        DenyOutcome::NotFound => Err(no_request()),
        DenyOutcome::AlreadyDecided { status, decided_by } => Err(already_decided(&status, decided_by.as_deref(), &operator)),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantNamesBody {
    names: Vec<String>,
}

async fn get_grant_names(State(service): State<Arc<Service>>, Operator(_): Operator) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "names": service.store().grant_names().await? })))
}

async fn set_grant_names(
    State(service): State<Arc<Service>>,
    Changing(_): Changing,
    JsonBody(body): JsonBody<GrantNamesBody>,
) -> Result<Json<Value>, ApiError> {
    let mut seen = HashSet::new();
    for (index, name) in body.names.iter().enumerate() {
        let field = format!("names[{index}]");
        if !token::is_grant_name(name) {
            return Err(ApiError::invalid(
                field,
                format!("{name:?} is not a grant name: use lower-case letters, digits and hyphens, not starting with a hyphen"),
            ));
        }
        if name == OPERATOR_GRANT {
            return Err(ApiError::invalid(field, "a grant named operator is set with the operator choice, not as a grant"));
        }
        if !seen.insert(name) {
            return Err(ApiError::invalid(field, format!("{name:?} is listed twice")));
        }
    }
    service.store().set_grant_names(body.names.clone()).await?;
    Ok(Json(json!({ "names": body.names })))
}
