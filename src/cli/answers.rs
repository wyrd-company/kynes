//! What the service's agent endpoints can answer. The OpenAPI definition says
//! it: `docs/specifications/http-api.openapi.yml` is compiled into the binary,
//! and an answer whose status or body it does not give for the endpoint is
//! none that Kynes gives. The service's tests hold the service to the same
//! file, so the two sides cannot differ.
//!
//! A command changes nothing on disk for an answer that is not defined, so an
//! endpoint is called only through [`Defined`], which every answer goes
//! through.

use std::sync::LazyLock;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::pickup::RequestId;
use crate::token;

static DEFINITION: LazyLock<Value> = LazyLock::new(|| {
    serde_saphyr::from_str(include_str!("../../docs/specifications/http-api.openapi.yml")).expect("the committed definition parses")
});

/// A successful answer of one agent endpoint.
pub(super) trait Defined: DeserializeOwned {
    /// The endpoint's method and path, as the definition writes them.
    const ENDPOINT: (&'static str, &'static str);

    /// Whether it can be the answer about the request `id`, as far as the
    /// definition cannot say.
    fn is_about(&self, id: &RequestId) -> bool;
}

/// Whether the endpoint answers with this status and this body.
fn is_defined((method, path): (&str, &str), status: u16, body: &Value) -> bool {
    let response = resolved(&DEFINITION["paths"][path][method]["responses"][status.to_string()]);
    let Some(schema) = response.pointer("/content/application~1json/schema").and_then(Value::as_object) else { return false };
    // Its references lead to the document's components.
    let mut schema = schema.clone();
    schema.insert("components".to_owned(), DEFINITION["components"].clone());
    let validator = jsonschema::draft202012::options().should_validate_formats(true).build(&Value::Object(schema));
    validator.expect("the committed definition's schemas compile").is_valid(body)
}

/// `value`, or what it refers to.
fn resolved(value: &'static Value) -> &'static Value {
    match value["$ref"].as_str().and_then(|reference| DEFINITION.pointer(reference.strip_prefix('#')?)) {
        Some(target) => resolved(target),
        None => value,
    }
}

/// An error of the service.
#[derive(Deserialize)]
pub(super) struct ServiceError {
    pub code: String,
    pub message: String,
    pub field: Option<String>,
}

/// What the endpoint of `T` said about the request `id` with this status and
/// body: that it did what was asked, or that it refused. `None` when the
/// endpoint cannot have said it.
pub(super) fn read<T: Defined>(id: &RequestId, status: u16, body: Value) -> Option<Result<T, ServiceError>> {
    if !is_defined(T::ENDPOINT, status, &body) {
        return None;
    }
    if (200..300).contains(&status) {
        serde_json::from_value(body).ok().filter(|answer: &T| answer.is_about(id)).map(Ok)
    } else {
        serde_json::from_value(body).ok().map(Err)
    }
}

/// What a submission answers once its request is stored.
#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) struct Receipt {
    pub id: RequestId,
    pub status: Status,
    pub created_at: String,
    pub review_url: String,
}

impl Defined for Receipt {
    const ENDPOINT: (&'static str, &'static str) = ("post", "/api/agent/requests");

    fn is_about(&self, id: &RequestId) -> bool {
        self.id == *id
    }
}

/// What a pickup answers.
#[derive(Deserialize)]
pub(super) struct Pickup {
    pub status: Status,
    /// There when the request is approved.
    pub token: Option<String>,
}

impl Defined for Pickup {
    const ENDPOINT: (&'static str, &'static str) = ("post", "/api/agent/requests/{id}/pickup");

    fn is_about(&self, _: &RequestId) -> bool {
        self.token.as_deref().is_none_or(token::has_wire_form)
    }
}

/// Where a request stands, as the service says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Status {
    Pending,
    Approved,
    Denied,
    Interrupted,
    Expired,
    Revoked,
}

impl Status {
    /// Why there is no token and never will be, or `None` when there is one or
    /// may be one later.
    pub fn why_no_token(self) -> Option<&'static str> {
        match self {
            Status::Pending | Status::Approved => None,
            Status::Denied => Some("an operator denied the request, so there is no token"),
            Status::Interrupted => Some("the service stopped while it was signing the token, so there is none: submit a new request"),
            Status::Expired => Some("the token has expired: submit a new request if it is still needed"),
            Status::Revoked => Some("the operator revoked the token"),
        }
    }
}
