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

use super::{ApiError, BodyWithTerms, NoInput, OwnFields, Segment, random_id, rfc3339};
use crate::server::Service;
use crate::server::auth::{Changing, Operator};
use crate::server::store::templates::{NewRevision, ReviseOutcome, RevisionRecord, TemplateRecord};
use crate::server::terms::Terms;
use crate::token;

/// Who a template is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Scope {
    Personal,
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
struct TemplateEntry {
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

fn template_entry(record: TemplateRecord) -> Result<TemplateEntry, ApiError> {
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

pub(super) async fn list(State(service): State<Arc<Service>>, Operator(operator): Operator) -> Result<Json<Value>, ApiError> {
    let templates = service.store().templates(&operator).await?;
    let templates = templates.into_iter().map(template_entry).collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "templates": templates })))
}

/// Only what a configured client may see about a team template.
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
    if !token::is_grant_name(&name) {
        return Err(ApiError::invalid(
            "name",
            "a template name is lower-case letters, digits and hyphens, and does not start with a hyphen",
        ));
    }
    let now = service.now();
    let content = checked(&terms, now)?;
    let record = TemplateRecord {
        id: random_id().map_err(ApiError::internal)?,
        owner: (scope == Scope::Personal).then(|| operator.clone()),
        name,
        current: RevisionRecord { number: 1, content, author: operator, created: now.unix_timestamp(), request_id: None },
    };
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
        ReviseOutcome::Changed(current) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "template-changed",
            format!(
                "Revision {replaces} is not the current one: {} saved revision {}. Read it before you save yours.",
                current.author, current.number
            ),
        )),
    }
}
