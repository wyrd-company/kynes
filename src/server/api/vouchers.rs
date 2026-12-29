//! The endpoints for vouchers, and the submissions that present one.
//!
//! A voucher's text is in two places alone: the answer that creates it, and the submission that presents it. Nothing here stores it, logs it or puts it in another answer.

use std::sync::Arc;

use axum::Json;
use axum::extract::{RawQuery, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::{
    ApiError, Claim, GrantRow, Issued, JsonBody, MAX_REQUEST_ROWS, PickupHash, Segment, SubjectBody, TemplateSource, TokenEntry,
    TokenRequestBody, already_decided, deserialize, deserialize_given, entry, finish, in_utc, issue_token, no_keypair, no_request,
    parse_json, random_bytes, random_id, read_body, receipt, refused, request_entry, rfc3339, sha256, stated_expiry, store_held,
    submitted_again, templates, wants_all,
};
use crate::identity::{Identity, Kind};
use crate::server::Service;
use crate::server::auth::{Changing, Operator};
use crate::server::store::vouchers::{ApproveOutcome, CreateOutcome, Ended, PresentOutcome, VoucherRecord};
use crate::server::store::{RequestKind, RequestRecord, RequestStatus, TokenRecord};
use crate::server::terms::{End, Held, Limits, NO_LIMIT, Narrowing, OperatorChoice, Terms, TermsGrant, VOUCHER_PREFIX};
use crate::token;

/// A voucher as the HTTP interface returns it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
struct VoucherEntry {
    id: String,
    label: String,
    operator_choice: Option<OperatorChoice>,
    grants: Vec<TermsGrant>,
    directives: Vec<String>,
    lifetime_seconds: Option<i64>,
    limits: EntryLimits,
    created_at: String,
    cancelled_at: Option<String>,
    state: &'static str,
    tokens_used: i64,
    tokens: Vec<ProducedToken>,
    request_id: Option<String>,
    requested_by: Option<SubjectBody>,
}

/// A voucher's limits, with the time it can last be used whichever way that was given.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
struct EntryLimits {
    expires_at: Option<String>,
    valid_for_seconds: Option<i64>,
    max_tokens: Option<i64>,
}

/// A token that a voucher produced.
#[derive(Debug, Serialize)]
struct ProducedToken {
    id: String,
    subject: SubjectBody,
    state: &'static str,
}

fn state_at(record: &VoucherRecord, now: OffsetDateTime) -> &'static str {
    match record.usable(now.unix_timestamp()) {
        Ok(()) => "live",
        Err(Ended::Cancelled) => "cancelled",
        Err(Ended::UsedUp) => "used-up",
        Err(Ended::Expired) => "expired",
    }
}

/// The terms and limits as the voucher's operator approved them.
fn terms_of(record: &VoucherRecord) -> Result<Terms, ApiError> {
    serde_json::from_str(&record.content)
        .map_err(|error| ApiError::internal(format!("The stored voucher {} could not be read: {error}.", record.id)))
}

fn voucher_entry((record, tokens): (VoucherRecord, Vec<TokenRecord>), now: OffsetDateTime) -> Result<VoucherEntry, ApiError> {
    let Terms { label, operator_choice, grants, directives, lifetime_seconds, limits } = terms_of(&record)?;
    let requested_by = record
        .requested_by
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| ApiError::internal(format!("The requester of voucher {} could not be read.", record.id)))?;
    let produced = |token: TokenRecord| entry(token, now).map(|TokenEntry { id, subject, state, .. }| ProducedToken { id, subject, state });
    Ok(VoucherEntry {
        state: state_at(&record, now),
        id: record.id,
        label,
        operator_choice,
        grants,
        directives,
        lifetime_seconds,
        limits: EntryLimits {
            expires_at: record.expires.map(rfc3339),
            valid_for_seconds: limits.and_then(|limits| limits.valid_for_seconds),
            max_tokens: record.max_tokens,
        },
        created_at: rfc3339(record.created),
        cancelled_at: record.cancelled.map(rfc3339),
        tokens_used: record.used,
        tokens: tokens.into_iter().map(produced).collect::<Result<_, _>>()?,
        request_id: record.request_id,
        requested_by,
    })
}

fn no_voucher() -> ApiError {
    ApiError::not_found("You have no voucher with that id.")
}

/// What checking a voucher's terms and limits gives.
struct Checked {
    /// The last moment the voucher can be used.
    expires: Option<OffsetDateTime>,
    /// The authority block of a token on these terms.
    datalog: String,
}

/// Checks what a voucher of `operator` is made from at `now`, and writes its time limit as it is stored.
fn checked(terms: &mut Terms, operator: &str, now: OffsetDateTime) -> Result<Checked, ApiError> {
    let limits = terms.limits.as_mut().ok_or_else(|| ApiError::invalid("limits", NO_LIMIT))?;
    if let Some(at) = &mut limits.expires_at {
        *at = in_utc(*at).ok_or_else(|| ApiError::invalid("limits.expires-at", "the time is after the year 9999"))?;
    }
    let expires = limits.check_voucher(now)?;
    let example = Identity::new(Kind::Other, "example").expect("the identity is valid");
    let datalog = token::preview(&terms.to_request(example, now)?, operator, now).map_err(refused)?;
    Ok(Checked { expires, datalog })
}

pub(super) async fn list(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    RawQuery(query): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let all = wants_all(query.as_deref())?;
    let mut vouchers = service.store().vouchers(&operator).await?;
    let now = service.now();
    vouchers.retain(|(record, _)| all || record.usable(now.unix_timestamp()).is_ok());
    let entries = vouchers.into_iter().map(|voucher| voucher_entry(voucher, now)).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "vouchers": entries })))
}

pub(super) async fn get(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    Segment(id): Segment,
) -> Result<Response, ApiError> {
    let voucher = service.store().voucher(&operator, &id).await?.ok_or_else(no_voucher)?;
    Ok(Json(voucher_entry(voucher, service.now())?).into_response())
}

pub(super) async fn preview(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    JsonBody(mut terms): JsonBody<Terms>,
) -> Result<Json<Value>, ApiError> {
    let Checked { datalog, .. } = checked(&mut terms, &operator, service.now())?;
    Ok(Json(json!({ "datalog": datalog, "lifetime-seconds": terms.lifetime_seconds })))
}

pub(super) async fn create(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    JsonBody(terms): JsonBody<Terms>,
) -> Result<Response, ApiError> {
    let secret: [u8; 32] = random_bytes().map_err(ApiError::internal)?;
    let text = format!("{VOUCHER_PREFIX}{}", URL_SAFE_NO_PAD.encode(secret));
    let (id, secret_hash) = (random_id().map_err(ApiError::internal)?, sha256(text.as_bytes()));
    let make = {
        let operator = operator.clone();
        move |now| make_voucher(id, operator, secret_hash, terms, now)
    };
    let record = match service.store().create_voucher(&operator, service.clock(), make).await? {
        CreateOutcome::Created(record) => *record,
        CreateOutcome::NoKeypair => return Err(no_keypair()),
        CreateOutcome::Refused(refused) => return Err(refused),
    };
    let body = json!({ "voucher": voucher_entry((record, Vec::new()), service.now())?, "text": text });
    let no_store = [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))];
    Ok((StatusCode::CREATED, no_store, Json(body)).into_response())
}

fn make_voucher(
    id: String,
    operator: String,
    secret_hash: String,
    mut terms: Terms,
    now: OffsetDateTime,
) -> Result<VoucherRecord, ApiError> {
    let Checked { expires, .. } = checked(&mut terms, &operator, now)?;
    Ok(VoucherRecord {
        id,
        operator,
        secret_hash,
        content: serde_json::to_string(&terms).map_err(|error| ApiError::internal(format!("The voucher could not be stored: {error}.")))?,
        created: now.unix_timestamp(),
        expires: expires.map(OffsetDateTime::unix_timestamp),
        max_tokens: terms.limits.and_then(|limits| limits.max_tokens),
        cancelled: None,
        used: 0,
        request_id: None,
        requested_by: None,
    })
}

pub(super) fn hash_in_use() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "voucher-hash-in-use",
        "Another request or voucher has this voucher hash. Generate new voucher text and submit again.",
    )
}

pub(super) async fn approve(service: &Arc<Service>, operator: &str, id: &str, bytes: &[u8]) -> Result<Response, ApiError> {
    let terms: Terms = parse_json(bytes)?;
    let voucher_id = random_id().map_err(ApiError::internal)?;
    let signer = operator.to_owned();
    let make = move |now, hash| make_voucher(voucher_id, signer, hash, terms, now);
    // Wake the collector when the decision is stored even if the operator's connection drops.
    let task = tokio::spawn({
        let service = service.clone();
        let (operator, id) = (operator.to_owned(), id.to_owned());
        async move {
            let outcome = service.store().approve_voucher(&operator, &id, service.clock(), make).await?;
            if matches!(outcome, ApproveOutcome::Approved(_)) {
                service.progressed();
            }
            Ok(outcome)
        }
    });
    let (record, voucher) = match finish(task).await? {
        ApproveOutcome::Approved(result) => *result,
        ApproveOutcome::AlreadyDecided(record) => return Err(already_decided(record.status, record.decided_by.as_deref(), operator)),
        ApproveOutcome::NotFound => return Err(no_request()),
        ApproveOutcome::NoKeypair => return Err(no_keypair()),
        ApproveOutcome::HashInUse => return Err(hash_in_use()),
        ApproveOutcome::Refused(refused) => return Err(refused),
    };
    let body = json!({ "request": request_entry(record)?, "voucher": voucher_entry((voucher, Vec::new()), service.now())? });
    Ok((StatusCode::CREATED, Json(body)).into_response())
}

pub(super) fn picked_up(record: VoucherRecord, now: OffsetDateTime) -> Result<Value, ApiError> {
    if record.cancelled.is_some() {
        return Ok(json!({ "status": "cancelled" }));
    }
    if record.expires.is_some_and(|at| at < now.unix_timestamp()) {
        return Ok(json!({ "status": "expired" }));
    }
    let Terms { label, operator_choice, grants, directives, lifetime_seconds, limits } = terms_of(&record)?;
    let limits = EntryLimits {
        expires_at: record.expires.map(rfc3339),
        valid_for_seconds: limits.and_then(|limits| limits.valid_for_seconds),
        max_tokens: record.max_tokens,
    };
    Ok(json!({
        "status": "approved",
        "voucher": {
            "operator": record.operator, "label": label, "operator-choice": operator_choice,
            "grants": grants, "directives": directives, "lifetime-seconds": lifetime_seconds,
            "limits": limits, "tokens-used": record.used
        }
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(super) struct SubmittedVoucher {
    #[serde(rename = "kind")]
    _kind: RequestKind,
    #[serde(rename = "pickup-hash")]
    _pickup_hash: PickupHash,
    voucher_hash: String,
    requested_by: SubjectBody,
    #[serde(default, deserialize_with = "deserialize_given")]
    label: Option<String>,
    #[serde(default, deserialize_with = "deserialize_given")]
    template: Option<String>,
    #[serde(default)]
    operator_choice: Option<OperatorChoice>,
    #[serde(default)]
    grants: Vec<GrantRow>,
    #[serde(default)]
    directives: Vec<String>,
    #[serde(default)]
    lifetime_seconds: Option<i64>,
    #[serde(default)]
    limits: Option<Limits>,
}

impl SubmittedVoucher {
    pub(super) async fn proposal(self, service: &Service, now: OffsetDateTime) -> Result<(Value, String), ApiError> {
        let Self {
            _kind,
            _pickup_hash,
            voucher_hash,
            requested_by,
            label,
            template,
            operator_choice,
            grants,
            directives,
            lifetime_seconds,
            mut limits,
        } = self;
        if !super::is_hex_hash(&voucher_hash) {
            return Err(ApiError::invalid("voucher-hash", "give the SHA-256 of the voucher text as 64 lower-case hexadecimal digits"));
        }
        let kind = requested_by.kind.parse::<Kind>().map_err(|error| ApiError::invalid("requested-by.kind", error.to_string()))?;
        let requester = Identity::new(kind, &requested_by.id).map_err(|error| ApiError::invalid("requested-by.id", error.to_string()))?;
        if grants.len() > MAX_REQUEST_ROWS {
            return Err(ApiError::invalid("grants", format!("at most {MAX_REQUEST_ROWS} grants may be requested at once")));
        }
        if directives.len() > MAX_REQUEST_ROWS {
            return Err(ApiError::invalid("directives", format!("at most {MAX_REQUEST_ROWS} directives may be requested at once")));
        }
        let initial_label = match (&label, &template) {
            (Some(label), _) => label.clone(),
            (None, Some(_)) => "Voucher request".to_owned(),
            (None, None) => return Err(ApiError::invalid("label", "give a label or name a template")),
        };
        if let Some(given) = &mut limits {
            if let Some(at) = &mut given.expires_at {
                *at = in_utc(*at).ok_or_else(|| ApiError::invalid("limits.expires-at", "the time is after the year 9999"))?;
            }
            if given.expires_at.is_some() || given.valid_for_seconds.is_some() || given.max_tokens.is_some() {
                given.check_voucher(now)?;
            }
        }
        let mut terms = Terms {
            label: initial_label,
            operator_choice,
            grants: grants
                .into_iter()
                .map(|GrantRow { name, value, delegable }| TermsGrant { name, value: Some(value), delegable })
                .collect(),
            directives,
            lifetime_seconds,
            limits,
        };
        let example = Identity::new(Kind::Other, "example").expect("the identity is valid");
        token::preview(&terms.to_request(example, now)?, "kynes", now).map_err(refused)?;
        let mut source = None;
        if let Some(name) = template {
            let (owner, revision, base) = templates::named(service, &name).await?;
            let (mut merged, mut supplied) =
                base.fill(label, terms.operator_choice, terms.grants, terms.directives, terms.lifetime_seconds, false);
            if let Some(given) = terms.limits {
                let limits = merged.limits.get_or_insert(Limits { expires_at: None, valid_for_seconds: None, max_tokens: None });
                if let Some(max) = given.max_tokens {
                    limits.max_tokens = Some(max);
                    supplied.push("limits.max-tokens".to_owned());
                }
                if given.expires_at.is_some() || given.valid_for_seconds.is_some() {
                    limits.expires_at = given.expires_at;
                    limits.valid_for_seconds = given.valid_for_seconds;
                    supplied.push(if given.expires_at.is_some() { "limits.expires-at" } else { "limits.valid-for-seconds" }.to_owned());
                }
            }
            terms = merged;
            source = Some(TemplateSource { name, owner, revision, supplied });
        }
        let mut proposed = json!(terms);
        proposed["requested-by"] = json!({ "kind": requester.kind().as_str(), "id": requester.id() });
        if let Some(source) = source {
            proposed["template"] = json!(source);
        }
        Ok((proposed, voucher_hash))
    }
}

/// What cancelling a voucher takes. An empty body is one without fields.
#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
struct Cancel {
    revoke_tokens: bool,
}

pub(super) async fn cancel(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
    request: Request,
) -> Result<Response, ApiError> {
    let body = read_body(request, &()).await?;
    let Cancel { revoke_tokens } = if body.is_empty() { Cancel::default() } else { parse_json(&body)? };
    if !service.store().cancel_voucher(&operator, &id, revoke_tokens, service.clock()).await? {
        return Err(no_voucher());
    }
    // A signed token that is held because it could not be stored is discarded now, and its request denied. If the database refuses that, it stays held, and is discarded when someone tries to store it again.
    for request in service.unstored_of_voucher(&id) {
        if let Some((unstored, attempt)) = service.take_unstored(&request, |_| true) {
            let _ = store_held(attempt, unstored).await;
        }
    }
    // Read only now, because discarding a token takes its use back.
    let voucher = service.store().voucher(&operator, &id).await?.ok_or_else(no_voucher)?;
    Ok(Json(voucher_entry(voucher, service.now())?).into_response())
}

/// A submission that presents a voucher. The voucher states the terms, so this holds what narrows them, and a field that is there says so even when it holds nothing.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Presentation {
    #[serde(rename = "kind")]
    _kind: RequestKind,
    #[serde(rename = "pickup-hash")]
    _pickup_hash: PickupHash,
    voucher: String,
    subject: SubjectBody,
    #[serde(default, deserialize_with = "given")]
    operator_choice: Option<Option<OperatorChoice>>,
    #[serde(default, deserialize_with = "given")]
    grants: Option<Vec<GrantRow>>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    expires_at: Option<OffsetDateTime>,
    #[serde(default)]
    lifetime_seconds: Option<i64>,
    #[serde(default)]
    directives: Vec<String>,
    #[serde(default, rename = "label", deserialize_with = "stated_by_the_voucher")]
    _label: (),
    #[serde(default, rename = "template", deserialize_with = "stated_by_the_voucher")]
    _template: (),
}

/// Reads a field that is there, so that a null is told from a field that is not.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

fn stated_by_the_voucher<'de, D: Deserializer<'de>>(_: D) -> Result<(), D::Error> {
    Err(serde::de::Error::custom("the voucher states this for every token it produces: leave it out"))
}

impl Presentation {
    /// The token request that this comes to on a voucher's `terms` when it is presented at `now`.
    fn narrow(self, terms: &Terms, now: OffsetDateTime) -> Result<TokenRequestBody, ApiError> {
        if self.grants.as_ref().is_some_and(|grants| grants.len() > MAX_REQUEST_ROWS) {
            return Err(ApiError::invalid("grants", format!("at most {MAX_REQUEST_ROWS} grants may be requested at once")));
        }
        if !self.directives.is_empty() {
            return Err(ApiError::invalid(
                "directives",
                "every directive of the token's first block is its operator's own word, so the voucher alone states them: bind another holder with your own when you delegate",
            ));
        }
        let expires_at = stated_expiry(self.expires_at, self.lifetime_seconds)?;
        let held = (self.grants.is_some() || self.operator_choice.is_some()).then(|| Held {
            operator_choice: self.operator_choice.flatten(),
            grants: self
                .grants
                .into_iter()
                .flatten()
                .map(|GrantRow { name, value, delegable }| TermsGrant { name, value: Some(value), delegable })
                .collect(),
        });
        let end = expires_at.map(End::At).or(self.lifetime_seconds.map(End::After));
        let Terms { label, operator_choice, grants, directives, lifetime_seconds, .. } = terms.narrow(Narrowing { held, end }, now)?;
        let grant = |(index, TermsGrant { name, value, delegable }): (usize, TermsGrant)| match value {
            Some(value) => Ok(GrantRow { name, value, delegable }),
            None => Err(ApiError::invalid(format!("grants[{index}].value"), "the value is left blank")),
        };
        Ok(TokenRequestBody {
            label,
            subject: self.subject,
            operator_choice,
            grants: grants.into_iter().enumerate().map(grant).collect::<Result<_, _>>()?,
            directives,
            expires_at,
            lifetime_seconds,
        })
    }
}

/// The answer to whoever presents a voucher that cannot be used.
fn unusable(code: &'static str, why: &str) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        code,
        format!("{why} Ask an operator for another voucher, or submit the request without one for an operator to review."),
    )
}

impl From<Ended> for ApiError {
    fn from(ended: Ended) -> ApiError {
        match ended {
            Ended::Cancelled => unusable("voucher-cancelled", "The voucher's operator has cancelled it."),
            Ended::UsedUp => unusable("voucher-used-up", "The voucher has produced every token it may."),
            Ended::Expired => unusable("voucher-expired", "The time in which the voucher could be used is over."),
        }
    }
}

/// Submits the request in `body`, which presents a voucher: signs its token at once, or refuses it and stores nothing.
pub(super) async fn submit(
    service: &Arc<Service>,
    client: String,
    pickup_hash: PickupHash,
    submission_hash: String,
    body: &[u8],
) -> Result<Response, ApiError> {
    let presentation: Presentation = deserialize(body)?;
    // In a task of its own, as an approval is, so that a dropped connection cannot strand a use of the voucher.
    let task = tokio::spawn({
        let (service, submission_hash) = (service.clone(), submission_hash.clone());
        async move {
            let id = pickup_hash.request_id().to_owned();
            let _attempt = service.attempt(&id);
            let secret_hash = sha256(presentation.voucher.as_bytes());
            let claim = move |voucher: &VoucherRecord, now| claim(presentation, voucher, now, client, pickup_hash, submission_hash);
            match service.store().present_voucher(&id, secret_hash, service.clock(), claim).await? {
                PresentOutcome::Claimed(claim) => {
                    let operator = claim.operator.clone();
                    let issued = issue_token(&service, claim).await;
                    issued.map(Presented::Decided).map_err(|error| key_missing(error, &operator))
                }
                PresentOutcome::Known(known) => Ok(Presented::Known(known)),
                PresentOutcome::Ended(ended) => Err(ended.into()),
                PresentOutcome::NoVoucher => {
                    Err(unusable("voucher-unknown", "There is no such voucher: check that you have its whole text."))
                }
                PresentOutcome::Refused(refused) => Err(refused),
            }
        }
    });
    match finish(task).await? {
        Presented::Decided(Issued::Stored(record, _) | Issued::VoucherCancelled(record)) => {
            Ok(receipt(service, StatusCode::CREATED, &record))
        }
        // Another copy of the same submission, or another one with its pickup hash, was stored first.
        Presented::Known(known) => submitted_again(service, *known, &submission_hash).await,
    }
}

/// The request that `presentation` comes to with `voucher` at `now`, as it is stored when the voucher approves it, and what it takes to sign its token.
fn claim(
    presentation: Presentation,
    voucher: &VoucherRecord,
    now: OffsetDateTime,
    client: String,
    pickup_hash: PickupHash,
    submission_hash: String,
) -> Result<(RequestRecord, Claim), ApiError> {
    let terms = terms_of(voucher)?;
    let content = presentation.narrow(&terms, now)?;
    let mut to_sign = content.to_sign()?;
    // A fixed expiry was held against the voucher's lifetime at `now`. The token is signed at another moment, which is an earlier one when the clock is set back, so the lifetime bounds it there as well.
    to_sign.lifetime_seconds = to_sign.lifetime_seconds.or(terms.lifetime_seconds);
    token::preview(&to_sign.at(now)?, &voucher.operator, now).map_err(refused)?;
    let approved =
        serde_json::to_string(&content).map_err(|error| ApiError::internal(format!("The request could not be stored: {error}.")))?;
    let claim = Claim {
        id: pickup_hash.request_id().to_owned(),
        submission_hash: Some(submission_hash.clone()),
        token_id: random_id().map_err(ApiError::internal)?,
        operator: voucher.operator.clone(),
        to_sign,
        approved: approved.clone(),
        voucher_id: Some(voucher.id.clone()),
    };
    let record = RequestRecord {
        id: claim.id.clone(),
        kind: RequestKind::Token,
        status: RequestStatus::Issuing,
        client: Some(client),
        request: approved.clone(),
        pickup_hash: Some(pickup_hash.0),
        submission_hash: Some(submission_hash),
        created: now.unix_timestamp(),
        decided_by: Some(voucher.operator.clone()),
        decided_at: Some(now.unix_timestamp()),
        token_id: None,
        final_request: Some(approved),
        presented_voucher_id: Some(voucher.id.clone()),
        voucher_hash: None,
        voucher_id: None,
    };
    Ok((record, claim))
}

/// What came of presenting a voucher.
enum Presented {
    Decided(Issued),
    /// The id is taken, by this request.
    Known(Box<RequestRecord>),
}

/// The error of an attempt to sign with the key of a voucher's `operator`. The agent can do nothing about a missing key, so to the agent it is a failure of the key store.
fn key_missing(error: ApiError, operator: &str) -> ApiError {
    if error.code() == "no-keypair" { ApiError::custody(format!("the key store holds no private key of {operator}")) } else { error }
}
