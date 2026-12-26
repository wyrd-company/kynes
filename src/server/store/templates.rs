//! Templates and their revisions.
//!
//! Every statement that takes an operator leaves out other operators' personal templates, so for whoever asks they are the same as templates that do not exist.

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use serde::{Deserialize, Serialize};

use super::{AddOutcome, RequestKind, RequestRecord, RequestStatus, Store, StoreError, insert_request, request_by_id};

/// Added by schema version 4. An owner need not have a keypair, so it refers to no row of `operators`.
pub(super) const SCHEMA: &str = "
CREATE TABLE templates (
    id TEXT PRIMARY KEY,
    owner TEXT,
    name TEXT NOT NULL
) STRICT;
CREATE UNIQUE INDEX team_template_names ON templates (name) WHERE owner IS NULL;
CREATE UNIQUE INDEX personal_template_names ON templates (owner, name) WHERE owner IS NOT NULL;
CREATE TABLE template_revisions (
    template_id TEXT NOT NULL REFERENCES templates (id) ON DELETE CASCADE,
    number INTEGER NOT NULL CHECK (number >= 1),
    content TEXT NOT NULL,
    author TEXT NOT NULL,
    created INTEGER NOT NULL,
    request_id TEXT REFERENCES requests (id),
    PRIMARY KEY (template_id, number)
) STRICT;
";

/// A template with its current revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateRecord {
    pub id: String,
    /// The operator it is personal to, or `None` when it is the team's.
    pub owner: Option<String>,
    pub name: String,
    pub current: RevisionRecord,
}

/// One revision of a template.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionRecord {
    /// 1 for the first. The highest is the current one.
    pub number: i64,
    /// The terms and limits, as JSON.
    pub content: String,
    /// The operator who created or approved it.
    pub author: String,
    pub created: i64,
    /// The request that proposed it, when an agent did.
    pub request_id: Option<String>,
}

/// What an operator adds to a template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRevision {
    /// The number of the revision its author last saw as the current one.
    pub replaces: i64,
    pub content: String,
    pub created: i64,
    pub request_id: Option<String>,
}

/// Outcome of adding a revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviseOutcome {
    /// The template with the new revision.
    Added(Box<TemplateRecord>),
    /// The operator has no such template.
    NotFound,
    /// Nothing was added, because this is the current revision and not the one it replaces.
    Changed(RevisionRecord),
}

/// Which team template, if any, an agent is proposing a revision of.
pub enum ProposalTarget {
    NewTeam(String),
    NewPersonal,
    Revision { id: String, replaces: i64 },
}

pub enum ProposalOutcome {
    Submitted(AddOutcome),
    NameInUse,
    UnknownTeamTemplate,
    Changed,
}

pub enum TemplateDestination {
    New(TemplateRecord),
    Revision { id: String, new: NewRevision },
}

pub enum TemplateApproval {
    Approved { request: Box<RequestRecord>, template: Box<TemplateRecord> },
    AlreadyDecided { status: RequestStatus, decided_by: Option<String> },
    MissingRequest,
    MissingTemplate,
    NameInUse,
    Changed(RevisionRecord),
}

const REVISION_COLUMNS: &str = "number, content, author, created, request_id";

/// Holds for a team template and for one that is personal to the operator `?1`.
const READABLE: &str = "(owner IS NULL OR owner = ?1)";

fn revision_record(row: &Row<'_>) -> rusqlite::Result<RevisionRecord> {
    Ok(RevisionRecord {
        number: row.get("number")?,
        content: row.get("content")?,
        author: row.get("author")?,
        created: row.get("created")?,
        request_id: row.get("request_id")?,
    })
}

fn template_record(row: &Row<'_>) -> rusqlite::Result<TemplateRecord> {
    Ok(TemplateRecord { id: row.get("id")?, owner: row.get("owner")?, name: row.get("name")?, current: revision_record(row)? })
}

/// Selects the templates that the operator `?1` can read, each with its current revision.
fn select_readable() -> String {
    format!(
        "SELECT id, owner, name, {REVISION_COLUMNS} FROM templates JOIN template_revisions ON template_id = id \
         WHERE {READABLE} AND number = (SELECT max(number) FROM template_revisions WHERE template_id = id)"
    )
}

fn readable_template(connection: &Connection, operator: &str, id: &str) -> rusqlite::Result<Option<TemplateRecord>> {
    connection.query_row(&format!("{} AND id = ?2", select_readable()), [operator, id], template_record).optional()
}

fn add_revision(connection: &Connection, template_id: &str, revision: &RevisionRecord) -> rusqlite::Result<()> {
    connection.execute(
        &format!("INSERT INTO template_revisions (template_id, {REVISION_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"),
        params![template_id, revision.number, revision.content, revision.author, revision.created, revision.request_id],
    )?;
    Ok(())
}

fn insert_template(connection: &Connection, record: &TemplateRecord) -> rusqlite::Result<bool> {
    let added = connection.execute(
        "INSERT INTO templates (id, owner, name) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
        params![record.id, record.owner, record.name],
    )?;
    if added == 0 {
        return Ok(false);
    }
    add_revision(connection, &record.id, &record.current)?;
    Ok(true)
}

fn insert_revision(connection: &Connection, operator: &str, id: &str, new: NewRevision) -> rusqlite::Result<ReviseOutcome> {
    let Some(mut template) = readable_template(connection, operator, id)? else { return Ok(ReviseOutcome::NotFound) };
    if template.current.number != new.replaces {
        return Ok(ReviseOutcome::Changed(template.current));
    }
    template.current = RevisionRecord {
        number: template.current.number + 1,
        content: new.content,
        author: operator.to_owned(),
        created: new.created,
        request_id: new.request_id,
    };
    add_revision(connection, id, &template.current)?;
    Ok(ReviseOutcome::Added(Box::new(template)))
}

impl Store {
    /// Stores a template with its first revision. Returns `false`, and stores nothing, when its name is in use where it has to be unique: among the team's, or among its owner's.
    pub async fn add_template(&self, record: TemplateRecord) -> Result<bool, StoreError> {
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !insert_template(&transaction, &record)? {
                return Ok(false);
            }
            transaction.commit()?;
            Ok(true)
        })
        .await
    }

    /// The team's templates and those personal to `operator`, by name.
    pub async fn templates(&self, operator: &str) -> Result<Vec<TemplateRecord>, StoreError> {
        let operator = operator.to_owned();
        self.run(move |connection| {
            let mut statement = connection.prepare(&format!("{} ORDER BY name, owner IS NOT NULL", select_readable()))?;
            let rows = statement.query_map([operator], template_record)?;
            rows.collect()
        })
        .await
    }

    /// The team's templates, by name, with their current revisions.
    pub async fn team_templates(&self) -> Result<Vec<TemplateRecord>, StoreError> {
        self.run(|connection| {
            let mut statement = connection.prepare(&format!("{} ORDER BY name", select_readable()))?;
            let rows = statement.query_map([None::<String>], template_record)?;
            rows.collect()
        })
        .await
    }

    /// The current revision of the template in this exact scope and under this name.
    pub async fn named_template(&self, owner: Option<&str>, name: &str) -> Result<Option<TemplateRecord>, StoreError> {
        let (owner, name) = (owner.map(str::to_owned), name.to_owned());
        self.run(move |connection| {
            connection
                .query_row(&format!("{} AND owner IS ?1 AND name = ?2", select_readable()), params![owner, name], template_record)
                .optional()
        })
        .await
    }

    /// One template that `operator` can read.
    pub async fn template(&self, operator: &str, id: &str) -> Result<Option<TemplateRecord>, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| readable_template(connection, &operator, &id)).await
    }

    /// Every revision of a template that `operator` can read, the current one first.
    pub async fn template_revisions(&self, operator: &str, id: &str) -> Result<Option<Vec<RevisionRecord>>, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            let mut statement = connection.prepare(&format!(
                "SELECT {REVISION_COLUMNS} FROM templates JOIN template_revisions ON template_id = id \
                 WHERE {READABLE} AND id = ?2 ORDER BY number DESC"
            ))?;
            let revisions = statement.query_map([operator, id], revision_record)?.collect::<rusqlite::Result<Vec<_>>>()?;
            // A template has at least one revision.
            Ok((!revisions.is_empty()).then_some(revisions))
        })
        .await
    }

    /// Adds a revision that `operator` wrote, unless another one was added since the one it replaces.
    pub async fn revise_template(&self, operator: &str, id: &str, new: NewRevision) -> Result<ReviseOutcome, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let outcome = insert_revision(&transaction, &operator, &id, new)?;
            transaction.commit()?;
            Ok(outcome)
        })
        .await
    }

    /// Checks the proposal's target and stores the pending request against the same database state.
    pub async fn add_template_proposal(&self, mut record: RequestRecord, target: ProposalTarget) -> Result<ProposalOutcome, StoreError> {
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(known) = request_by_id(&transaction, &record.id)? {
                return Ok(ProposalOutcome::Submitted(AddOutcome::Known(Box::new(known))));
            }
            match target {
                ProposalTarget::NewTeam(name) => {
                    let exists = transaction.query_row(
                        "SELECT EXISTS (SELECT 1 FROM templates WHERE owner IS NULL AND name = ?1)",
                        [name],
                        |row| row.get::<_, bool>(0),
                    )?;
                    if exists {
                        return Ok(ProposalOutcome::NameInUse);
                    }
                }
                ProposalTarget::NewPersonal => {}
                ProposalTarget::Revision { id, replaces } => {
                    let current = transaction
                        .query_row(&format!("{} AND id = ?2", select_readable()), params![None::<String>, id], template_record)
                        .optional()?;
                    let Some(current) = current else { return Ok(ProposalOutcome::UnknownTeamTemplate) };
                    if current.current.number != replaces {
                        return Ok(ProposalOutcome::Changed);
                    }
                    // Keep the source name for review even if its template is deleted.
                    record.request = transaction.query_row(
                        "SELECT json_set(?1, '$.source-name', ?2)",
                        params![record.request, current.name],
                        |row| row.get(0),
                    )?;
                }
            }
            insert_request(&transaction, &record)?;
            transaction.commit()?;
            Ok(ProposalOutcome::Submitted(AddOutcome::Added))
        })
        .await
    }

    /// Creates the requested revision and decides the proposal together, or changes nothing.
    pub async fn approve_template(
        &self,
        id: &str,
        operator: &str,
        at: i64,
        target: TemplateDestination,
    ) -> Result<TemplateApproval, StoreError> {
        let (id, operator) = (id.to_owned(), operator.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(mut request) = request_by_id(&transaction, &id)? else {
                return Ok(TemplateApproval::MissingRequest);
            };
            if request.kind != RequestKind::Template {
                return Ok(TemplateApproval::MissingRequest);
            }
            if request.status != RequestStatus::Pending {
                return Ok(TemplateApproval::AlreadyDecided { status: request.status, decided_by: request.decided_by });
            }
            let template = match target {
                TemplateDestination::New(record) => {
                    if !insert_template(&transaction, &record)? {
                        return Ok(TemplateApproval::NameInUse);
                    }
                    Box::new(record)
                }
                TemplateDestination::Revision { id, new } => match insert_revision(&transaction, &operator, &id, new)? {
                    ReviseOutcome::Added(record) => record,
                    ReviseOutcome::NotFound => return Ok(TemplateApproval::MissingTemplate),
                    ReviseOutcome::Changed(current) => return Ok(TemplateApproval::Changed(current)),
                },
            };
            let approved = serde_json::to_string(&template).map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            transaction.execute(
                "UPDATE requests SET status = 'approved', decided_by = ?2, decided_at = ?3, final_request = ?4 WHERE id = ?1",
                params![id, operator, at, approved],
            )?;
            transaction.commit()?;
            request.status = RequestStatus::Approved;
            request.decided_by = Some(operator);
            request.decided_at = Some(at);
            request.final_request = Some(approved);
            Ok(TemplateApproval::Approved { request: Box::new(request), template })
        })
        .await
    }

    /// Deletes a template that `operator` can read, with its revisions. Returns `false` when there is none.
    pub async fn delete_template(&self, operator: &str, id: &str) -> Result<bool, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            Ok(connection.execute(&format!("DELETE FROM templates WHERE {READABLE} AND id = ?2"), [operator, id])? == 1)
        })
        .await
    }
}
