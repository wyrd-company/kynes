//! What the service's agent endpoints can answer. The OpenAPI definition says
//! it: `docs/specifications/http-api.openapi.yml` is compiled into the binary,
//! and an answer whose status or body it does not give for the endpoint is
//! none that Kynes gives. The service's tests hold the service to the same
//! file.
//!
//! The service and the command line are released apart, so a later service may
//! have added a field. One that this definition does not have is ignored, at
//! any depth, and every one that it has is checked.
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
    fn is_about(&self, _id: Option<&RequestId>) -> bool {
        true
    }
}

/// The part of `body` that the endpoint is defined to answer with this
/// status, exactly as it was sent, or `None` when it does not answer so.
fn defined((method, path): (&str, &str), status: u16, body: Value) -> Option<Value> {
    let response = resolved(&DEFINITION["paths"][path][method]["responses"][status.to_string()]);
    let schema = response.pointer("/content/application~1json/schema")?;
    let body = known(&[schema], body);
    // Its references lead to the document's components.
    let mut schema = schema.as_object()?.clone();
    schema.insert("components".to_owned(), DEFINITION["components"].clone());
    let validator = jsonschema::draft202012::options().should_validate_formats(true).build(&Value::Object(schema));
    validator.expect("the committed definition's schemas compile").is_valid(&body).then_some(body)
}

/// `value` without the fields that none of `schemas` has a place for. A field
/// that one alternative has and another does not is known, so an answer that
/// mixes them is still checked with it.
fn known(schemas: &[&'static Value], value: Value) -> Value {
    let parts: Vec<&'static Value> = schemas.iter().flat_map(|schema| parts(schema)).collect();
    match value {
        Value::Object(fields) if parts.iter().any(|part| part.get("properties").is_some()) => {
            let fields = fields.into_iter().filter_map(|(name, field)| {
                let schemas: Vec<&'static Value> = parts.iter().filter_map(|part| part["properties"].get(&name)).collect();
                (!schemas.is_empty()).then(|| (name, known(&schemas, field)))
            });
            Value::Object(fields.collect())
        }
        Value::Array(items) => {
            let schemas: Vec<&'static Value> = parts.iter().filter_map(|part| part.get("items")).collect();
            Value::Array(items.into_iter().map(|item| known(&schemas, item)).collect())
        }
        other => other,
    }
}

/// The schemas that `schema` consists of or offers to choose from, itself
/// among them.
fn parts(schema: &'static Value) -> Vec<&'static Value> {
    let schema = resolved(schema);
    let inner = ["allOf", "oneOf", "anyOf"].into_iter().filter_map(|keyword| schema[keyword].as_array()).flatten();
    [schema].into_iter().chain(inner.flat_map(parts)).collect()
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
pub(super) fn read<T: Defined>(id: Option<&RequestId>, status: u16, body: Value) -> Option<Result<T, ServiceError>> {
    let body = defined(T::ENDPOINT, status, body)?;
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

    fn is_about(&self, id: Option<&RequestId>) -> bool {
        id == Some(&self.id)
    }
}

/// What a pickup answers.
#[derive(Deserialize)]
pub(super) struct Pickup {
    pub status: Status,
    /// There when the request is approved.
    pub token: Option<String>,
    pub template: Option<Value>,
}

impl Pickup {
    /// An approved result must match the kind kept with the submission.
    pub fn matches_kind(&self, template: bool) -> bool {
        match self.status {
            Status::Approved => self.token.is_none() == template,
            Status::Interrupted | Status::Expired | Status::Revoked => !template,
            _ => true,
        }
    }
}

impl Defined for Pickup {
    const ENDPOINT: (&'static str, &'static str) = ("post", "/api/agent/requests/{id}/pickup");

    fn is_about(&self, _: Option<&RequestId>) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The agent endpoints answer flat objects so far. This one has objects, lists and alternatives in its answer.
    const NESTED: (&str, &str) = ("get", "/api/tokens/{id}");

    fn entry() -> Value {
        json!({
            "id": "0123456789abcdef0123456789abcdef",
            "label": "Kynes release night",
            "subject": { "kind": "t3-thread", "id": "lead" },
            "operator-choice": { "delegable": true },
            "grants": [
                { "name": "merge", "value": "wyrd-company/kynes", "delegable": true },
                { "name": "release", "value": "wyrd-company/kynes", "delegable": false },
            ],
            "directives": ["Do not merge until CI is green"],
            "issued-at": "2026-12-26T08:00:00Z",
            "expires-at": null,
            "lifetime-seconds": null,
            "revoked-at": null,
            "state": "live",
            "token": "kynes.alice.AAAA",
            "voucher-id": null,
        })
    }

    #[test]
    fn the_templates_endpoint_answers_with_team_entries_and_checks_each_known_field() {
        let endpoint = ("get", "/api/agent/templates");
        let entry = json!({
            "id": "0123456789abcdef0123456789abcdef",
            "name": "release",
            "label": "Release",
            "revision": 2,
            "operator-choice": null,
            "grants": [{ "name": "merge", "value": null, "delegable": false }],
            "directives": [],
            "lifetime-seconds": null,
            "limits": { "max-tokens": 5 },
        });
        let mut newer = entry.clone();
        newer["new-field"] = json!(true);
        newer["grants"][0]["new-field"] = json!(true);
        assert_eq!(defined(endpoint, 200, json!([newer])), Some(json!([entry])));
        assert_eq!(defined(endpoint, 200, json!([])), Some(json!([])));
        for wrong in [json!([{ "name": "release" }]), json!({ "templates": [entry] }), json!(null)] {
            assert_eq!(defined(endpoint, 200, wrong), None);
        }
        assert_eq!(defined(endpoint, 201, json!([entry])), None);
        let mut without_grants = entry.clone();
        without_grants.as_object_mut().unwrap().remove("grants");
        assert_eq!(defined(endpoint, 200, json!([without_grants])), None);
        let mut bad_grant = entry;
        bad_grant["grants"][0]["value"] = json!(5);
        assert_eq!(defined(endpoint, 200, json!([bad_grant])), None);
    }

    #[test]
    fn a_field_that_the_definition_does_not_have_is_ignored_at_any_depth_and_the_rest_is_as_it_was_sent() {
        assert_eq!(defined(NESTED, 200, entry()), Some(entry()));
        for place in ["", "/subject", "/operator-choice", "/grants/0", "/grants/1"] {
            for added in [json!("x"), json!(null), json!({ "id": 5, "more": [{ "name": 5 }] })] {
                let mut answer = entry();
                answer.pointer_mut(place).unwrap()["a-later-field"] = added;
                assert_eq!(defined(NESTED, 200, answer), Some(entry()), "{place}");
            }
        }
    }

    #[test]
    fn a_field_that_the_definition_has_is_checked_at_any_depth_also_beside_one_it_does_not_have() {
        for (place, field, wrong) in [
            ("", "state", json!("used-up")),
            ("", "issued-at", json!("today")),
            ("", "directives", json!([5])),
            ("/subject", "kind", json!("robot")),
            ("/subject", "id", json!("")),
            ("/operator-choice", "delegable", json!("yes")),
            ("/grants/1", "name", json!("operator")),
            ("/grants/1", "value", json!(5)),
        ] {
            for added in [false, true] {
                let mut answer = entry();
                let object = answer.pointer_mut(place).unwrap();
                if added {
                    object["a-later-field"] = json!("x");
                }
                let mut without = answer.clone();
                answer.pointer_mut(place).unwrap()[field] = wrong.clone();
                assert_eq!(defined(NESTED, 200, answer), None, "{place}/{field} {wrong}");
                without.pointer_mut(place).unwrap().as_object_mut().unwrap().remove(field);
                assert_eq!(defined(NESTED, 200, without), None, "{place} without {field}");
            }
        }
    }

    #[test]
    fn a_field_of_another_alternative_is_known() {
        let answer = json!({ "status": "denied", "token": "kynes.alice.AAAA" });
        assert_eq!(defined(Pickup::ENDPOINT, 200, answer.clone()), None, "a denial has no token");
        // Where no alternative has it, it is as any other.
        let mut receipt = json!({
            "id": "0123456789abcdef0123456789abcdef",
            "status": "denied",
            "created-at": "2026-12-26T08:00:00Z",
            "review-url": "https://kynes.example.com/requests/0123456789abcdef0123456789abcdef",
        });
        let sent = receipt.clone();
        receipt["token"] = answer["token"].clone();
        assert_eq!(defined(Receipt::ENDPOINT, 200, receipt), Some(sent));
    }
}
