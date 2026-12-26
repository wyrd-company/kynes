//! The HTTP interface: one function for each endpoint of the HTTP specification.
//!
//! A handler reads its input into the `token` module's types and maps that module's errors to responses, so no token rule is repeated here. `docs/specifications/http-api.openapi.yml` defines every route and body, and the test suite holds the service to it.

mod templates;
mod vouchers;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Path, RawQuery, Request, State};
use axum::handler::Handler;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, any};
use axum::{Extension, Json, Router, middleware};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};
use serde_path_to_error::Segment as PathSegment;
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

use super::auth::clients::{self, Client};
use super::auth::{Changing, Operator, require_page_operator, sign_in};
use super::custody::{SignError, Signed, ToSign};
use super::log::log;
use super::store::{
    AddOutcome, ClaimOutcome, CompleteOutcome, DenyOutcome, OperatorRecord, RequestKind, RequestRecord, RequestStatus, StoreError,
    TokenRecord,
};
use super::terms::{self, Nonconforming, OperatorChoice, Terms, TermsGrant};
use super::{Attempt, Service, Unstored};
use crate::identity::{Identity, IdentityError, Kind};
use crate::token::{self, Grant, GrantEntry, OPERATOR_GRANT, RequestError, TokenRequest};

/// Maximum JSON body size of a submitted request.
const MAX_SUBMISSION_BYTES: usize = 64 * 1024;

/// Maximum number of grants or directives accepted in a submitted request.
const MAX_REQUEST_ROWS: usize = 100;

fn check_request_rows(grants: usize, directives: usize) -> Result<(), ApiError> {
    if grants > MAX_REQUEST_ROWS {
        return Err(ApiError::invalid("grants", format!("at most {MAX_REQUEST_ROWS} grants may be requested at once")));
    }
    if directives > MAX_REQUEST_ROWS {
        return Err(ApiError::invalid("directives", format!("at most {MAX_REQUEST_ROWS} directives may be requested at once")));
    }
    Ok(())
}

/// The longest a pickup is held open for a decision, in seconds.
const MAX_WAIT_SECONDS: u64 = 30;

/// How many characters of the pickup hash make the request's id.
const REQUEST_ID_LENGTH: usize = 32;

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

    pub(super) fn operator_changed() -> ApiError {
        ApiError::new(
            StatusCode::PRECONDITION_FAILED,
            "operator-changed",
            "This page is out of date or was opened for another operator. Reload the page to continue.",
        )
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

    fn token_not_stored(detail: impl Into<String>) -> ApiError {
        ApiError::server_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "token-not-stored",
            "The token was signed and could not be stored. Send the same again to store it; nothing is signed a second time.",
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

impl From<Nonconforming> for ApiError {
    fn from(error: Nonconforming) -> ApiError {
        ApiError::invalid(error.field, error.reason)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.status.is_server_error() {
            log!("error: {} {}: {}", self.status.as_u16(), self.code, self.detail.as_deref().unwrap_or(&self.message));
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

/// A JSON body, which is an object. One that is not JSON is answered 400 `bad-request`, and one that does not have the request's shape 422 `invalid-request` with the field it fails at. No answer repeats what the body holds.
pub struct JsonBody<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        parse_json(&read_body(request, state).await?).map(JsonBody)
    }
}

/// The body of an endpoint that takes no input. It is not used for anything, and is refused all the same when it holds a voucher.
pub struct NoInput;

impl<S: Send + Sync> FromRequest<S> for NoInput {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        if let Ok(Ok(body)) = read_body(request, state).await.map(|bytes| serde_json::from_slice(&bytes)) {
            refuse_vouchers(&body, None)?;
        }
        Ok(NoInput)
    }
}

async fn read_body<S: Send + Sync>(request: Request, state: &S) -> Result<Bytes, ApiError> {
    let read = Bytes::from_request(request, state).await;
    read.map_err(|rejection| ApiError::bad_request(format!("The body could not be read: {}", rejection.body_text())))
}

/// The fields that a body has beside [`Terms`].
trait OwnFields: DeserializeOwned {
    const NAMES: &'static [&'static str];
}

/// A JSON body that is [`Terms`] with fields of its own beside them, answered as [`JsonBody`] when it is not. Each part names the fields it fails at, which one type that holds the other as its own fields could not.
struct BodyWithTerms<T> {
    own: T,
    terms: Terms,
}

impl<T: OwnFields, S: Send + Sync> FromRequest<S> for BodyWithTerms<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        Self::from_fields(parse_json(&read_body(request, state).await?)?)
    }
}

impl<T: OwnFields> BodyWithTerms<T> {
    fn from_fields(fields: Map<String, Value>) -> Result<Self, ApiError> {
        let (own, terms): (Map<_, _>, Map<_, _>) = fields.into_iter().partition(|(name, _)| T::NAMES.contains(&name.as_str()));
        Ok(BodyWithTerms { own: conforming(Value::Object(own))?, terms: conforming(Value::Object(terms))? })
    }
}

/// Reads a JSON body as [`JsonBody`] says. It is refused when it holds a voucher.
fn parse_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ApiError> {
    check_body(bytes, None)?;
    deserialize(bytes)
}

/// Checks what holds for every body, whatever its shape: it is an object, it has lists only where one is defined, because a list in place of an object would be read by position, and it holds no voucher, except in the field `presents` at its top.
fn check_body(bytes: &[u8], presents: Option<&str>) -> Result<(), ApiError> {
    let body: Value = deserialize(bytes)?;
    if !body.is_object() {
        return Err(ApiError::invalid("", "the body is not an object"));
    }
    refuse_vouchers(&body, presents)?;
    refuse_misplaced_lists(&body, "")
}

/// The fields of any body that hold a list.
const LISTS: [&str; 3] = ["grants", "directives", "names"];

fn refuse_misplaced_lists(value: &Value, at: &str) -> Result<(), ApiError> {
    let Value::Object(fields) = value else { return Ok(()) };
    for (name, field) in fields {
        let at = below(at, name);
        match field {
            Value::Array(rows) if LISTS.contains(&name.as_str()) => {
                for (index, row) in rows.iter().enumerate() {
                    let at = format!("{at}[{index}]");
                    if row.is_array() {
                        return Err(ApiError::invalid(at, "this is not a list"));
                    }
                    refuse_misplaced_lists(row, &at)?;
                }
            }
            Value::Array(_) => return Err(ApiError::invalid(at, "this is not a list")),
            field => refuse_misplaced_lists(field, &at)?,
        }
    }
    Ok(())
}

/// Refuses a body that holds the text of a voucher, except in the field `presents` at its top. Anywhere else it would be stored, signed or shown to others, and whoever reads it could use the voucher. The answer names the field and not the text.
fn refuse_vouchers(body: &Value, presents: Option<&str>) -> Result<(), ApiError> {
    let elsewhere = match body {
        Value::Object(fields) => fields.iter().filter(|(name, _)| Some(name.as_str()) != presents).find_map(|(name, field)| {
            if terms::find_voucher(name).is_some() { Some(String::new()) } else { place_of_voucher(field, &below("", name)) }
        }),
        other => place_of_voucher(other, "").map(|_| String::new()),
    };
    match elsewhere {
        Some(at) => Err(ApiError::invalid(
            at,
            "this holds the text of a voucher, which whoever reads it can use: a voucher belongs in the field `voucher` of a request that presents it, and nowhere else",
        )),
        None => Ok(()),
    }
}

/// Where in `value`, which is at `at`, the text of a voucher is.
fn place_of_voucher(value: &Value, at: &str) -> Option<String> {
    match value {
        Value::String(text) => terms::find_voucher(text).map(|_| at.to_owned()),
        Value::Array(items) => items.iter().enumerate().find_map(|(index, item)| place_of_voucher(item, &format!("{at}[{index}]"))),
        Value::Object(fields) => fields.iter().find_map(|(name, field)| {
            if terms::find_voucher(name).is_some() { Some(at.to_owned()) } else { place_of_voucher(field, &below(at, name)) }
        }),
        Value::Null | Value::Bool(_) | Value::Number(_) => None,
    }
}

/// The field `name` of what is at `at`, as an answer names it: by the object that holds it when the name is in no form that a field has, because then it may be anything.
fn below(at: &str, name: &str) -> String {
    let is_field_name = name.len() <= 32 && !name.is_empty() && name.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'-'));
    match (is_field_name, at.is_empty()) {
        (false, _) => at.to_owned(),
        (true, true) => name.to_owned(),
        (true, false) => format!("{at}.{name}"),
    }
}

/// Reads JSON text into the shape `T`.
fn deserialize<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ApiError> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let value = conforming(&mut deserializer)?;
    deserializer.end().map_err(|error| ApiError::bad_request(format!("The body is not JSON: {}.", without_position(&error))))?;
    Ok(value)
}

/// Reads JSON into the shape `T`, naming the field that does not have it.
fn conforming<'de, T: DeserializeOwned>(json: impl Deserializer<'de, Error = serde_json::Error>) -> Result<T, ApiError> {
    serde_path_to_error::deserialize(json).map_err(|error| {
        let mut field = error.path().iter().fold(String::new(), |at, segment| match segment {
            PathSegment::Map { key } => below(&at, key),
            PathSegment::Seq { index } => format!("{at}[{index}]"),
            PathSegment::Enum { .. } | PathSegment::Unknown => at,
        });
        let inner = error.into_inner();
        let message = without_position(&inner);
        if !inner.is_data() {
            return ApiError::bad_request(format!("The body is not JSON: {message}."));
        }
        // The path ends at an unknown field, but at the object that lacks a missing one.
        if let Some(name) = message.strip_prefix("missing field `") {
            field = below(&field, name.split('`').next().unwrap_or_default());
        }
        ApiError::invalid(field, without_what_was_found(&message))
    })
}

/// Why a body does not have its shape, from what serde says, which is what it found and then what it expected. What it found is the caller's, so it is left out.
fn without_what_was_found(message: &str) -> String {
    let found = ["invalid type: ", "invalid value: ", "invalid length ", "unknown variant `", "unknown field `"];
    let Some(what) = found.iter().find(|what| message.starts_with(**what)) else { return message.to_owned() };
    let expected = message.rfind(", expected ").map(|at| &message[at + ", ".len()..]);
    match (*what, expected) {
        ("unknown field `", Some(expected)) => format!("there is no such field: {expected}"),
        ("unknown field `", None) => "there is no such field".to_owned(),
        (_, Some(expected)) => expected.to_owned(),
        (_, None) => "this does not have the form that is defined for it".to_owned(),
    }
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
    pub operator_choice: Option<OperatorChoice>,
    #[serde(default)]
    pub grants: Vec<GrantRow>,
    #[serde(default)]
    pub directives: Vec<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    #[serde(default)]
    pub lifetime_seconds: Option<i64>,
}

/// The expiry that is given, as a token holds it. It is the only end that may be given.
fn stated_expiry(expires_at: Option<OffsetDateTime>, lifetime_seconds: Option<i64>) -> Result<Option<OffsetDateTime>, ApiError> {
    if expires_at.is_some() && lifetime_seconds.is_some() {
        return Err(ApiError::invalid("lifetime-seconds", "give either expires-at or lifetime-seconds, not both"));
    }
    let writable = |at| in_utc(at).ok_or_else(|| ApiError::invalid("expires-at", "the expiry is after the year 9999"));
    expires_at.map(writable).transpose()
}

impl TokenRequestBody {
    /// What there is to sign. Only the subject and the expiry are checked here, because the `token` module takes them already parsed; the module checks the rest, and [`ToSign`] the lifetime, against a time.
    fn to_sign(&self) -> Result<ToSign, ApiError> {
        let expires = stated_expiry(self.expires_at, self.lifetime_seconds)?;
        let kind: Kind = self.subject.kind.parse().map_err(|_: IdentityError| {
            ApiError::invalid("subject.kind", "this is not a kind of identity: use t3-thread, dagu-workflow, dagu-run or other")
        })?;
        let subject = Identity::new(kind, self.subject.id.clone()).map_err(|error| ApiError::invalid("subject.id", error.to_string()))?;
        let request = TokenRequest {
            label: self.label.clone(),
            subject,
            operator_choice: self.operator_choice.map(|choice| choice.delegable),
            grants: self
                .grants
                .iter()
                .map(|row| GrantEntry { grant: Grant::new(&row.name, &row.value), delegable: row.delegable })
                .collect(),
            directives: self.directives.clone(),
            expires,
        };
        Ok(ToSign { request, lifetime_seconds: self.lifetime_seconds })
    }
}

/// A stored token as the HTTP interface returns it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
struct TokenEntry {
    id: String,
    label: String,
    subject: SubjectBody,
    operator_choice: Option<OperatorChoice>,
    grants: Vec<GrantRow>,
    directives: Vec<String>,
    issued_at: String,
    expires_at: Option<String>,
    lifetime_seconds: Option<i64>,
    revoked_at: Option<String>,
    state: &'static str,
    token: String,
    /// The voucher that produced it.
    voucher_id: Option<String>,
}

fn rfc3339(seconds: i64) -> String {
    OffsetDateTime::from_unix_timestamp(seconds).ok().and_then(|at| at.format(&Rfc3339).ok()).unwrap_or_else(|| seconds.to_string())
}

/// `revoked`, `expired` or `live`.
fn token_state(record: &TokenRecord, now: OffsetDateTime) -> &'static str {
    if record.revoked.is_some() {
        "revoked"
    } else if record.expires.is_some_and(|at| at < now.unix_timestamp()) {
        "expired"
    } else {
        "live"
    }
}

fn entry(record: TokenRecord, now: OffsetDateTime) -> Result<TokenEntry, ApiError> {
    let request: TokenRequestBody = serde_json::from_str(&record.request)
        .map_err(|error| ApiError::internal(format!("The stored request of token {} could not be read: {error}.", record.id)))?;
    let state = token_state(&record, now);
    Ok(TokenEntry {
        id: record.id,
        label: record.label,
        subject: request.subject,
        operator_choice: request.operator_choice,
        grants: request.grants,
        directives: request.directives,
        issued_at: rfc3339(record.issued),
        expires_at: record.expires.map(rfc3339),
        lifetime_seconds: request.lifetime_seconds,
        revoked_at: record.revoked.map(rfc3339),
        state,
        token: record.token,
        voucher_id: record.voucher_id,
    })
}

/// A stored request as the HTTP interface returns it to a signed-in operator.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
struct RequestEntry {
    id: String,
    kind: RequestKind,
    status: RequestStatus,
    client: Option<String>,
    created_at: String,
    decided_by: Option<String>,
    decided_at: Option<String>,
    token_id: Option<String>,
    presented_voucher_id: Option<String>,
    voucher_id: Option<String>,
    requested: Value,
    approved: Option<Value>,
}

fn request_entry(record: RequestRecord) -> Result<RequestEntry, ApiError> {
    let unreadable = |error| ApiError::internal(format!("The stored request {} could not be read: {error}.", record.id));
    let (requested, approved) = match record.kind {
        RequestKind::Template => (
            serde_json::from_str(&record.request).map_err(unreadable)?,
            record
                .final_request
                .as_ref()
                .map(|_| templates::approved_snapshot(&record).and_then(templates::template_entry))
                .transpose()?
                .map(|template| json!(template)),
        ),
        RequestKind::Voucher => (
            serde_json::from_str(&record.request).map_err(unreadable)?,
            record.final_request.as_deref().map(serde_json::from_str::<Terms>).transpose().map_err(unreadable)?.map(|body| json!(body)),
        ),
        _ => (
            json!(serde_json::from_str::<ProposedToken>(&record.request).map_err(unreadable)?),
            record
                .final_request
                .as_deref()
                .map(serde_json::from_str::<TokenRequestBody>)
                .transpose()
                .map_err(unreadable)?
                .map(|body| json!(body)),
        ),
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
        presented_voucher_id: record.presented_voucher_id,
        voucher_id: record.voucher_id,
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
    /// The session POST, PUT and DELETE routes that [`router`] puts behind the page operator check.
    session_changes: Router<Arc<Service>>,
    /// The routes under [`AGENT_PATH`], which [`router`] puts behind the check of the client's credentials.
    agent: Router<Arc<Service>>,
    endpoints: Vec<(Method, &'static str)>,
}

impl Routes {
    fn add(mut self, method: Method, path: &'static str, route: MethodRouter<Arc<Service>>) -> Routes {
        let router = if path.starts_with(AGENT_PATH) {
            &mut self.agent
        } else if !method.is_safe() && path.starts_with("/api/") && !path.starts_with("/api/public/") {
            &mut self.session_changes
        } else {
            &mut self.router
        };
        self.endpoints.push((method, path));
        *router = std::mem::take(router).route(path, route);
        self
    }

    fn get<H: Handler<T, Arc<Service>>, T: 'static>(self, path: &'static str, handler: H) -> Routes {
        self.add(Method::GET, path, axum::routing::get(handler))
    }

    fn post<H: Handler<T, Arc<Service>>, T: 'static>(self, path: &'static str, handler: H) -> Routes {
        self.add(Method::POST, path, axum::routing::post(handler))
    }

    fn delete<H: Handler<T, Arc<Service>>, T: 'static>(self, path: &'static str, handler: H) -> Routes {
        self.add(Method::DELETE, path, axum::routing::delete(handler))
    }

    fn put<H: Handler<T, Arc<Service>>, T: 'static>(self, path: &'static str, handler: H) -> Routes {
        self.add(Method::PUT, path, axum::routing::put(handler))
    }
}

fn routes() -> Routes {
    Routes { router: Router::new(), session_changes: Router::new(), agent: Router::new(), endpoints: Vec::new() }
        .get("/healthz", health)
        .get("/api/public/operators", list_operators)
        .get("/api/public/operators/{operator}", get_operator)
        .get("/api/public/revocations", list_revocations)
        .get("/api/agent/templates", templates::list_for_agents)
        .post("/api/agent/requests", submit_request)
        .post("/api/agent/requests/{id}/pickup", pick_up)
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
        .get("/api/templates", templates::list)
        .post("/api/templates", templates::create)
        .get("/api/templates/{id}", templates::get)
        .delete("/api/templates/{id}", templates::delete)
        .get("/api/templates/{id}/revisions", templates::revisions)
        .post("/api/templates/{id}/revisions", templates::revise)
        .get("/api/vouchers", vouchers::list)
        .post("/api/vouchers", vouchers::create)
        .post("/api/vouchers/preview", vouchers::preview)
        .get("/api/vouchers/{id}", vouchers::get)
        .post("/api/vouchers/{id}/cancel", vouchers::cancel)
        .get("/api/grant-names", get_grant_names)
        .put("/api/grant-names", set_grant_names)
}

/// Every method and path the HTTP interface serves, as the OpenAPI document writes them.
pub fn endpoints() -> Vec<(Method, &'static str)> {
    routes().endpoints
}

/// The HTTP interface's routes. Any other path under `/api/` answers 404, and a route called with a method it does not serve answers 405, both with an `Error` body. Under `/api/agent/` even those need a client's credentials.
pub fn router(service: Arc<Service>) -> Router {
    let Routes { router, session_changes, agent, .. } = routes();
    let agent = agent
        .route("/api/agent/{*rest}", any(unknown_path))
        .method_not_allowed_fallback(method_not_allowed)
        .route_layer(middleware::from_fn_with_state(service.clone(), clients::require));
    router
        .merge(session_changes.route_layer(middleware::from_fn_with_state(service.clone(), require_page_operator)))
        .route("/api/{*rest}", any(unknown_path))
        .method_not_allowed_fallback(method_not_allowed)
        .merge(agent)
        .with_state(service)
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
        None => Err(ApiError::not_found("No operator with that handle has a keypair.")),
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

/// `at` in UTC to the second, as a token holds it, or `None` when that is past the last year that can be written.
fn in_utc(at: OffsetDateTime) -> Option<OffsetDateTime> {
    at.checked_to_offset(UtcOffset::UTC)?.replace_nanosecond(0).ok()
}

/// Writes the content as it is stored and compared. An expiry that [`in_utc`] has no form for is refused by [`TokenRequestBody::to_sign`].
fn normalize_request_body(body: &mut TokenRequestBody) {
    body.expires_at = body.expires_at.map(|at| in_utc(at).unwrap_or(at));
}

/// The kind of a submitted request and whether it presents a voucher, which decide what else it holds.
#[derive(Deserialize)]
struct SubmittedKind {
    kind: RequestKind,
    #[serde(default)]
    voucher: Option<IgnoredAny>,
}

/// What a submission is recognised by when it is sent again.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct SubmittedPickupHash {
    pickup_hash: PickupHash,
}

/// The SHA-256 of a pickup secret, in lower-case hexadecimal.
#[derive(Deserialize)]
#[serde(try_from = "String")]
struct PickupHash(String);

impl TryFrom<String> for PickupHash {
    type Error = &'static str;

    fn try_from(text: String) -> Result<PickupHash, &'static str> {
        if is_hex_hash(&text) {
            Ok(PickupHash(text))
        } else {
            Err("a pickup-hash is the SHA-256 of the pickup secret, as 64 lower-case hexadecimal digits")
        }
    }
}

fn is_hex_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

impl PickupHash {
    fn of(pickup_secret: &str) -> PickupHash {
        PickupHash(sha256(pickup_secret.as_bytes()))
    }

    /// The id of the request that has this pickup hash.
    fn request_id(&self) -> &str {
        &self.0[..REQUEST_ID_LENGTH]
    }
}

/// The SHA-256 of `bytes`, in lower-case hexadecimal.
fn sha256(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A submitted request of the kind `token`: the fields of a token request beside the kind.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct SubmittedToken {
    #[serde(rename = "kind")]
    _kind: RequestKind,
    #[serde(rename = "pickup-hash")]
    _pickup_hash: PickupHash,
    #[serde(default, deserialize_with = "optional_text")]
    label: Option<String>,
    #[serde(default, deserialize_with = "optional_text")]
    template: Option<String>,
    subject: SubjectBody,
    #[serde(default)]
    operator_choice: Option<OperatorChoice>,
    #[serde(default)]
    grants: Vec<GrantRow>,
    #[serde(default)]
    directives: Vec<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    expires_at: Option<OffsetDateTime>,
    #[serde(default)]
    lifetime_seconds: Option<i64>,
}

fn optional_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

/// The stored proposal. Only a template can leave a grant blank. Old proposals have no source.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct ProposedToken {
    label: String,
    subject: SubjectBody,
    #[serde(default)]
    operator_choice: Option<OperatorChoice>,
    #[serde(default)]
    grants: Vec<TermsGrant>,
    #[serde(default)]
    directives: Vec<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    expires_at: Option<OffsetDateTime>,
    #[serde(default)]
    lifetime_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    template: Option<TemplateSource>,
}

#[derive(Debug, Serialize, Deserialize)]
struct TemplateSource {
    name: String,
    owner: Option<String>,
    revision: i64,
    supplied: Vec<String>,
}

impl SubmittedToken {
    /// Validate only what the agent sent, even when it asked to inherit the label. No validation here reads private terms.
    fn checked(self, now: OffsetDateTime) -> Result<(ProposedToken, Option<String>, bool), ApiError> {
        let SubmittedToken {
            _kind,
            _pickup_hash,
            label,
            template,
            subject,
            operator_choice,
            grants,
            directives,
            expires_at,
            lifetime_seconds,
        } = self;
        check_request_rows(grants.len(), directives.len())?;
        let has_label = label.is_some();
        let label = match label {
            Some(label) => label,
            None if template.is_some() => "Token request".to_owned(),
            None => return Err(ApiError::invalid("label", "give a label or name a template")),
        };
        let mut body = TokenRequestBody { label, subject, operator_choice, grants, directives, expires_at, lifetime_seconds };
        let request = body.to_sign()?.at(now)?;
        token::preview(&request, "kynes", now).map_err(refused)?;
        normalize_request_body(&mut body);
        let TokenRequestBody { label, subject, operator_choice, grants, directives, expires_at, lifetime_seconds } = body;
        let grants =
            grants.into_iter().map(|GrantRow { name, value, delegable }| TermsGrant { name, value: Some(value), delegable }).collect();
        let proposed = ProposedToken { label, subject, operator_choice, grants, directives, expires_at, lifetime_seconds, template: None };
        Ok((proposed, template, has_label))
    }
}

impl ProposedToken {
    /// Takes a copy of the current revision and records only which fields the agent contributed to that copy.
    async fn start_from(&mut self, service: &Service, name: String, has_label: bool) -> Result<(), ApiError> {
        let (owner, revision, terms) = templates::named(service, &name).await?;
        let (terms, mut supplied) = terms.fill(
            has_label.then(|| std::mem::take(&mut self.label)),
            self.operator_choice,
            std::mem::take(&mut self.grants),
            std::mem::take(&mut self.directives),
            self.lifetime_seconds,
            self.expires_at.is_some(),
        );
        supplied.push("subject".to_owned());
        self.label = terms.label;
        self.operator_choice = terms.operator_choice;
        self.grants = terms.grants;
        self.directives = terms.directives;
        self.lifetime_seconds = terms.lifetime_seconds;
        self.template = Some(TemplateSource { name, owner, revision, supplied });
        Ok(())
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
    // The same submission sent again is recognised before anything else about it is checked, because what it depends on may have changed since.
    let submission_hash = sha256(&bytes);
    let pickup_hash = deserialize::<SubmittedPickupHash>(&bytes).map(|submitted| submitted.pickup_hash);
    if let Ok(pickup_hash) = &pickup_hash
        && let Some(known) = service.store().submitted_request(pickup_hash.request_id()).await?
    {
        return submitted_again(&service, known, &submission_hash).await;
    }
    check_body(&bytes, Some("voucher"))?;
    let SubmittedKind { kind, voucher } = deserialize(&bytes)?;
    if voucher.is_some() {
        if kind != RequestKind::Token {
            return Err(ApiError::invalid("voucher", "a voucher can approve a request for a token only"));
        }
        return vouchers::submit(&service, client, pickup_hash?, submission_hash, &bytes).await;
    }
    let now = service.now();
    let pickup_hash = pickup_hash?;
    let proposal = async {
        match kind {
            RequestKind::Token => {
                let (mut body, template, has_label) = deserialize::<SubmittedToken>(&bytes)?.checked(now)?;
                if let Some(name) = template {
                    body.start_from(&service, name, has_label).await?;
                }
                Ok((json!(body), None, None))
            }
            RequestKind::Voucher => {
                let (body, hash) = deserialize::<vouchers::SubmittedVoucher>(&bytes)?.proposal(&service, now).await?;
                Ok((body, Some(hash), None))
            }
            RequestKind::Template => {
                let (body, target) = templates::proposal(&bytes, now)?;
                Ok((json!(body), None, Some(target)))
            }
        }
    }
    .await;
    let (stored, voucher_hash, proposal_target) = match proposal {
        Ok(proposal) => proposal,
        Err(error) => {
            // A concurrent copy may already have taken the revision that has since been deleted.
            if let Some(known) = service.store().submitted_request(pickup_hash.request_id()).await? {
                return submitted_again(&service, known, &submission_hash).await;
            }
            return Err(error);
        }
    };
    let record = RequestRecord {
        id: pickup_hash.request_id().to_owned(),
        kind,
        client: Some(client),
        status: RequestStatus::Pending,
        request: stored.to_string(),
        pickup_hash: Some(pickup_hash.0),
        submission_hash: Some(submission_hash.clone()),
        created: now.unix_timestamp(),
        decided_by: None,
        decided_at: None,
        token_id: None,
        final_request: None,
        presented_voucher_id: None,
        voucher_hash,
        voucher_id: None,
    };
    let outcome = match proposal_target {
        Some(target) => templates::submit(&service, record.clone(), target).await?,
        None => service.store().add_request(record.clone()).await?,
    };
    match outcome {
        AddOutcome::VoucherHashInUse => Err(vouchers::hash_in_use()),
        AddOutcome::Added => Ok(receipt(&service, StatusCode::CREATED, &record)),
        // The same submission was sent twice at once, and the other one was stored first.
        AddOutcome::Known(known) => submitted_again(&service, *known, &submission_hash).await,
    }
}

/// What an agent gets back about a request it submitted.
fn receipt(service: &Service, status: StatusCode, record: &RequestRecord) -> Response {
    let body = json!({
        "id": record.id,
        "status": record.status,
        "created-at": rfc3339(record.created),
        "review-url": format!("{}/requests/{}", service.sessions().public_url(), record.id),
    });
    (status, Json(body)).into_response()
}

/// Answers a submission whose request is stored already, as `record` was read: the same one with that request once no attempt to sign its token is running, and any other with a conflict. A token that was signed and could not be stored is stored now.
///
/// A request that presented a voucher goes away when its token could not be signed, and another submission can take its id then. So every record that is read here, and the token that is held, has to be this submission's before it says anything about it.
async fn submitted_again(service: &Arc<Service>, mut record: RequestRecord, submission_hash: &str) -> Result<Response, ApiError> {
    let id = record.id.clone();
    let mut progress = service.progress();
    let mut nothing_ran = false;
    loop {
        if record.submission_hash.as_deref() != Some(submission_hash) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "pickup-hash-in-use",
                "Another request has this pickup-hash. Generate a new pickup secret, and submit again with its hash.",
            ));
        }
        if record.status != RequestStatus::Issuing {
            return Ok(receipt(service, StatusCode::OK, &record));
        }
        if let Some((unstored, attempt)) = service.take_unstored(&id, |held| held.submission_hash.as_deref() == Some(submission_hash)) {
            store_held(attempt, unstored).await?;
        } else if service.is_attempted(&id) {
            nothing_ran = false;
            progress.changed().await.map_err(|error| ApiError::internal(format!("Waiting for the token failed: {error}.")))?;
        } else if nothing_ran {
            // Signing failed and its claim could not be undone, so there is nothing to wait for before the next start.
            return Err(StoreError(format!("the request {id} stays claimed until the next start, which interrupts it")).into());
        } else {
            // The attempt may have ended after the request was read. Only what is read from here on says what it left.
            nothing_ran = true;
        }
        record = service.store().submitted_request(&id).await?.ok_or_else(|| {
            ApiError::custody(format!("the submission of the request {id} waited for an attempt to sign its token, which failed"))
        })?;
    }
}

/// What an agent sends to collect the result of its request.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct PickupBody {
    pickup_secret: String,
    #[serde(default)]
    wait_seconds: u64,
}

async fn pick_up(State(service): State<Arc<Service>>, Segment(id): Segment, request: Request) -> Response {
    let mut response = picked_up(&service, &id, request).await.into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn picked_up(service: &Service, id: &str, request: Request) -> Result<Json<Value>, ApiError> {
    check_json_header(request.headers())?;
    let headers = request.headers().clone();
    let JsonBody(PickupBody { pickup_secret, wait_seconds }) = JsonBody::from_request(request, &()).await?;
    if wait_seconds > MAX_WAIT_SECONDS {
        return Err(ApiError::invalid("wait-seconds", format!("a pickup waits for at most {MAX_WAIT_SECONDS} seconds")));
    }
    let pickup_hash = PickupHash::of(&pickup_secret).0;
    let until = tokio::time::Instant::now() + Duration::from_secs(wait_seconds);
    let mut progress = service.progress();
    let mut waited = false;
    let read = async || service.store().pick_up(id, &pickup_hash).await?.ok_or_else(no_request);
    let mut found = loop {
        let found = read().await?;
        let undecided = matches!(found.0.status, RequestStatus::Pending | RequestStatus::Issuing);
        if !undecided || wait_seconds == 0 || service.is_stopping() {
            break found;
        }
        waited = true;
        if tokio::time::timeout_at(until, progress.changed()).await.is_err() {
            break found;
        }
    };
    if waited {
        // The client's secret may have been changed because someone else has it. Checking it can take a while, in which the token may have been revoked.
        service.clients().authenticate(&headers).await?;
        found = read().await?;
    }
    let (record, token, voucher) = found;
    let status = match record.status {
        RequestStatus::Pending | RequestStatus::Issuing => "pending",
        RequestStatus::Denied => "denied",
        RequestStatus::Interrupted => "interrupted",
        RequestStatus::Approved if record.kind == RequestKind::Template => return Ok(Json(templates::picked_up(&record)?)),
        RequestStatus::Approved if record.kind == RequestKind::Voucher => {
            let voucher = voucher.ok_or_else(|| ApiError::internal(format!("The approved request {id} has no voucher.")))?;
            return Ok(Json(vouchers::picked_up(voucher, service.now())?));
        }
        RequestStatus::Approved => {
            let token = token.ok_or_else(|| ApiError::internal(format!("The approved request {id} has no token.")))?;
            match token_state(&token, service.now()) {
                "live" => return Ok(Json(json!({ "status": "approved", "token": token.token }))),
                ended => ended,
            }
        }
    };
    Ok(Json(json!({ "status": status })))
}

async fn me(State(service): State<Arc<Service>>, Operator(operator): Operator) -> Result<Json<Value>, ApiError> {
    let record = service.store().operator(&operator).await?;
    Ok(Json(json!({
        "operator": operator,
        "has-keypair": record.is_some(),
        "public-key": record.map(|record| record.public_key),
    })))
}

async fn create_keypair(State(service): State<Arc<Service>>, Changing(operator): Changing, _: NoInput) -> Result<Response, ApiError> {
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
            ("state", _) => return Err(ApiError::bad_request("The state is not one of live or all.")),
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
    let to_sign = body.to_sign()?;
    // A lifetime that no time can end is refused before anything is asked of the key store.
    to_sign.at(service.now())?;
    if service.store().operator(&operator).await?.is_none() {
        return Err(no_keypair());
    }
    let signed = service.custody().sign(&operator, &to_sign, service.clock()).await.map_err(unsigned)?;
    normalize_request_body(&mut body);
    let stored = serde_json::to_string(&body).map_err(|error| ApiError::internal(format!("The request could not be stored: {error}.")))?;
    let record = token_record(random_id().map_err(ApiError::internal)?, operator, to_sign.request, stored, signed, None);
    service.store().add_token(record.clone()).await?;
    Ok((StatusCode::CREATED, Json(entry(record, service.now())?)).into_response())
}

/// A signed token as it is stored, with the times that are in it. `approved` is the content it was signed from, as JSON, and `voucher_id` the voucher that produced it.
fn token_record(
    id: String,
    operator: String,
    request: TokenRequest,
    approved: String,
    signed: Signed,
    voucher_id: Option<String>,
) -> TokenRecord {
    TokenRecord {
        id,
        operator,
        label: request.label,
        subject: request.subject.to_string(),
        request: approved,
        token: signed.token.as_str().to_owned(),
        revocation_id: signed.token.revocation_id().to_owned(),
        issued: signed.issued.unix_timestamp(),
        expires: signed.expires.map(OffsetDateTime::unix_timestamp),
        revoked: None,
        voucher_id,
    }
}

/// The response when nothing was signed.
fn unsigned(error: SignError) -> ApiError {
    match error {
        SignError::NoKeypair => no_keypair(),
        SignError::Request(error) => refused(error),
        SignError::Time(error) => error.into(),
        SignError::Custody(error) => ApiError::custody(error.0),
    }
}

fn no_keypair() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "no-keypair", "Create your keypair before you sign a token.")
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; N];
    ring::rand::SystemRandom::new().fill(&mut bytes).map_err(|_| "The system's random number generator failed.".to_owned())?;
    Ok(bytes)
}

/// 16 random bytes in lower-case hexadecimal.
fn random_id() -> Result<String, String> {
    random_bytes::<16>().map(|bytes| hex(&bytes))
}

async fn preview_token(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    JsonBody(body): JsonBody<TokenRequestBody>,
) -> Result<Json<Value>, ApiError> {
    let now = service.now();
    let request = body.to_sign()?.at(now)?;
    let datalog = token::preview(&request, &operator, now).map_err(refused)?;
    Ok(Json(json!({ "datalog": datalog, "lifetime-seconds": body.lifetime_seconds })))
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
    _: NoInput,
) -> Result<Json<TokenEntry>, ApiError> {
    let now = service.now();
    let record = service.store().revoke(&operator, &id, now.unix_timestamp()).await?.ok_or_else(no_token)?;
    Ok(Json(entry(record, now)?))
}

fn no_request() -> ApiError {
    ApiError::not_found("There is no request with that id.")
}

fn already_decided(status: RequestStatus, decided_by: Option<&str>, caller: &str) -> ApiError {
    let message = if decided_by == Some(caller) {
        match status {
            RequestStatus::Approved => "This request has already been approved.",
            RequestStatus::Denied => "This request has already been denied.",
            RequestStatus::Issuing => {
                "This request has already been approved, and its token is being signed or stored. When that fails, send the same approval \
                 again to store the token."
            }
            RequestStatus::Interrupted => {
                "Kynes stopped while it was signing the token for this request, so it yields none. The agent has to submit a new request."
            }
            RequestStatus::Pending => "This request has already been decided.",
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
            ("state", _) => return Err(ApiError::bad_request("The state is not one of pending or all.")),
            _ => {}
        }
    }
    Ok(all)
}

/// Whether an operator sees `record`, which the store gives them. While its token is being signed they do not, because there is nothing to do about it; they do once it could not be stored.
fn shown(service: &Service, record: &RequestRecord) -> bool {
    record.status != RequestStatus::Issuing || service.is_unstored(&record.id)
}

async fn list_requests(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    RawQuery(query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let include_decided = wants_all_requests(query.as_deref())?;
    let records = service.store().requests(&operator, include_decided).await?;
    let requests = records.into_iter().filter(|record| shown(&service, record)).map(request_entry).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "requests": requests })))
}

async fn get_request(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    Segment(id): Segment,
) -> Result<Json<RequestEntry>, ApiError> {
    let record = service.store().request(&operator, &id).await?.filter(|record| shown(&service, record)).ok_or_else(no_request)?;
    Ok(Json(request_entry(record)?))
}

async fn approve_request(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
    request: Request,
) -> Result<Response, ApiError> {
    let bytes = read_body(request, &()).await;
    let text = |body: &TokenRequestBody| {
        serde_json::to_string(body).map_err(|error| ApiError::internal(format!("The request could not be stored: {error}.")))
    };
    // The decision is checked before the content. In particular the expiry of a previously signed token may have passed.
    let known = service.store().request_for_decision(&operator, &id).await?.ok_or_else(no_request)?;
    if known.kind == RequestKind::Template {
        if known.status != RequestStatus::Pending {
            return Err(already_decided(known.status, known.decided_by.as_deref(), &operator));
        }
        return templates::approve(&service, &operator, &id, &bytes?).await;
    }
    if known.kind == RequestKind::Voucher {
        if known.status != RequestStatus::Pending {
            return Err(already_decided(known.status, known.decided_by.as_deref(), &operator));
        }
        return vouchers::approve(&service, &operator, &id, &bytes?).await;
    }
    let body = bytes.and_then(|bytes| parse_json::<TokenRequestBody>(&bytes)).map(|mut body| {
        normalize_request_body(&mut body);
        body
    });
    if known.status != RequestStatus::Pending {
        let approved = body.and_then(|body| text(&body)).ok();
        let same = |held: &Unstored| held.token.operator == operator && Some(&held.approved) == approved.as_ref();
        return match service.take_unstored(&id, same) {
            Some((unstored, attempt)) => approval(&service, store_held(attempt, unstored).await?, &operator),
            None => Err(already_decided(known.status, known.decided_by.as_deref(), &operator)),
        };
    }

    let body = body?;
    let now = service.now();
    let to_sign = body.to_sign()?;
    let approved = text(&body)?;
    // Validate and prepare all local inputs before claiming or signing so post-sign work only persists.
    token::preview(&to_sign.at(now)?, &operator, now).map_err(refused)?;
    let token_id = random_id().map_err(ApiError::internal)?;
    if service.store().operator(&operator).await?.is_none() {
        return Err(no_keypair());
    }
    // Claim, sign and store in a task of its own, so that a dropped connection cannot strand a claimed request.
    let task = tokio::spawn({
        let (service, operator) = (service.clone(), operator.clone());
        async move {
            let _attempt = service.attempt(&id);
            match service.store().claim_request(&id, &operator, now.unix_timestamp(), &approved).await? {
                ClaimOutcome::Claimed => {
                    let submission_hash = known.submission_hash;
                    issue_token(&service, Claim { id, submission_hash, token_id, operator, to_sign, approved, voucher_id: None }).await
                }
                ClaimOutcome::NotFound => Err(no_request()),
                ClaimOutcome::AlreadyDecided { status, decided_by } => Err(already_decided(status, decided_by.as_deref(), &operator)),
            }
        }
    });
    approval(&service, finish(task).await?, &operator)
}

/// The answer to an approval by `operator`: the decided request and the token.
fn approval(service: &Service, issued: Issued, operator: &str) -> Result<Response, ApiError> {
    match issued {
        Issued::Stored(record, token) => {
            let body = json!({ "request": request_entry(*record)?, "token": entry(*token, service.now())? });
            Ok((StatusCode::CREATED, Json(body)).into_response())
        }
        Issued::VoucherCancelled(record) => Err(already_decided(record.status, record.decided_by.as_deref(), operator)),
    }
}

/// What became of a claimed request whose token was signed.
#[derive(Debug)]
enum Issued {
    /// The token is stored and the request approved.
    Stored(Box<RequestRecord>, Box<TokenRecord>),
    /// The voucher that the request presented was cancelled meanwhile: the token is discarded and the request denied.
    VoucherCancelled(Box<RequestRecord>),
}

/// What a task that signs or stores a token came to.
async fn finish<T>(task: tokio::task::JoinHandle<Result<T, ApiError>>) -> Result<T, ApiError> {
    task.await.map_err(|error| ApiError::internal(format!("The task that issues the token failed: {error}.")))?
}

/// Stores a token that was held, in a task of its own, so that a dropped connection cannot lose it.
async fn store_held(attempt: Attempt, unstored: Unstored) -> Result<Issued, ApiError> {
    finish(tokio::spawn(async move { store_token(&attempt.service, &attempt.id, unstored).await })).await
}

/// A request that is claimed for an operator, by their approval or by their voucher, with what it takes to sign and store its token.
struct Claim {
    id: String,
    submission_hash: Option<String>,
    token_id: String,
    operator: String,
    to_sign: ToSign,
    /// What was approved, as the request records it.
    approved: String,
    /// The voucher that the request presented, if any.
    voucher_id: Option<String>,
}

/// Signs the token of a claimed request, and stores it with the decision. When signing fails, the claim is undone.
async fn issue_token(service: &Service, claim: Claim) -> Result<Issued, ApiError> {
    let Claim { id, submission_hash, token_id, operator, to_sign, approved, voucher_id } = claim;
    let signed = match service.custody().sign(&operator, &to_sign, service.clock()).await {
        Ok(signed) => signed,
        Err(error) => {
            // Nothing was signed, so the request can be approved or submitted again.
            if let Err(error) = service.store().release_request_claim(&id, &operator).await {
                log!("error: the request {id} was not signed, stays claimed all the same, and is interrupted at the next start: {error}");
            }
            return Err(unsigned(error));
        }
    };
    let token = token_record(token_id, operator, to_sign.request, approved.clone(), signed, voucher_id);
    store_token(service, &id, Unstored { submission_hash, approved, token }).await
}

/// Stores a signed token and the approval of its request `id`, unless the voucher it comes from has been cancelled. When that fails, the token is held, so that the next attempt signs nothing.
async fn store_token(service: &Service, id: &str, unstored: Unstored) -> Result<Issued, ApiError> {
    match service.store().complete_approval(id, unstored.token.clone()).await {
        Ok(CompleteOutcome::Approved(record)) => Ok(Issued::Stored(Box::new(record), Box::new(unstored.token))),
        Ok(CompleteOutcome::VoucherCancelled(record)) => Ok(Issued::VoucherCancelled(Box::new(record))),
        Ok(CompleteOutcome::NotClaimed) => Err(ApiError::internal(format!("The request {id} was not claimed when its token was stored."))),
        Err(error) => {
            service.hold_unstored(id.to_owned(), unstored);
            Err(ApiError::token_not_stored(error.0))
        }
    }
}

async fn deny_request(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
    _: NoInput,
) -> Result<Json<RequestEntry>, ApiError> {
    let now = service.now();
    let task = tokio::spawn({
        let service = service.clone();
        async move {
            let outcome = service.store().deny_request(&id, &operator, now.unix_timestamp()).await?;
            if matches!(outcome, DenyOutcome::Denied(_)) {
                service.progressed();
            }
            Ok((outcome, operator))
        }
    });
    let (outcome, operator) = finish(task).await?;
    match outcome {
        DenyOutcome::Denied(record) => Ok(Json(request_entry(*record)?)),
        DenyOutcome::NotFound => Err(no_request()),
        DenyOutcome::AlreadyDecided { status, decided_by } => Err(already_decided(status, decided_by.as_deref(), &operator)),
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
                "this is not a grant name: use lower-case letters, digits and hyphens, not starting with a hyphen",
            ));
        }
        if name == OPERATOR_GRANT {
            return Err(ApiError::invalid(field, "a grant named operator is set with the operator choice, not as a grant"));
        }
        if !seen.insert(name) {
            return Err(ApiError::invalid(field, "this name is listed twice"));
        }
    }
    service.store().set_grant_names(body.names.clone()).await?;
    Ok(Json(json!({ "names": body.names })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::secret::{Secret, SecretSource, SecretString};
    use crate::server::auth::Sessions;
    use crate::server::custody::Memory;
    use crate::server::store::Store;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_concurrent_submission_uses_the_first_receipt_when_the_template_has_just_been_deleted() {
        use crate::server::store::templates::{RevisionRecord, TemplateRecord};
        use std::sync::Mutex;
        use std::sync::mpsc;

        let state_dir = tempfile::tempdir().unwrap();
        let key = SecretSource::Value(SecretString::new("a cookie key for the tests, at least 32 bytes".to_owned()));
        let sessions = Sessions::new(Secret { source: key, dir: Default::default() }, &"https://kynes.example.com".parse().unwrap());
        let (paused, at_clock) = tokio::sync::oneshot::channel();
        let (resume, wait) = mpsc::channel();
        let (paused, wait) = (Mutex::new(Some(paused)), Mutex::new(wait));
        let now = time::macros::datetime!(2026-12-16 08:00 UTC);
        let service = Arc::new(Service::new(Store::open(state_dir.path()).unwrap(), Arc::new(Memory::new()), sessions).with_clock(
            Arc::new(move || {
                let paused = paused.lock().unwrap().take();
                if let Some(paused) = paused {
                    paused.send(()).unwrap();
                    wait.lock().unwrap().recv_timeout(Duration::from_secs(15)).unwrap();
                }
                now
            }),
        ));
        let id = "a".repeat(32);
        service
            .store()
            .add_template(TemplateRecord {
                id: id.clone(),
                owner: None,
                name: "release".to_owned(),
                current: RevisionRecord {
                    number: 1,
                    content: json!({ "label": "Release" }).to_string(),
                    author: "alice".to_owned(),
                    created: now.unix_timestamp(),
                    request_id: None,
                },
            })
            .await
            .unwrap();
        let body = json!({
            "kind": "token", "pickup-hash": "b".repeat(64), "template": "release",
            "subject": { "kind": "t3-thread", "id": "release-thread" }
        })
        .to_string();
        let submit = |service, body| async move {
            let request = Request::builder().header(header::CONTENT_TYPE, "application/json").body(axum::body::Body::from(body)).unwrap();
            submit_request(State(service), Extension(Client("workspace".to_owned())), request).await.unwrap()
        };

        // The first copy has already looked for a stored request, and has yet to look up the template.
        let first = tokio::spawn(submit(service.clone(), body.clone()));
        tokio::time::timeout(Duration::from_secs(10), at_clock).await.unwrap().unwrap();
        let second = submit(service.clone(), body).await;
        assert_eq!(second.status(), StatusCode::CREATED);
        assert!(service.store().delete_template("alice", &id).await.unwrap());
        resume.send(()).unwrap();
        let retried = first.await.unwrap();
        assert_eq!(retried.status(), StatusCode::OK);
        let receipt = |response: Response| axum::body::to_bytes(response.into_body(), 4096);
        assert_eq!(receipt(retried).await.unwrap(), receipt(second).await.unwrap());
    }

    /// While one submission waits, the attempt it waits for fails, which deletes the request, and another submission with the same pickup hash takes the id. The first is told that, and neither gets the other's answer nor stores the other's token.
    #[tokio::test]
    async fn a_request_that_took_the_id_of_one_that_went_away_is_another() {
        let state_dir = tempfile::tempdir().unwrap();
        let service = Arc::new(service(state_dir.path()).await);
        let request = |id: &str, submission: &str| RequestRecord {
            id: id.to_owned(),
            kind: RequestKind::Token,
            status: RequestStatus::Issuing,
            client: None,
            request: "{}".to_owned(),
            pickup_hash: Some(id.to_owned()),
            submission_hash: Some(submission.to_owned()),
            created: 1,
            decided_by: Some("alice".to_owned()),
            decided_at: Some(1),
            token_id: None,
            final_request: Some("{}".to_owned()),
            presented_voucher_id: None,
            voucher_hash: None,
            voucher_id: None,
        };
        for held in [false, true] {
            let id = if held { "held" } else { "decided" };
            let read = request(id, "the first");
            // What is stored by now is the other one: decided, or with a signed token that could not be stored.
            let mut other = request(id, "the second");
            if held {
                let subject = Identity::new(Kind::Other, "x").unwrap();
                let content = TokenRequest {
                    label: "x".to_owned(),
                    subject,
                    operator_choice: None,
                    grants: Vec::new(),
                    directives: Vec::new(),
                    expires: None,
                };
                let to_sign = ToSign { request: content.clone(), lifetime_seconds: None };
                let signed = service.custody().sign("alice", &to_sign, service.clock()).await.unwrap();
                let token = token_record("the-token".to_owned(), "alice".to_owned(), content, "{}".to_owned(), signed, None);
                let submission_hash = other.submission_hash.clone();
                service.hold_unstored(id.to_owned(), Unstored { submission_hash, approved: "{}".to_owned(), token });
            } else {
                other.status = RequestStatus::Denied;
            }
            service.store().add_request(other).await.unwrap();
            let answer = submitted_again(&service, read, "the first").await.unwrap_err();
            assert_eq!((answer.status(), answer.code()), (StatusCode::CONFLICT, "pickup-hash-in-use"), "{id}");
            assert_eq!(service.is_unstored(id), held, "the other's token is still held for the other");
            assert!(service.store().tokens("alice", None).await.unwrap().is_empty());
        }
        // For the other one it is there.
        let read = service.store().submitted_request("held").await.unwrap().unwrap();
        assert_eq!(submitted_again(&service, read, "the second").await.unwrap().status(), StatusCode::OK);
        assert_eq!(service.store().tokens("alice", None).await.unwrap().len(), 1);
    }

    /// A service with a keypair for `alice`.
    async fn service(state_dir: &std::path::Path) -> Service {
        let key = SecretSource::Value(SecretString::new("a cookie key for the tests, at least 32 bytes".to_owned()));
        let sessions = Sessions::new(Secret { source: key, dir: Default::default() }, &"https://kynes.example.com".parse().unwrap());
        let service = Service::new(Store::open(state_dir).unwrap(), Arc::new(Memory::new()), sessions);
        let public_key = service.custody().create("alice").await.unwrap().to_string();
        service.store().add_operator(OperatorRecord { handle: "alice".to_owned(), public_key, created: 1 }).await.unwrap();
        service
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropping_voucher_approval_still_wakes_the_collector_when_the_decision_is_stored() {
        use std::sync::{Mutex, mpsc};

        let state_dir = tempfile::tempdir().unwrap();
        let (paused, at_clock) = tokio::sync::oneshot::channel();
        let (resume, waiting) = mpsc::channel();
        let (paused, waiting) = (Mutex::new(Some(paused)), Mutex::new(waiting));
        let service = Arc::new(service(state_dir.path()).await.with_clock(Arc::new(move || {
            if let Some(paused) = paused.lock().unwrap().take() {
                paused.send(()).unwrap();
                waiting.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
            }
            time::macros::datetime!(2026-12-16 08:00 UTC)
        })));
        let pickup_hash = PickupHash::of("test pickup secret").0;
        let id = "voucher-awaiting-approval";
        let pending = RequestRecord {
            id: id.to_owned(),
            kind: RequestKind::Voucher,
            status: RequestStatus::Pending,
            client: Some("workspace".to_owned()),
            request: json!({ "label": "Release", "requested-by": { "kind": "other", "id": "requester" } }).to_string(),
            pickup_hash: Some(pickup_hash.clone()),
            submission_hash: Some("the submission".to_owned()),
            created: 1,
            decided_by: None,
            decided_at: None,
            token_id: None,
            final_request: None,
            presented_voucher_id: None,
            voucher_hash: Some("a voucher hash".to_owned()),
            voucher_id: None,
        };
        assert_eq!(service.store().add_request(pending).await.unwrap(), AddOutcome::Added);
        let mut progress = service.progress();
        let approval = tokio::spawn({
            let service = service.clone();
            async move { vouchers::approve(&service, "alice", id, br#"{"label":"Release","limits":{"max-tokens":1}}"#).await }
        });
        tokio::time::timeout(Duration::from_secs(5), at_clock).await.unwrap().unwrap();
        approval.abort();
        assert!(approval.await.unwrap_err().is_cancelled());
        resume.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), progress.changed()).await.expect("the waiting collector was not woken").unwrap();
        let (request, _, voucher) = service.store().pick_up(id, &pickup_hash).await.unwrap().unwrap();
        assert_eq!(request.status, RequestStatus::Approved);
        assert_eq!(voucher.unwrap().max_tokens, Some(1));
    }

    #[tokio::test]
    async fn dropping_denial_still_wakes_the_collector_when_the_decision_is_stored() {
        use std::future::Future;
        use std::task::{Context, Waker};

        let state_dir = tempfile::tempdir().unwrap();
        let service = Arc::new(service(state_dir.path()).await);
        let pickup_hash = PickupHash::of("test pickup secret").0;
        let body = json!({
            "kind": "voucher", "pickup-hash": pickup_hash, "voucher-hash": "a".repeat(64),
            "label": "Release", "requested-by": { "kind": "other", "id": "requester" }
        });
        let request =
            Request::builder().header(header::CONTENT_TYPE, "application/json").body(axum::body::Body::from(body.to_string())).unwrap();
        let result = submit_request(State(service.clone()), Extension(Client("workspace".to_owned())), request).await.unwrap();
        assert_eq!(result.status(), StatusCode::CREATED);
        let reply: Value = serde_json::from_slice(&axum::body::to_bytes(result.into_body(), 4096).await.unwrap()).unwrap();
        let id = reply["id"].as_str().unwrap().to_owned();
        let mut progress = service.progress();

        // Poll once to start the decision on the single-threaded runtime, then drop the handler before it can read the result.
        {
            let mut denial =
                std::pin::pin!(deny_request(State(service.clone()), Changing("alice".to_owned()), Segment(id.clone()), NoInput));
            assert!(denial.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        }
        tokio::time::timeout(Duration::from_secs(5), progress.changed())
            .await
            .expect("the denied request did not wake the collector")
            .unwrap();
        let (request, _, voucher) = service.store().pick_up(&id, &pickup_hash).await.unwrap().unwrap();
        assert_eq!(request.status, RequestStatus::Denied);
        assert!(voucher.is_none());
    }

    /// The request was read while its token was being signed, and by the time that is looked at the attempt has ended.
    #[tokio::test]
    async fn a_submission_sent_again_is_answered_by_how_the_request_stands_and_not_by_how_it_was_read() {
        let state_dir = tempfile::tempdir().unwrap();
        let service = Arc::new(service(state_dir.path()).await);
        for (id, ends) in [("signed", true), ("stranded", false)] {
            let pending = RequestRecord {
                id: id.to_owned(),
                kind: RequestKind::Token,
                status: RequestStatus::Pending,
                client: None,
                request: "{}".to_owned(),
                pickup_hash: None,
                submission_hash: Some("the submission".to_owned()),
                created: 1,
                decided_by: None,
                decided_at: None,
                token_id: None,
                final_request: None,
                presented_voucher_id: None,
                voucher_hash: None,
                voucher_id: None,
            };
            service.store().add_request(pending).await.unwrap();
            assert_eq!(service.store().claim_request(id, "alice", 2, "{}").await.unwrap(), ClaimOutcome::Claimed);
            let read = service.store().submitted_request(id).await.unwrap().unwrap();
            assert_eq!(read.status, RequestStatus::Issuing);
            if ends {
                let subject = Identity::new(Kind::Other, "x").unwrap();
                let label = "x".to_owned();
                let request =
                    TokenRequest { label, subject, operator_choice: None, grants: Vec::new(), directives: Vec::new(), expires: None };
                let attempt = service.attempt(id);
                let to_sign = ToSign { request, lifetime_seconds: None };
                let claim = Claim {
                    id: id.to_owned(),
                    submission_hash: Some("the submission".to_owned()),
                    token_id: "a-token".to_owned(),
                    operator: "alice".to_owned(),
                    to_sign,
                    approved: "{}".to_owned(),
                    voucher_id: None,
                };
                issue_token(&service, claim).await.unwrap();
                drop(attempt);
            }
            let answer = submitted_again(&service, read, "the submission").await;
            match (ends, answer) {
                (true, Ok(answer)) => assert_eq!(answer.status(), StatusCode::OK),
                (false, Err(error)) => assert_eq!(error.code(), "storage-unavailable"),
                (_, answer) => panic!("{id}: {answer:?}"),
            }
        }
    }
}
