//! Client trust: the enrollment of a key by whoever holds it, and the operators' decisions about keys and certificate authorities.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{ApiError, JsonBody, Segment, deserialize_given, finish, parse_json, random_id, rfc3339};
use crate::agent_auth::{CLIENT_NAME_RULE, PublicKeyLine, is_client_name};
use crate::server::Service;
use crate::server::auth::authorities::Refreshed;
use crate::server::auth::clients::Signer;
use crate::server::auth::{Changing, Operator};
use crate::server::store::clients::{CaRecord, EnrollOutcome, KeyOutcome, KeyRecord, KeyStatus};

/// How many keys may wait for an operator's decision at once.
const MOST_PENDING: i64 = 256;

/// The longest label of a certificate authority, in characters.
const MAX_LABEL: usize = 200;

/// The body of an action that takes nothing: `{}`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Nothing {}

fn conflict(code: &'static str, message: &str) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, code, message)
}

/// Reads a client's name in the field `label`.
fn client_name(label: String) -> Result<String, ApiError> {
    if is_client_name(&label) { Ok(label) } else { Err(ApiError::invalid("label", CLIENT_NAME_RULE)) }
}

/// Makes a change of trust in a task of its own, so that a dropped connection cannot keep whoever waits from hearing of it.
async fn change<T: Send + 'static>(
    service: &Arc<Service>,
    work: impl Future<Output = Result<T, ApiError>> + Send + 'static,
) -> Result<T, ApiError> {
    let service = service.clone();
    finish(tokio::spawn(async move {
        let changed = work.await;
        service.progressed();
        changed
    }))
    .await
}

// Enrollment.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnrollBody {
    #[serde(default, deserialize_with = "deserialize_given")]
    label: Option<String>,
}

/// What an enrolling client learns about its key.
fn enrollment_body(key: &KeyRecord) -> Json<Value> {
    Json(json!({ "id": key.id, "fingerprint": key.fingerprint, "status": key.status, "label": key.label }))
}

fn revoked() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "client-revoked", "An operator revoked this key for good. Enroll another key.")
}

/// The stored entry of the key that signed the call. One that is revoked, or a call with a query, is refused.
async fn entry_of(service: &Service, signer: &Signer, query: Option<String>) -> Result<Option<KeyRecord>, ApiError> {
    let key = service.store().client_trust(&signer.fingerprint, None).await?.key;
    if key.as_ref().is_some_and(|key| key.status == KeyStatus::Revoked) {
        return Err(revoked());
    }
    if query.is_some() {
        return Err(ApiError::bad_request("Enrollment takes no query: the key that signs is the one it is about."));
    }
    Ok(key)
}

pub(super) async fn enrollment(
    State(service): State<Arc<Service>>,
    Extension(signer): Extension<Signer>,
    RawQuery(query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let key = entry_of(&service, &signer, query).await?;
    let key = key.ok_or_else(|| ApiError::not_found("This key is not enrolled, or an operator rejected it."))?;
    Ok(enrollment_body(&key))
}

pub(super) async fn enroll(
    State(service): State<Arc<Service>>,
    Extension(signer): Extension<Signer>,
    RawQuery(query): RawQuery,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    entry_of(&service, &signer, query).await?;
    let EnrollBody { label } = parse_json(&bytes)?;
    let label = label.map(client_name).transpose()?;
    let PublicKeyLine { text, fingerprint } = PublicKeyLine::of(signer.key.signing_key());
    let record = KeyRecord {
        id: random_id().map_err(ApiError::internal)?,
        public_key: text,
        fingerprint,
        status: KeyStatus::Pending,
        label,
        created_at: service.now().unix_timestamp(),
        approved_by: None,
        approved_at: None,
        revoked_by: None,
        revoked_at: None,
    };
    match service.store().enroll_client_key(record, MOST_PENDING).await? {
        EnrollOutcome::Added(key) => Ok((StatusCode::CREATED, enrollment_body(&key)).into_response()),
        // It may have been revoked since it was looked up.
        EnrollOutcome::Known(key) if key.status == KeyStatus::Revoked => Err(revoked()),
        EnrollOutcome::Known(key) => Ok(enrollment_body(&key).into_response()),
        EnrollOutcome::Full => Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "enrollment-full",
            "Too many keys are waiting for an operator's decision. Ask an operator to approve or reject some of them.",
        )),
    }
}

// Certificate authorities.

/// A certificate authority as the HTTP interface returns it.
#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) struct CaEntry {
    id: String,
    label: String,
    source: &'static str,
    url: Option<String>,
    public_key: String,
    fingerprint: String,
    allowed_principals: Option<Vec<String>>,
    last_fetched_at: Option<String>,
    created_by: String,
    created_at: String,
}

impl From<CaRecord> for CaEntry {
    fn from(ca: CaRecord) -> CaEntry {
        CaEntry {
            id: ca.id,
            label: ca.label,
            source: if ca.url.is_some() { "url" } else { "pasted" },
            url: ca.url,
            public_key: ca.public_key,
            fingerprint: ca.fingerprint,
            allowed_principals: ca.allowed_principals,
            last_fetched_at: ca.last_fetched_at.map(rfc3339),
            created_by: ca.created_by,
            created_at: rfc3339(ca.created_at),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(super) struct CaBody {
    label: String,
    #[serde(default, deserialize_with = "deserialize_given")]
    public_key: Option<String>,
    #[serde(default, deserialize_with = "deserialize_given")]
    url: Option<String>,
    #[serde(default, deserialize_with = "deserialize_given")]
    allowed_principals: Option<Vec<String>>,
}

fn no_ca() -> ApiError {
    ApiError::not_found("There is no client CA with that id.")
}

fn ca_exists() -> ApiError {
    conflict("client-ca-exists", "Another client CA has this public key or this URL.")
}

fn fetch_failed(reason: String) -> ApiError {
    ApiError::server_error(
        StatusCode::BAD_GATEWAY,
        "client-ca-fetch-failed",
        "The public key of the client CA could not be fetched from its URL. Check that the URL answers with one OpenSSH public key over HTTPS, \
         with a certificate that this service's system trusts, or check the service logs.",
        reason,
    )
}

fn check_principals(principals: &[String]) -> Result<(), ApiError> {
    if principals.is_empty() {
        return Err(ApiError::invalid("allowed-principals", "name at least one principal, or leave the field out to allow any"));
    }
    for (index, principal) in principals.iter().enumerate() {
        let field = || format!("allowed-principals[{index}]");
        if !is_client_name(principal) {
            return Err(ApiError::invalid(field(), CLIENT_NAME_RULE));
        }
        if principals[..index].contains(principal) {
            return Err(ApiError::invalid(field(), "this principal is listed twice"));
        }
    }
    Ok(())
}

pub(super) async fn list_cas(State(service): State<Arc<Service>>, Operator(_): Operator) -> Result<Json<Value>, ApiError> {
    let cas: Vec<CaEntry> = service.store().client_cas().await?.into_iter().map(CaEntry::from).collect();
    Ok(Json(json!({ "client-cas": cas })))
}

pub(super) async fn add_ca(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    JsonBody(body): JsonBody<CaBody>,
) -> Result<Response, ApiError> {
    let CaBody { label, public_key, url, allowed_principals } = body;
    let label = label.trim().to_owned();
    if !(1..=MAX_LABEL).contains(&label.chars().count()) {
        return Err(ApiError::invalid("label", format!("a label is 1 to {MAX_LABEL} characters long")));
    }
    if let Some(principals) = &allowed_principals {
        check_principals(principals)?;
    }
    let (key, url) = match (public_key, url) {
        (Some(line), None) => (PublicKeyLine::parse(&line).map_err(|reason| ApiError::invalid("public-key", reason))?, None),
        (None, Some(url)) => {
            let authorities = service.clients().authorities();
            let url = authorities.check_url(&url).map_err(|reason| ApiError::invalid("url", reason))?;
            if service.store().is_client_ca_url(url.as_str()).await? {
                return Err(ca_exists());
            }
            (authorities.fetch(&url).await.map_err(fetch_failed)?, Some(url.to_string()))
        }
        (Some(_), Some(_)) => return Err(ApiError::invalid("url", "give either public-key or url, not both")),
        (None, None) => return Err(ApiError::invalid("public-key", "give the CA's public-key, or the url it is fetched from")),
    };
    let now = service.now().unix_timestamp();
    let record = CaRecord {
        id: random_id().map_err(ApiError::internal)?,
        label,
        last_fetched_at: url.is_some().then_some(now),
        url,
        public_key: key.text,
        fingerprint: key.fingerprint,
        allowed_principals,
        created_by: operator,
        created_at: now,
    };
    if !service.store().add_client_ca(record.clone()).await? {
        return Err(ca_exists());
    }
    Ok((StatusCode::CREATED, Json(CaEntry::from(record))).into_response())
}

pub(super) async fn refresh_ca(
    State(service): State<Arc<Service>>,
    Changing(_): Changing,
    Segment(id): Segment,
    JsonBody(Nothing {}): JsonBody<Nothing>,
) -> Result<Json<CaEntry>, ApiError> {
    let ca = service.store().client_ca(&id).await?.ok_or_else(no_ca)?;
    let Some(url) = ca.url else {
        return Err(conflict("client-ca-not-refreshable", "This client CA was pasted, so there is no URL to fetch its public key from."));
    };
    let url = url.parse().map_err(|error| ApiError::internal(format!("The URL of the client CA {id} could not be read: {error}.")))?;
    match service.clients().authorities().refresh(&service, &id, url).await {
        Refreshed::Done(ca) => Ok(Json(ca.into())),
        Refreshed::Failed(reason) => Err(fetch_failed(reason)),
        Refreshed::KeyInUse => Err(ca_exists()),
        Refreshed::NotFound => Err(no_ca()),
        Refreshed::Storage(detail) => Err(crate::server::store::StoreError(detail).into()),
    }
}

pub(super) async fn remove_ca(
    State(service): State<Arc<Service>>,
    Changing(_): Changing,
    Segment(id): Segment,
    JsonBody(Nothing {}): JsonBody<Nothing>,
) -> Result<StatusCode, ApiError> {
    let store = service.store().clone();
    let removed = change(&service, async move { Ok(store.delete_client_ca(&id).await?) }).await?;
    if removed { Ok(StatusCode::NO_CONTENT) } else { Err(no_ca()) }
}

// Individual keys.

/// An individual key as the HTTP interface returns it.
#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) struct KeyEntry {
    id: String,
    public_key: String,
    fingerprint: String,
    status: KeyStatus,
    label: Option<String>,
    created_at: String,
    approved_by: Option<String>,
    approved_at: Option<String>,
    revoked_by: Option<String>,
    revoked_at: Option<String>,
}

impl From<KeyRecord> for KeyEntry {
    fn from(key: KeyRecord) -> KeyEntry {
        KeyEntry {
            id: key.id,
            public_key: key.public_key,
            fingerprint: key.fingerprint,
            status: key.status,
            label: key.label,
            created_at: rfc3339(key.created_at),
            approved_by: key.approved_by,
            approved_at: key.approved_at.map(rfc3339),
            revoked_by: key.revoked_by,
            revoked_at: key.revoked_at.map(rfc3339),
        }
    }
}

/// The body of an approval. The label is checked with the field's name, also when it is missing.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApproveBody {
    label: String,
}

/// The key that a decision left, or why the decision could not be made.
fn decided(outcome: KeyOutcome) -> Result<KeyRecord, ApiError> {
    match outcome {
        KeyOutcome::Done(key) => Ok(key),
        KeyOutcome::NotFound => Err(ApiError::not_found("There is no client key with that id.")),
        KeyOutcome::WrongState(status) => Err(conflict(
            "client-key-state",
            match status {
                KeyStatus::Pending => "This key is not approved yet, so it can only be approved or rejected.",
                KeyStatus::Approved => "This key is approved already, so it can only be revoked.",
                KeyStatus::Revoked => "This key was revoked for good.",
            },
        )),
    }
}

pub(super) async fn list_keys(State(service): State<Arc<Service>>, Operator(_): Operator) -> Result<Json<Value>, ApiError> {
    let keys: Vec<KeyEntry> = service.store().client_keys().await?.into_iter().map(KeyEntry::from).collect();
    Ok(Json(json!({ "client-keys": keys })))
}

pub(super) async fn approve_key(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
    JsonBody(ApproveBody { label }): JsonBody<ApproveBody>,
) -> Result<Json<KeyEntry>, ApiError> {
    let label = client_name(label)?;
    let (store, now) = (service.store().clone(), service.now().unix_timestamp());
    let outcome = change(&service, async move { Ok(store.approve_client_key(&id, &label, &operator, now).await?) }).await?;
    Ok(Json(decided(outcome)?.into()))
}

pub(super) async fn reject_key(
    State(service): State<Arc<Service>>,
    Changing(_): Changing,
    Segment(id): Segment,
    JsonBody(Nothing {}): JsonBody<Nothing>,
) -> Result<StatusCode, ApiError> {
    decided(service.store().reject_client_key(&id).await?)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn revoke_key(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
    JsonBody(Nothing {}): JsonBody<Nothing>,
) -> Result<Json<KeyEntry>, ApiError> {
    let (store, now) = (service.store().clone(), service.now().unix_timestamp());
    let outcome = change(&service, async move { Ok(store.revoke_client_key(&id, &operator, now).await?) }).await?;
    Ok(Json(decided(outcome)?.into()))
}
