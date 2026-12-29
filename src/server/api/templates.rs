//! The endpoints for templates.
//!
//! Another operator's personal template is answered as one that does not exist. The body of a request is checked before the template is looked up, so what is wrong with it is answered the same for both.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::{
    ApiError, BodyWithTerms, NoInput, OwnFields, PickupHash, Segment, SubjectBody, already_decided, check_request_rows, finish, no_request,
    parse_json, random_id, request_entry, rfc3339,
};
use crate::identity::{Identity, IdentityError, Kind};
use crate::server::Service;
use crate::server::auth::{Changing, Operator};
use crate::server::store::templates::{
    NewRevision, ProposalOutcome, ProposalTarget, ReviseOutcome, RevisionRecord, TemplateApproval, TemplateDestination, TemplateRecord,
};
use crate::server::store::{AddOutcome, RequestKind, RequestRecord};
use crate::server::terms::Terms;
use crate::token;

/// Who a template is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Scope {
    Personal,
    #[default]
    Team,
}

/// What creating a template takes beside its terms.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewTemplateFields {
    scope: Scope,
    name: String,
}

impl OwnFields for NewTemplateFields {
    const NAMES: &'static [&'static str] = &["scope", "name"];
}

/// What adding a revision takes beside its terms.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewRevisionFields {
    replaces: i64,
}

impl OwnFields for NewRevisionFields {
    const NAMES: &'static [&'static str] = &["replaces"];
}

/// A revision as the HTTP interface returns it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
struct RevisionEntry {
    revision: i64,
    #[serde(flatten)]
    terms: Terms,
    revised_by: String,
    revised_at: String,
    request_id: Option<String>,
}

/// A template with its current revision, as the HTTP interface returns it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) struct TemplateEntry {
    id: String,
    scope: Scope,
    name: String,
    #[serde(flatten)]
    current: RevisionEntry,
}

fn revision_entry(id: &str, record: RevisionRecord) -> Result<RevisionEntry, ApiError> {
    let terms = serde_json::from_str(&record.content)
        .map_err(|error| ApiError::internal(format!("Revision {} of template {id} could not be read: {error}.", record.number)))?;
    Ok(RevisionEntry {
        revision: record.number,
        terms,
        revised_by: record.author,
        revised_at: rfc3339(record.created),
        request_id: record.request_id,
    })
}

pub(super) fn template_entry(record: TemplateRecord) -> Result<TemplateEntry, ApiError> {
    let scope = if record.owner.is_some() { Scope::Personal } else { Scope::Team };
    Ok(TemplateEntry { current: revision_entry(&record.id, record.current)?, id: record.id, scope, name: record.name })
}

fn no_template() -> ApiError {
    ApiError::not_found("There is no template with that id.")
}

/// The terms as they are stored, once they conform.
fn checked(terms: &Terms, now: OffsetDateTime) -> Result<String, ApiError> {
    terms.check_template(now)?;
    serde_json::to_string(terms).map_err(|error| ApiError::internal(format!("The template could not be stored: {error}.")))
}

fn check_name(name: &str) -> Result<(), ApiError> {
    if !token::is_grant_name(name) {
        return Err(ApiError::invalid(
            "name",
            "a template name is lower-case letters, digits and hyphens, and does not start with a hyphen",
        ));
    }
    Ok(())
}

fn name_in_use() -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "template-name-in-use", "A template already has that name in this scope. Choose another name.")
}

fn revision_changed(replaces: i64, current: RevisionRecord) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "template-changed",
        format!(
            "Revision {replaces} is not the current one: {} saved revision {}. Read it before you save yours.",
            current.author, current.number
        ),
    )
}

fn new_template(
    operator: &str,
    scope: Scope,
    name: String,
    content: String,
    created: i64,
    request_id: Option<String>,
) -> Result<TemplateRecord, ApiError> {
    check_name(&name)?;
    Ok(TemplateRecord {
        id: random_id().map_err(ApiError::internal)?,
        owner: (scope == Scope::Personal).then(|| operator.to_owned()),
        name,
        current: RevisionRecord { number: 1, content, author: operator.to_owned(), created, request_id },
    })
}

/// What a new proposal says beside its terms and who asked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeNew {
    name: String,
    #[serde(default)]
    scope: Scope,
}

impl OwnFields for ProposeNew {
    const NAMES: &'static [&'static str] = &["name", "scope"];
}

/// Which team template and revision an agent read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposeRevision {
    revises: String,
    replaces: i64,
}

impl OwnFields for ProposeRevision {
    const NAMES: &'static [&'static str] = &["revises", "replaces"];
}

/// Reads and validates a proposal, leaving target state for the transaction that stores it.
pub(super) fn proposal(bytes: &[u8], now: OffsetDateTime) -> Result<(Value, ProposalTarget), ApiError> {
    let mut fields: serde_json::Map<String, Value> = parse_json(bytes)?;
    #[derive(Deserialize)]
    #[serde(rename_all = "kebab-case")]
    struct Submission {
        #[serde(rename = "kind")]
        _kind: RequestKind,
        #[serde(rename = "pickup-hash")]
        _pickup_hash: PickupHash,
        requested_by: SubjectBody,
    }
    let Submission { requested_by, .. } = parse_json(bytes)?;
    let kind: Kind = requested_by.kind.parse().map_err(|error: IdentityError| ApiError::invalid("requested-by.kind", error.to_string()))?;
    Identity::new(kind, requested_by.id.clone()).map_err(|error: IdentityError| ApiError::invalid("requested-by.id", error.to_string()))?;
    for field in ["kind", "pickup-hash", "requested-by"] {
        fields.remove(field);
    }
    let (destination, terms, target) = if fields.contains_key("revises") || fields.contains_key("replaces") {
        let BodyWithTerms { own: ProposeRevision { revises, replaces }, terms } = BodyWithTerms::from_fields(fields)?;
        let destination = json!({ "revises": revises, "replaces": replaces });
        (destination, terms, ProposalTarget::Revision { id: revises, replaces })
    } else {
        let BodyWithTerms { own: ProposeNew { name, scope }, terms } = BodyWithTerms::from_fields(fields)?;
        check_name(&name)?;
        let destination = json!({ "name": name, "scope": scope });
        let target = match scope {
            Scope::Team => ProposalTarget::NewTeam(name),
            Scope::Personal => ProposalTarget::NewPersonal,
        };
        (destination, terms, target)
    };
    check_request_rows(terms.grants.len(), terms.directives.len())?;
    terms.check_template(now)?;
    let mut stored = json!(terms);
    let fields = stored.as_object_mut().expect("terms serialize as an object");
    fields.extend(destination.as_object().expect("a destination is an object").clone());
    fields.insert("requested-by".to_owned(), json!(requested_by));
    Ok((stored, target))
}

pub(super) async fn submit(service: &Service, record: RequestRecord, target: ProposalTarget) -> Result<AddOutcome, ApiError> {
    match service.store().add_template_proposal(record, target).await? {
        ProposalOutcome::Submitted(outcome) => Ok(outcome),
        ProposalOutcome::NameInUse => Err(name_in_use()),
        ProposalOutcome::UnknownTeamTemplate => Err(ApiError::invalid("revises", "there is no team template with that id")),
        ProposalOutcome::Changed => Err(ApiError::new(
            StatusCode::CONFLICT,
            "template-changed",
            "That revision is no longer current. Read the team template again before you submit another revision.",
        )),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApproveRevision {
    id: String,
    replaces: i64,
}

impl OwnFields for ApproveRevision {
    const NAMES: &'static [&'static str] = &["id", "replaces"];
}

pub(super) async fn approve(service: &Arc<Service>, operator: &str, request_id: &str, bytes: &[u8]) -> Result<Response, ApiError> {
    let fields: serde_json::Map<String, Value> = parse_json(bytes)?;
    let now = service.now();
    let created = now.unix_timestamp();
    let target = if fields.contains_key("id") || fields.contains_key("replaces") {
        let BodyWithTerms { own: ApproveRevision { id, replaces }, terms } = BodyWithTerms::from_fields(fields)?;
        let new = NewRevision { replaces, content: checked(&terms, now)?, created, request_id: Some(request_id.to_owned()) };
        TemplateDestination::Revision { id, new }
    } else {
        let BodyWithTerms { own: NewTemplateFields { scope, name }, terms } = BodyWithTerms::from_fields(fields)?;
        TemplateDestination::New(new_template(operator, scope, name, checked(&terms, now)?, created, Some(request_id.to_owned()))?)
    };
    let replaces = match &target {
        TemplateDestination::Revision { new, .. } => new.replaces,
        TemplateDestination::New(_) => 0,
    };
    // Finish the decision and wake a waiting collector even if the approval connection is dropped.
    let task = tokio::spawn({
        let service = service.clone();
        let (operator, request_id) = (operator.to_owned(), request_id.to_owned());
        async move {
            let outcome = service.store().approve_template(&request_id, &operator, created, target).await?;
            if matches!(outcome, TemplateApproval::Approved { .. }) {
                service.progressed();
            }
            Ok(outcome)
        }
    });
    match finish(task).await? {
        TemplateApproval::Approved { request, template } => {
            let body = json!({ "request": request_entry(*request)?, "template": template_entry(*template)? });
            Ok((StatusCode::CREATED, Json(body)).into_response())
        }
        TemplateApproval::AlreadyDecided { status, decided_by } => Err(already_decided(status, decided_by.as_deref(), operator)),
        TemplateApproval::MissingRequest => Err(no_request()),
        TemplateApproval::MissingTemplate => Err(no_template()),
        TemplateApproval::NameInUse => Err(name_in_use()),
        TemplateApproval::Changed(current) => Err(revision_changed(replaces, current)),
    }
}

pub(super) fn approved_snapshot(record: &RequestRecord) -> Result<TemplateRecord, ApiError> {
    record
        .final_request
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| ApiError::internal(format!("The approved template for request {} could not be read.", record.id)))
}

pub(super) fn picked_up(record: &RequestRecord) -> Result<Value, ApiError> {
    let template = approved_snapshot(record)?;
    if template.owner.is_some() {
        return Ok(json!({ "status": "approved" }));
    }
    let revision = revision_entry(&template.id, template.current)?;
    Ok(json!({
        "status": "approved",
        "template": AgentTemplate { id: template.id, name: template.name, revision: revision.revision, terms: revision.terms },
    }))
}

pub(super) async fn list(State(service): State<Arc<Service>>, Operator(operator): Operator) -> Result<Json<Value>, ApiError> {
    let templates = service.store().templates(&operator).await?;
    let templates = templates.into_iter().map(template_entry).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "templates": templates })))
}

/// Only what an authenticated client may see about a team template.
#[derive(Serialize)]
pub(super) struct AgentTemplate {
    id: String,
    name: String,
    revision: i64,
    #[serde(flatten)]
    terms: Terms,
}

pub(super) async fn list_for_agents(State(service): State<Arc<Service>>) -> Result<Json<Vec<AgentTemplate>>, ApiError> {
    let templates = service.store().team_templates().await?;
    let entries = templates
        .into_iter()
        .map(|record| {
            let revision = revision_entry(&record.id, record.current)?;
            Ok(AgentTemplate { id: record.id, name: record.name, revision: revision.revision, terms: revision.terms })
        })
        .collect::<Result<_, ApiError>>()?;
    Ok(Json(entries))
}

pub(super) async fn named(service: &Service, name: &str) -> Result<(Option<String>, i64, Terms), ApiError> {
    let (owner, name) = name.split_once('/').map_or((None, name), |(owner, name)| (Some(owner), name));
    if !token::is_grant_name(name) || owner.is_some_and(|owner| !token::is_handle(owner)) {
        return Err(ApiError::invalid("template", "give a template name, or operator/name for a personal template"));
    }
    let record = service
        .store()
        .named_template(owner, name)
        .await?
        .ok_or_else(|| ApiError::invalid("template", "there is no template of that name"))?;
    let revision = revision_entry(&record.id, record.current)?;
    Ok((record.owner, revision.revision, revision.terms))
}

pub(super) async fn create(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    BodyWithTerms { own: NewTemplateFields { scope, name }, terms }: BodyWithTerms<NewTemplateFields>,
) -> Result<Response, ApiError> {
    let now = service.now();
    let record = new_template(&operator, scope, name, checked(&terms, now)?, now.unix_timestamp(), None)?;
    if !service.store().add_template(record.clone()).await? {
        let message = match scope {
            Scope::Team => format!("There is already a team template named {}.", record.name),
            Scope::Personal => format!("You already have a personal template named {}.", record.name),
        };
        return Err(ApiError::new(StatusCode::CONFLICT, "template-name-in-use", message));
    }
    Ok((StatusCode::CREATED, Json(template_entry(record)?)).into_response())
}

pub(super) async fn get(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    Segment(id): Segment,
) -> Result<Response, ApiError> {
    let record = service.store().template(&operator, &id).await?.ok_or_else(no_template)?;
    Ok(Json(template_entry(record)?).into_response())
}

pub(super) async fn delete(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
    _: NoInput,
) -> Result<StatusCode, ApiError> {
    if !service.store().delete_template(&operator, &id).await? {
        return Err(no_template());
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn revisions(
    State(service): State<Arc<Service>>,
    Operator(operator): Operator,
    Segment(id): Segment,
) -> Result<Json<Value>, ApiError> {
    let revisions = service.store().template_revisions(&operator, &id).await?.ok_or_else(no_template)?;
    let revisions = revisions.into_iter().map(|record| revision_entry(&id, record)).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "revisions": revisions })))
}

pub(super) async fn revise(
    State(service): State<Arc<Service>>,
    Changing(operator): Changing,
    Segment(id): Segment,
    BodyWithTerms { own: NewRevisionFields { replaces }, terms }: BodyWithTerms<NewRevisionFields>,
) -> Result<Response, ApiError> {
    let now = service.now();
    let new = NewRevision { replaces, content: checked(&terms, now)?, created: now.unix_timestamp(), request_id: None };
    match service.store().revise_template(&operator, &id, new).await? {
        ReviseOutcome::Added(record) => Ok((StatusCode::CREATED, Json(template_entry(*record)?)).into_response()),
        ReviseOutcome::NotFound => Err(no_template()),
        ReviseOutcome::Changed(current) => Err(revision_changed(replaces, current)),
    }
}
