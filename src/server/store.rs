//! SQLite storage for operators, tokens, requests, templates, vouchers, trusted clients and grant names: one file, `kynes.db`, in the state directory.
//!
//! The schema is created when the file is new, and a database an earlier release wrote is upgraded in place. Times are Unix seconds. Every call runs on a blocking thread, one at a time.

pub mod clients;
pub mod templates;
pub mod vouchers;

use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// The database's file name in the state directory.
pub const FILE_NAME: &str = "kynes.db";

/// The exclusive lock file held while a `Store` owns the state directory.
const LOCK_FILE_NAME: &str = "kynes.lock";

/// The grant names a new database offers.
pub const DEFAULT_GRANT_NAMES: [&str; 2] = ["merge", "release"];

/// The schema this version writes, kept in SQLite's `user_version`.
const SCHEMA_VERSION: i64 = 5;

/// Requests of every kind. `client`, `pickup_hash` and `submission_hash` are null for a request stored before clients were authenticated.
const REQUESTS_SCHEMA: &str = "
CREATE TABLE requests (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('token', 'voucher', 'template')),
    status TEXT NOT NULL CHECK (status IN ('pending', 'issuing', 'approved', 'denied', 'interrupted')),
    client TEXT,
    request TEXT NOT NULL,
    pickup_hash TEXT UNIQUE,
    submission_hash TEXT,
    created INTEGER NOT NULL,
    decided_by TEXT,
    decided_at INTEGER,
    token_id TEXT REFERENCES tokens (id),
    final_request TEXT
) STRICT;
CREATE INDEX requests_by_status ON requests (status, created);
";

/// Moves the token requests of schema version 2 into `requests`.
const MOVE_TOKEN_REQUESTS: &str = "
INSERT INTO requests (id, kind, status, request, created, decided_by, decided_at, token_id, final_request)
    SELECT id, 'token', status, request, created, decided_by, decided_at, token_id, final_request FROM token_requests;
DROP TABLE token_requests;
";

const SCHEMA: &str = "
CREATE TABLE operators (
    handle TEXT PRIMARY KEY,
    public_key TEXT NOT NULL,
    created INTEGER NOT NULL
) STRICT;
CREATE TABLE tokens (
    id TEXT PRIMARY KEY,
    operator TEXT NOT NULL REFERENCES operators (handle),
    label TEXT NOT NULL,
    subject TEXT NOT NULL,
    request TEXT NOT NULL,
    token TEXT NOT NULL,
    revocation_id TEXT NOT NULL UNIQUE,
    issued INTEGER NOT NULL,
    expires INTEGER,
    revoked INTEGER
) STRICT;
CREATE INDEX tokens_by_operator ON tokens (operator, issued);
CREATE TABLE grant_names (
    position INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
) STRICT;
";

/// The database could not be opened or a statement failed.
#[derive(Debug)]
pub struct StoreError(pub String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

/// An operator with a keypair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorRecord {
    pub handle: String,
    /// The public key in the `ed25519/<hex>` form.
    pub public_key: String,
    pub created: i64,
}

/// A signed token as it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenRecord {
    pub id: String,
    pub operator: String,
    pub label: String,
    /// The subject written `<kind>:<id>`.
    pub subject: String,
    /// The request the token was signed from, as JSON.
    pub request: String,
    /// The token in its wire form.
    pub token: String,
    /// The authority block's revocation identifier, in lower-case hexadecimal.
    pub revocation_id: String,
    pub issued: i64,
    pub expires: Option<i64>,
    pub revoked: Option<i64>,
    /// The voucher that produced it. The request that presented the voucher records it, so storing a token does not.
    pub voucher_id: Option<String>,
}

/// What a request asks an operator to approve.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequestKind {
    Token,
    Voucher,
    Template,
}

impl RequestKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RequestKind::Token => "token",
            RequestKind::Voucher => "voucher",
            RequestKind::Template => "template",
        }
    }
}

impl FromSql for RequestKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<RequestKind> {
        let text = value.as_str()?;
        [RequestKind::Token, RequestKind::Voucher, RequestKind::Template]
            .into_iter()
            .find(|kind| kind.as_str() == text)
            .ok_or(FromSqlError::InvalidType)
    }
}

/// Where a request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RequestStatus {
    /// No operator has decided it.
    Pending,
    /// An operator or their voucher approved it, and its token is being signed or could not be stored yet.
    Issuing,
    Approved,
    Denied,
    /// The service stopped while its token was being signed. It yields none.
    Interrupted,
}

impl RequestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RequestStatus::Pending => "pending",
            RequestStatus::Issuing => "issuing",
            RequestStatus::Approved => "approved",
            RequestStatus::Denied => "denied",
            RequestStatus::Interrupted => "interrupted",
        }
    }
}

impl FromSql for RequestStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<RequestStatus> {
        use RequestStatus::{Approved, Denied, Interrupted, Issuing, Pending};
        let text = value.as_str()?;
        [Pending, Issuing, Approved, Denied, Interrupted]
            .into_iter()
            .find(|status| status.as_str() == text)
            .ok_or(FromSqlError::InvalidType)
    }
}

/// A request submitted by an agent for an operator to review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRecord {
    pub id: String,
    pub kind: RequestKind,
    pub status: RequestStatus,
    /// The name of the client it came from, or `None` when it was stored before clients were authenticated.
    pub client: Option<String>,
    /// What was submitted, without its kind and its pickup hash, as JSON.
    pub request: String,
    /// The SHA-256 of the pickup secret, in lower-case hexadecimal. The id is its first 32 characters.
    pub pickup_hash: Option<String>,
    /// The SHA-256 of the submission's body as received, in lower-case hexadecimal, by which the same submission is recognised.
    pub submission_hash: Option<String>,
    pub created: i64,
    pub decided_by: Option<String>,
    pub decided_at: Option<i64>,
    pub token_id: Option<String>,
    /// What the operator approved, after any edits, as JSON. It is recorded with the claim, before anything is signed.
    pub final_request: Option<String>,
    /// The voucher it presented, which approved it for the voucher's operator.
    pub presented_voucher_id: Option<String>,
    /// The hash of the voucher this request asks the operator to approve.
    pub voucher_hash: Option<String>,
    /// The voucher this request created, which counts as no use.
    pub voucher_id: Option<String>,
}

/// Outcome of storing a submitted request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddOutcome {
    Added,
    /// The id is taken, by this request, and nothing was stored.
    Known(Box<RequestRecord>),
    VoucherHashInUse,
}

/// Outcome of atomically claiming a pending request for signing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    Claimed,
    NotFound,
    AlreadyDecided { status: RequestStatus, decided_by: Option<String> },
}

/// Outcome of storing a signed token with the approval of its request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompleteOutcome {
    Approved(RequestRecord),
    /// The voucher that the request presented was cancelled meanwhile, so the token is not stored and the request is denied.
    VoucherCancelled(RequestRecord),
    NotClaimed,
}

/// Outcome of atomically denying a pending request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DenyOutcome {
    Denied(Box<RequestRecord>),
    NotFound,
    AlreadyDecided { status: RequestStatus, decided_by: Option<String> },
}

// A private template's owner is part of the immutable submitted snapshot, so deleting the template cannot change who sees the request.
const TEMPLATE_OWNER: &str = "json_extract(request, '$.template.owner')";

const REQUEST_COLUMNS: &str = "id, kind, status, client, request, pickup_hash, submission_hash, created, decided_by, decided_at, token_id, final_request, presented_voucher_id, voucher_hash, voucher_id";

fn request_record(row: &Row<'_>) -> rusqlite::Result<RequestRecord> {
    Ok(RequestRecord {
        id: row.get(0)?,
        kind: row.get(1)?,
        status: row.get(2)?,
        client: row.get(3)?,
        request: row.get(4)?,
        pickup_hash: row.get(5)?,
        submission_hash: row.get(6)?,
        created: row.get(7)?,
        decided_by: row.get(8)?,
        decided_at: row.get(9)?,
        token_id: row.get(10)?,
        final_request: row.get(11)?,
        presented_voucher_id: row.get(12)?,
        voucher_hash: row.get(13)?,
        voucher_id: row.get(14)?,
    })
}

fn request_by_id(connection: &Connection, id: &str) -> rusqlite::Result<Option<RequestRecord>> {
    connection.query_row(&format!("SELECT {REQUEST_COLUMNS} FROM requests WHERE id = ?1"), [id], request_record).optional()
}

fn insert_request(connection: &Connection, record: &RequestRecord) -> rusqlite::Result<()> {
    connection.execute(
        &format!("INSERT INTO requests ({REQUEST_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"),
        params![
            record.id,
            record.kind.as_str(),
            record.status.as_str(),
            record.client,
            record.request,
            record.pickup_hash,
            record.submission_hash,
            record.created,
            record.decided_by,
            record.decided_at,
            record.token_id,
            record.final_request,
            record.presented_voucher_id,
            record.voucher_hash,
            record.voucher_id,
        ],
    )?;
    Ok(())
}

const TOKEN_COLUMNS: &str = "id, operator, label, subject, request, token, revocation_id, issued, expires, revoked";

/// Selects tokens as [`token_record`] reads them.
fn select_tokens() -> String {
    format!("SELECT {TOKEN_COLUMNS}, (SELECT presented_voucher_id FROM requests WHERE token_id = tokens.id) FROM tokens")
}

fn token_record(row: &Row<'_>) -> rusqlite::Result<TokenRecord> {
    Ok(TokenRecord {
        id: row.get(0)?,
        operator: row.get(1)?,
        label: row.get(2)?,
        subject: row.get(3)?,
        request: row.get(4)?,
        token: row.get(5)?,
        revocation_id: row.get(6)?,
        issued: row.get(7)?,
        expires: row.get(8)?,
        revoked: row.get(9)?,
        voucher_id: row.get(10)?,
    })
}

fn insert_token(connection: &Connection, record: &TokenRecord) -> rusqlite::Result<()> {
    connection.execute(
        &format!("INSERT INTO tokens ({TOKEN_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"),
        params![
            record.id,
            record.operator,
            record.label,
            record.subject,
            record.request,
            record.token,
            record.revocation_id,
            record.issued,
            record.expires,
            record.revoked
        ],
    )?;
    Ok(())
}

/// The service's database.
#[derive(Clone)]
pub struct Store {
    connection: Arc<Mutex<Connection>>,
    _lock: Arc<File>,
    path: PathBuf,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store").field("path", &self.path).finish_non_exhaustive()
    }
}

impl Store {
    /// Opens `kynes.db` in `state_dir`, acquiring an exclusive lock on the state directory before creating or upgrading the schema. A request whose token was being signed when the service stopped is `interrupted` from then on.
    pub fn open(state_dir: &Path) -> Result<Store, StoreError> {
        let unusable = |error: &dyn fmt::Display| StoreError(format!("the state directory {} is not usable: {error}", state_dir.display()));
        if state_dir.exists() && !state_dir.is_dir() {
            return Err(unusable(&"it is not a directory"));
        }
        std::fs::create_dir_all(state_dir).map_err(|error| unusable(&error))?;
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(state_dir.join(LOCK_FILE_NAME))
            .map_err(|error| unusable(&error))?;
        match lock_file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(unusable(&"another Kynes process is already using it")),
            Err(TryLockError::Error(error)) => return Err(unusable(&error)),
        }
        let path = state_dir.join(FILE_NAME);
        let mut connection = Connection::open(&path).map_err(|error| unusable(&error))?;
        connection.busy_timeout(Duration::from_secs(5)).map_err(|error| unusable(&error))?;
        connection.pragma_update(None, "foreign_keys", true).map_err(|error| unusable(&error))?;
        prepare(&mut connection).map_err(|error| unusable(&error))?;
        Ok(Store { connection: Arc::new(Mutex::new(connection)), _lock: Arc::new(lock_file), path })
    }

    /// The database file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Checks that the database answers a read query, for health checks.
    pub async fn check(&self) -> Result<(), StoreError> {
        self.run(|connection| {
            let _: i64 = connection.query_row("SELECT count(*) FROM operators", [], |row| row.get(0))?;
            Ok(())
        })
        .await
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, StoreError> {
        let connection = self.connection.clone();
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = connection.lock().unwrap_or_else(PoisonError::into_inner);
            work(&mut connection)
        })
        .await
        .map_err(|error| StoreError(format!("the database {} failed: {error}", path.display())))?
        .map_err(|error| StoreError(format!("the database {} failed: {error}", self.path.display())))
    }

    /// The operator with this handle, when they have a keypair.
    pub async fn operator(&self, handle: &str) -> Result<Option<OperatorRecord>, StoreError> {
        let handle = handle.to_owned();
        self.run(move |connection| {
            connection
                .query_row("SELECT handle, public_key, created FROM operators WHERE handle = ?1", [handle], |row| {
                    Ok(OperatorRecord { handle: row.get(0)?, public_key: row.get(1)?, created: row.get(2)? })
                })
                .optional()
        })
        .await
    }

    /// Every operator with a keypair, by handle.
    pub async fn operators(&self) -> Result<Vec<OperatorRecord>, StoreError> {
        self.run(|connection| {
            let mut statement = connection.prepare("SELECT handle, public_key, created FROM operators ORDER BY handle")?;
            let rows =
                statement.query_map([], |row| Ok(OperatorRecord { handle: row.get(0)?, public_key: row.get(1)?, created: row.get(2)? }))?;
            rows.collect()
        })
        .await
    }

    /// Records an operator's public key. Returns `false`, and changes nothing, when the operator already has one.
    pub async fn add_operator(&self, record: OperatorRecord) -> Result<bool, StoreError> {
        self.run(move |connection| {
            let added = connection.execute(
                "INSERT INTO operators (handle, public_key, created) VALUES (?1, ?2, ?3) ON CONFLICT (handle) DO NOTHING",
                params![record.handle, record.public_key, record.created],
            )?;
            Ok(added == 1)
        })
        .await
    }

    /// Stores a signed token.
    pub async fn add_token(&self, record: TokenRecord) -> Result<(), StoreError> {
        self.run(move |connection| insert_token(connection, &record)).await
    }

    /// An operator's tokens, the most recently issued first: every one, or with `live_at` only those neither revoked nor expired at that time.
    pub async fn tokens(&self, operator: &str, live_at: Option<i64>) -> Result<Vec<TokenRecord>, StoreError> {
        let operator = operator.to_owned();
        self.run(move |connection| {
            let mut statement = connection.prepare(&format!(
                "{} WHERE operator = ?1 \
                 AND (?2 IS NULL OR (revoked IS NULL AND (expires IS NULL OR expires >= ?2))) \
                 ORDER BY issued DESC, id",
                select_tokens()
            ))?;
            let rows = statement.query_map(params![operator, live_at], token_record)?;
            rows.collect()
        })
        .await
    }

    /// One of an operator's tokens.
    pub async fn token(&self, operator: &str, id: &str) -> Result<Option<TokenRecord>, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            connection
                .query_row(&format!("{} WHERE operator = ?1 AND id = ?2", select_tokens()), params![operator, id], token_record)
                .optional()
        })
        .await
    }

    /// Revokes one of an operator's tokens at `at`, unless it is already revoked, and returns it.
    pub async fn revoke(&self, operator: &str, id: &str, at: i64) -> Result<Option<TokenRecord>, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            transaction
                .execute("UPDATE tokens SET revoked = ?3 WHERE operator = ?1 AND id = ?2 AND revoked IS NULL", params![operator, id, at])?;
            let record = transaction
                .query_row(&format!("{} WHERE operator = ?1 AND id = ?2", select_tokens()), params![operator, id], token_record)
                .optional()?;
            transaction.commit()?;
            Ok(record)
        })
        .await
    }

    /// The revocation identifiers of revoked tokens that have not expired at `now`, sorted.
    pub async fn revoked(&self, now: i64) -> Result<Vec<String>, StoreError> {
        self.run(move |connection| {
            let mut statement = connection.prepare(
                "SELECT revocation_id FROM tokens WHERE revoked IS NOT NULL AND (expires IS NULL OR expires >= ?1) ORDER BY revocation_id",
            )?;
            let rows = statement.query_map([now], |row| row.get(0))?;
            rows.collect()
        })
        .await
    }

    /// The grant names offered in the token form, in order.
    pub async fn grant_names(&self) -> Result<Vec<String>, StoreError> {
        self.run(|connection| {
            let mut statement = connection.prepare("SELECT name FROM grant_names ORDER BY position")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            rows.collect()
        })
        .await
    }

    /// Replaces the grant names offered in the token form.
    pub async fn set_grant_names(&self, names: Vec<String>) -> Result<(), StoreError> {
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            write_grant_names(&transaction, &names)?;
            transaction.commit()
        })
        .await
    }

    /// Stores a submitted request, unless there is one with its id already.
    pub async fn add_request(&self, record: RequestRecord) -> Result<AddOutcome, StoreError> {
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(known) = request_by_id(&transaction, &record.id)? {
                return Ok(AddOutcome::Known(Box::new(known)));
            }
            if let Some(hash) = &record.voucher_hash
                && vouchers::hash_in_use(&transaction, hash, None)?
            {
                return Ok(AddOutcome::VoucherHashInUse);
            }
            insert_request(&transaction, &record)?;
            transaction.commit()?;
            Ok(AddOutcome::Added)
        })
        .await
    }

    /// The request with this id, whoever decided it. What it holds is not shown to an operator without checking that they may see it.
    pub async fn submitted_request(&self, id: &str) -> Result<Option<RequestRecord>, StoreError> {
        let id = id.to_owned();
        self.run(move |connection| request_by_id(connection, &id)).await
    }

    /// The request with this id and pickup hash, plus any token or voucher it created, from one snapshot.
    pub async fn pick_up(
        &self,
        id: &str,
        pickup_hash: &str,
    ) -> Result<Option<(RequestRecord, Option<TokenRecord>, Option<vouchers::VoucherRecord>)>, StoreError> {
        let (id, pickup_hash) = (id.to_owned(), pickup_hash.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let record = transaction
                .query_row(
                    &format!("SELECT {REQUEST_COLUMNS} FROM requests WHERE id = ?1 AND pickup_hash = ?2"),
                    [id, pickup_hash],
                    request_record,
                )
                .optional()?;
            let Some(record) = record else { return Ok(None) };
            let token = match &record.token_id {
                Some(id) => transaction.query_row(&format!("{} WHERE id = ?1", select_tokens()), [id], token_record).optional()?,
                None => None,
            };
            let voucher = match &record.voucher_id {
                Some(id) => vouchers::by_id(&transaction, id)?,
                None => None,
            };
            Ok(Some((record, token, voucher)))
        })
        .await
    }

    /// Requests visible to `operator`, newest first: pending requests and those of `operator` whose token is not stored yet, and when `include_decided` is true, requests decided by `operator`.
    pub async fn requests(&self, operator: &str, include_decided: bool) -> Result<Vec<RequestRecord>, StoreError> {
        let operator = operator.to_owned();
        self.run(move |connection| {
            let mut statement = connection.prepare(&format!(
                "SELECT {REQUEST_COLUMNS} FROM requests \
                 WHERE ({TEMPLATE_OWNER} IS NULL OR {TEMPLATE_OWNER} = ?1) \
                   AND (status = 'pending' OR (decided_by = ?1 AND (?2 OR status = 'issuing'))) \
                 ORDER BY created DESC, id"
            ))?;
            let rows = statement.query_map(params![operator, include_decided], request_record)?;
            rows.collect()
        })
        .await
    }

    /// One request visible to `operator`: pending, or decided by `operator`.
    pub async fn request(&self, operator: &str, id: &str) -> Result<Option<RequestRecord>, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            connection
                .query_row(
                    &format!(
                        "SELECT {REQUEST_COLUMNS} FROM requests WHERE id = ?2 \
                              AND ({TEMPLATE_OWNER} IS NULL OR {TEMPLATE_OWNER} = ?1) AND (status = 'pending' OR decided_by = ?1)"
                    ),
                    params![operator, id],
                    request_record,
                )
                .optional()
        })
        .await
    }

    /// Finds a request for an approval attempt, including decided team requests so the operator can be told of a competing decision.
    pub async fn request_for_decision(&self, operator: &str, id: &str) -> Result<Option<RequestRecord>, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            connection
                .query_row(
                    &format!(
                        "SELECT {REQUEST_COLUMNS} FROM requests WHERE id = ?1 AND ({TEMPLATE_OWNER} IS NULL OR {TEMPLATE_OWNER} = ?2)"
                    ),
                    params![id, operator],
                    request_record,
                )
                .optional()
        })
        .await
    }

    /// Atomically transitions a pending request to `issuing` for `operator`, who approved `approved` at `at`, ensuring at most one approval signs a token.
    pub async fn claim_request(&self, id: &str, operator: &str, at: i64, approved: &str) -> Result<ClaimOutcome, StoreError> {
        let (id, operator, approved) = (id.to_owned(), operator.to_owned(), approved.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = transaction.execute(
                &format!(
                    "UPDATE requests SET status = 'issuing', decided_by = ?2, decided_at = ?3, final_request = ?4 \
                 WHERE id = ?1 AND status = 'pending' AND ({TEMPLATE_OWNER} IS NULL OR {TEMPLATE_OWNER} = ?2)"
                ),
                params![id, operator, at, approved],
            )?;
            if changed == 1 {
                transaction.commit()?;
                return Ok(ClaimOutcome::Claimed);
            }
            let existing: Option<(RequestStatus, Option<String>)> = transaction
                .query_row(
                    &format!(
                        "SELECT status, decided_by FROM requests WHERE id = ?1 AND ({TEMPLATE_OWNER} IS NULL OR {TEMPLATE_OWNER} = ?2)"
                    ),
                    params![id, operator],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            transaction.commit()?;
            Ok(match existing {
                None => ClaimOutcome::NotFound,
                Some((status, decided_by)) => ClaimOutcome::AlreadyDecided { status, decided_by },
            })
        })
        .await
    }

    /// Undoes an `issuing` claim when signing failed before any token was issued: an operator's request is `pending` again, and one that presented a voucher is deleted, so that it uses nothing of it.
    pub async fn release_request_claim(&self, id: &str, operator: &str) -> Result<(), StoreError> {
        let (id, operator) = (id.to_owned(), operator.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "DELETE FROM requests WHERE id = ?1 AND status = 'issuing' AND decided_by = ?2 AND presented_voucher_id IS NOT NULL",
                params![id, operator],
            )?;
            transaction.execute(
                "UPDATE requests SET status = 'pending', decided_by = NULL, decided_at = NULL, final_request = NULL \
                 WHERE id = ?1 AND status = 'issuing' AND decided_by = ?2",
                params![id, operator],
            )?;
            transaction.commit()
        })
        .await
    }

    /// Stores the signed token and marks the claimed request `approved` in one atomic transaction. When the request presented a voucher that has been cancelled since, it stores no token and marks the request `denied`, as of the cancelling.
    pub async fn complete_approval(&self, id: &str, token: TokenRecord) -> Result<CompleteOutcome, StoreError> {
        let id = id.to_owned();
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let cancelled: Option<i64> = transaction
                .query_row(
                    "SELECT cancelled FROM requests JOIN vouchers ON vouchers.id = presented_voucher_id WHERE requests.id = ?1",
                    [&id],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            let changed = match cancelled {
                Some(at) => transaction.execute(
                    "UPDATE requests SET status = 'denied', decided_at = ?3, final_request = NULL \
                     WHERE id = ?1 AND status = 'issuing' AND decided_by = ?2",
                    params![id, token.operator, at],
                )?,
                None => {
                    insert_token(&transaction, &token)?;
                    transaction.execute(
                        "UPDATE requests SET status = 'approved', token_id = ?3 WHERE id = ?1 AND status = 'issuing' AND decided_by = ?2",
                        params![id, token.operator, token.id],
                    )?
                }
            };
            if changed != 1 {
                return Ok(CompleteOutcome::NotClaimed);
            }
            let record = transaction.query_row(&format!("SELECT {REQUEST_COLUMNS} FROM requests WHERE id = ?1"), [&id], request_record)?;
            transaction.commit()?;
            Ok(if cancelled.is_some() { CompleteOutcome::VoucherCancelled(record) } else { CompleteOutcome::Approved(record) })
        })
        .await
    }

    /// Atomically transitions a pending request to `denied`.
    pub async fn deny_request(&self, id: &str, operator: &str, decided_at: i64) -> Result<DenyOutcome, StoreError> {
        let (id, operator) = (id.to_owned(), operator.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = transaction.execute(
                &format!("UPDATE requests SET status = 'denied', decided_by = ?2, decided_at = ?3 WHERE id = ?1 AND status = 'pending' AND ({TEMPLATE_OWNER} IS NULL OR {TEMPLATE_OWNER} = ?2)"),
                params![id, operator, decided_at],
            )?;
            if changed == 1 {
                let record =
                    transaction.query_row(&format!("SELECT {REQUEST_COLUMNS} FROM requests WHERE id = ?1"), [&id], request_record)?;
                transaction.commit()?;
                return Ok(DenyOutcome::Denied(Box::new(record)));
            }
            let existing: Option<(RequestStatus, Option<String>)> = transaction
                .query_row(
                    &format!("SELECT status, decided_by FROM requests WHERE id = ?1 AND ({TEMPLATE_OWNER} IS NULL OR {TEMPLATE_OWNER} = ?2)"),
                    params![id, operator],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            transaction.commit()?;
            Ok(match existing {
                None => DenyOutcome::NotFound,
                Some((status, decided_by)) => DenyOutcome::AlreadyDecided { status, decided_by },
            })
        })
        .await
    }
}

fn write_grant_names(connection: &Connection, names: &[impl AsRef<str>]) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM grant_names", [])?;
    let mut insert = connection.prepare("INSERT INTO grant_names (position, name) VALUES (?1, ?2)")?;
    for (position, name) in names.iter().enumerate() {
        insert.execute(params![position as i64, name.as_ref()])?;
    }
    Ok(())
}

/// Creates the schema in a new database, upgrades one of an earlier schema version, refuses unknown schema versions, and proves the database can be written.
fn prepare(connection: &mut Connection) -> Result<(), String> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|error| error.to_string())?;
    let version: i64 = transaction.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(|error| error.to_string())?;
    match version {
        0 => {
            let tables: i64 =
                transaction.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0)).map_err(|error| error.to_string())?;
            if tables > 0 {
                return Err(format!("{FILE_NAME} holds tables that Kynes did not create"));
            }
            transaction.execute_batch(SCHEMA).map_err(|error| error.to_string())?;
            transaction.execute_batch(REQUESTS_SCHEMA).map_err(|error| error.to_string())?;
            write_grant_names(&transaction, &DEFAULT_GRANT_NAMES).map_err(|error| error.to_string())?;
        }
        // Version 1 had no requests.
        1 => transaction.execute_batch(REQUESTS_SCHEMA).map_err(|error| error.to_string())?,
        2 => {
            transaction.execute_batch(REQUESTS_SCHEMA).map_err(|error| error.to_string())?;
            transaction.execute_batch(MOVE_TOKEN_REQUESTS).map_err(|error| error.to_string())?;
        }
        3 | 4 | SCHEMA_VERSION => {}
        other => return Err(format!("{FILE_NAME} has schema version {other}, which this version of Kynes does not read")),
    }
    if version < 4 {
        transaction.execute_batch(templates::SCHEMA).map_err(|error| error.to_string())?;
        transaction.execute_batch(vouchers::SCHEMA).map_err(|error| error.to_string())?;
    }
    if version < 5 {
        transaction.execute_batch(clients::SCHEMA).map_err(|error| error.to_string())?;
    }
    // A token may have been signed for each of these, and it was neither stored nor delivered. Opening one again could sign a second.
    transaction.execute("UPDATE requests SET status = 'interrupted' WHERE status = 'issuing'", []).map_err(|error| error.to_string())?;
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(id: &str, operator: &str, issued: i64, expires: Option<i64>) -> TokenRecord {
        TokenRecord {
            id: id.to_owned(),
            operator: operator.to_owned(),
            label: format!("label of {id}"),
            subject: "other:x".to_owned(),
            request: "{}".to_owned(),
            token: format!("kynes.{operator}.{id}"),
            revocation_id: format!("{id}00"),
            issued,
            expires,
            revoked: None,
            voucher_id: None,
        }
    }

    /// The pending request `req1`.
    fn request() -> RequestRecord {
        RequestRecord {
            id: "req1".to_owned(),
            kind: RequestKind::Token,
            status: RequestStatus::Pending,
            client: Some("workspace".to_owned()),
            request: "{}".to_owned(),
            pickup_hash: Some("req1-and-more".to_owned()),
            submission_hash: Some("the submission".to_owned()),
            created: 10,
            decided_by: None,
            decided_at: None,
            token_id: None,
            final_request: None,
            presented_voucher_id: None,
            voucher_hash: None,
            voucher_id: None,
        }
    }

    async fn store_with_alice() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("state")).unwrap();
        let alice = OperatorRecord { handle: "alice".to_owned(), public_key: "ed25519/aa".to_owned(), created: 1 };
        assert!(store.add_operator(alice).await.unwrap());
        (dir, store)
    }

    #[tokio::test]
    async fn a_denied_voucher_request_cannot_be_approved_in_the_store() {
        use super::vouchers::{ApproveOutcome, VoucherRecord};

        let (_dir, store) = store_with_alice().await;
        let record = RequestRecord { kind: RequestKind::Voucher, voucher_hash: Some("the proposed voucher hash".to_owned()), ..request() };
        let id = record.id.clone();
        assert_eq!(store.add_request(record).await.unwrap(), AddOutcome::Added);
        assert!(matches!(store.deny_request(&id, "alice", 20).await.unwrap(), DenyOutcome::Denied(_)));

        let clock: crate::server::Clock = Arc::new(|| time::OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(30));
        let approval = store
            .approve_voucher("alice", &id, &clock, |now, secret_hash| {
                Ok::<_, ()>(VoucherRecord {
                    id: "voucher1".to_owned(),
                    operator: "alice".to_owned(),
                    secret_hash,
                    content: "{}".to_owned(),
                    created: now.unix_timestamp(),
                    expires: None,
                    max_tokens: Some(1),
                    cancelled: None,
                    used: 0,
                    request_id: None,
                    requested_by: None,
                })
            })
            .await
            .unwrap();
        assert!(
            matches!(approval, ApproveOutcome::AlreadyDecided(record) if record.status == RequestStatus::Denied),
            "a denied request was approved"
        );
        assert!(store.vouchers("alice").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_new_database_offers_the_default_grant_names_and_keeps_what_is_written_when_reopened() {
        let (dir, store) = store_with_alice().await;
        assert_eq!(store.grant_names().await.unwrap(), ["merge", "release"]);
        store.set_grant_names(vec!["deploy".to_owned(), "merge".to_owned()]).await.unwrap();
        store.add_token(token("a1", "alice", 10, None)).await.unwrap();
        drop(store);

        let store = Store::open(&dir.path().join("state")).unwrap();
        assert_eq!(store.grant_names().await.unwrap(), ["deploy", "merge"]);
        assert_eq!(store.operator("alice").await.unwrap().unwrap().public_key, "ed25519/aa");
        assert_eq!(store.tokens("alice", None).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_operator_is_added_once() {
        let (_dir, store) = store_with_alice().await;
        let again = OperatorRecord { handle: "alice".to_owned(), public_key: "ed25519/bb".to_owned(), created: 2 };
        assert!(!store.add_operator(again).await.unwrap());
        assert_eq!(store.operator("alice").await.unwrap().unwrap().public_key, "ed25519/aa");
        assert_eq!(store.operators().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn live_tokens_are_neither_revoked_nor_past_their_expiry() {
        let (_dir, store) = store_with_alice().await;
        store.add_token(token("open", "alice", 1, None)).await.unwrap();
        store.add_token(token("ends", "alice", 2, Some(100))).await.unwrap();
        store.add_token(token("gone", "alice", 3, Some(100))).await.unwrap();
        store.revoke("alice", "gone", 50).await.unwrap();

        let ids = |records: Vec<TokenRecord>| records.into_iter().map(|record| record.id).collect::<Vec<_>>();
        assert_eq!(ids(store.tokens("alice", Some(100)).await.unwrap()), ["ends", "open"], "valid up to and at its expiry");
        assert_eq!(ids(store.tokens("alice", Some(101)).await.unwrap()), ["open"]);
        assert_eq!(ids(store.tokens("alice", None).await.unwrap()), ["gone", "ends", "open"]);
    }

    #[tokio::test]
    async fn the_revoked_list_holds_revoked_tokens_until_they_expire() {
        let (_dir, store) = store_with_alice().await;
        store.add_token(token("open", "alice", 1, None)).await.unwrap();
        store.add_token(token("ends", "alice", 2, Some(100))).await.unwrap();
        store.add_token(token("kept", "alice", 3, Some(100))).await.unwrap();
        store.revoke("alice", "open", 5).await.unwrap();
        store.revoke("alice", "ends", 5).await.unwrap();

        assert_eq!(store.revoked(100).await.unwrap(), ["ends00", "open00"]);
        assert_eq!(store.revoked(101).await.unwrap(), ["open00"], "a token without an expiry stays on the list");
    }

    #[tokio::test]
    async fn revoking_twice_keeps_the_first_time_and_another_operator_cannot_revoke() {
        let (_dir, store) = store_with_alice().await;
        store.add_token(token("t", "alice", 1, None)).await.unwrap();
        assert_eq!(store.revoke("alice", "t", 5).await.unwrap().unwrap().revoked, Some(5));
        assert_eq!(store.revoke("alice", "t", 9).await.unwrap().unwrap().revoked, Some(5));
        assert_eq!(store.revoke("bob", "t", 9).await.unwrap(), None);
        assert_eq!(store.token("bob", "t").await.unwrap(), None);
    }

    #[test]
    fn a_state_directory_that_is_a_file_is_refused_with_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state");
        std::fs::write(&file, "").unwrap();
        let error = Store::open(&file).unwrap_err().to_string();
        assert_eq!(error, format!("the state directory {} is not usable: it is not a directory", file.display()));
    }

    #[test]
    fn a_read_only_state_directory_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        drop(Store::open(&state).unwrap());
        std::fs::set_permissions(state.join(FILE_NAME), std::fs::Permissions::from_mode(0o400)).unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).unwrap();
        let writable = std::fs::write(state.join("probe"), "").is_ok();
        let result = Store::open(&state);
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        if writable {
            return; // Running as root, which permissions do not stop.
        }
        let error = result.unwrap_err().to_string();
        assert!(error.contains("is not usable"), "{error}");
    }

    #[test]
    fn a_database_kynes_did_not_write_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let connection = Connection::open(dir.path().join(FILE_NAME)).unwrap();
        connection.execute_batch("CREATE TABLE other (x INTEGER);").unwrap();
        drop(connection);
        let error = Store::open(dir.path()).unwrap_err().to_string();
        assert!(error.contains("tables that Kynes did not create"), "{error}");
    }

    #[tokio::test]
    async fn a_version_1_database_upgrades_in_place_and_keeps_existing_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE operators (handle TEXT PRIMARY KEY, public_key TEXT NOT NULL, created INTEGER NOT NULL) STRICT;
                     CREATE TABLE tokens (id TEXT PRIMARY KEY, operator TEXT NOT NULL REFERENCES operators (handle), label TEXT NOT NULL, subject TEXT NOT NULL, request TEXT NOT NULL, token TEXT NOT NULL, revocation_id TEXT NOT NULL UNIQUE, issued INTEGER NOT NULL, expires INTEGER, revoked INTEGER) STRICT;
                     CREATE TABLE grant_names (position INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE) STRICT;
                     INSERT INTO operators (handle, public_key, created) VALUES ('alice', 'ed25519/aa', 1);
                     INSERT INTO grant_names (position, name) VALUES (0, 'deploy');
                     PRAGMA user_version = 1;",
                )
                .unwrap();
        }

        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.operator("alice").await.unwrap().unwrap().public_key, "ed25519/aa");
        assert_eq!(store.grant_names().await.unwrap(), ["deploy"]);

        assert_eq!(store.add_request(request()).await.unwrap(), AddOutcome::Added);
        assert_eq!(store.requests("alice", false).await.unwrap().len(), 1);
    }

    /// A column or an index that one upgrade forgets shows here, whichever version the database comes from.
    #[test]
    fn an_upgraded_database_has_the_schema_of_a_new_one() {
        let schema = |before: Option<&str>| {
            let dir = tempfile::tempdir().unwrap();
            if let Some(before) = before {
                Connection::open(dir.path().join(FILE_NAME)).unwrap().execute_batch(before).unwrap();
            }
            drop(Store::open(dir.path()).unwrap());
            let connection = Connection::open(dir.path().join(FILE_NAME)).unwrap();
            let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
            let mut statement = connection.prepare("SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name").unwrap();
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?.split_whitespace().collect()))).unwrap();
            (version, rows.collect::<rusqlite::Result<Vec<(String, String)>>>().unwrap())
        };
        let version_1 = format!("{SCHEMA} PRAGMA user_version = 1;");
        let earlier = [
            &version_1,
            include_str!("../../tests/fixtures/kynes-0.1.4.sql"),
            include_str!("../../tests/fixtures/kynes-schema-3.sql"),
            include_str!("../../tests/fixtures/kynes-0.2.0.sql"),
        ];
        for before in earlier {
            assert_eq!(schema(Some(before)), schema(None));
        }
        assert_eq!(schema(None).0, SCHEMA_VERSION);
    }

    /// Every row of the database, by table.
    fn rows(path: &Path) -> std::collections::BTreeMap<String, Vec<String>> {
        let connection = Connection::open(path).unwrap();
        let mut tables = connection.prepare("SELECT name FROM sqlite_schema WHERE type = 'table'").unwrap();
        let tables: Vec<String> = tables.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        let of = |table: &String| {
            let mut statement = connection.prepare(&format!("SELECT * FROM {table} ORDER BY rowid")).unwrap();
            let columns = statement.column_count();
            let row =
                |row: &Row<'_>| (0..columns).map(|at| row.get(at).map(|value: rusqlite::types::Value| format!("{value:?}"))).collect();
            statement.query_map([], row).unwrap().collect::<Result<Vec<String>, _>>().unwrap()
        };
        tables.iter().map(|table| (table.clone(), of(table))).collect()
    }

    #[test]
    fn a_database_of_0_2_0_keeps_every_row_and_gains_two_empty_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        Connection::open(&path).unwrap().execute_batch(include_str!("../../tests/fixtures/kynes-0.2.0.sql")).unwrap();
        let before = rows(&path);
        for table in ["operators", "tokens", "requests", "templates", "template_revisions", "vouchers", "grant_names"] {
            assert!(!before[table].is_empty(), "the fixture has no {table}");
        }
        for _ in 0..2 {
            drop(Store::open(dir.path()).unwrap());
            let mut after = rows(&path);
            assert_eq!([after.remove("client_cas"), after.remove("client_keys")], [Some(Vec::new()), Some(Vec::new())]);
            assert_eq!(after, before);
        }
    }

    #[test]
    fn a_failed_upgrade_leaves_the_database_as_0_2_0_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch(include_str!("../../tests/fixtures/kynes-0.2.0.sql")).unwrap();
        // The second of the two tables cannot be created, so the first has to go again.
        connection
            .execute_batch("CREATE TABLE client_keys (x INTEGER); UPDATE requests SET status = 'issuing' WHERE status = 'pending';")
            .unwrap();
        let before = rows(&path);
        let error = Store::open(dir.path()).unwrap_err().to_string();
        assert!(error.contains("client_keys"), "{error}");
        assert_eq!(rows(&path), before);
        assert_eq!(connection.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0)).unwrap(), 4);

        connection.execute_batch("DROP TABLE client_keys").unwrap();
        drop(Store::open(dir.path()).unwrap());
    }

    #[tokio::test]
    async fn a_version_2_request_whose_signing_was_interrupted_stays_closed_after_the_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        {
            let connection = Connection::open(dir.path().join(FILE_NAME)).unwrap();
            connection.execute_batch(include_str!("../../tests/fixtures/kynes-0.1.4.sql")).unwrap();
            let interrupted = "UPDATE token_requests SET status = 'issuing', decided_by = 'alice' WHERE id = ?1";
            assert_eq!(connection.execute(interrupted, ["5502c44a3745ad6c55500f84099d915d"]).unwrap(), 1);
        }
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(
            store.claim_request("5502c44a3745ad6c55500f84099d915d", "alice", 5, "{}").await.unwrap(),
            ClaimOutcome::AlreadyDecided { status: RequestStatus::Interrupted, decided_by: Some("alice".to_owned()) },
            "it may have been signed, so it is not signed again"
        );
        let pending = store.requests("alice", false).await.unwrap();
        assert_eq!(pending.iter().map(|record| record.id.as_str()).collect::<Vec<_>>(), ["a74a0e665143dff9264f97d42904706e"]);
    }

    #[tokio::test]
    async fn a_request_is_stored_once_and_its_id_is_not_given_to_another() {
        let (_dir, store) = store_with_alice().await;
        assert_eq!(store.add_request(request()).await.unwrap(), AddOutcome::Added);
        let other = RequestRecord { pickup_hash: Some("req1-and-other".to_owned()), request: "{\"other\":1}".to_owned(), ..request() };
        assert_eq!(store.add_request(other).await.unwrap(), AddOutcome::Known(Box::new(request())));
        assert_eq!(store.submitted_request("req1").await.unwrap(), Some(request()));
        assert_eq!(store.submitted_request("req2").await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_claim_prevents_duplicate_decisions_and_is_interrupted_by_a_stop() {
        let (dir, store) = store_with_alice().await;
        store.add_request(request()).await.unwrap();
        let issuing = |status| ClaimOutcome::AlreadyDecided { status, decided_by: Some("alice".to_owned()) };

        assert_eq!(store.claim_request("req1", "alice", 11, "{\"approved\":1}").await.unwrap(), ClaimOutcome::Claimed);
        assert_eq!(store.claim_request("req1", "alice", 12, "{}").await.unwrap(), issuing(RequestStatus::Issuing));
        assert_eq!(
            store.deny_request("req1", "bob", 11).await.unwrap(),
            DenyOutcome::AlreadyDecided { status: RequestStatus::Issuing, decided_by: Some("alice".to_owned()) }
        );
        // What was approved, and when, is recorded with the claim.
        let claimed = store.request("alice", "req1").await.unwrap().unwrap();
        assert_eq!((claimed.decided_at, claimed.final_request.as_deref()), (Some(11), Some("{\"approved\":1}")));
        assert_eq!(store.request("bob", "req1").await.unwrap(), None);

        // An overlapping open on the same state directory is refused and does not reset the live claim.
        let overlap = Store::open(&dir.path().join("state")).unwrap_err().to_string();
        assert!(overlap.contains("already using it"), "{overlap}");
        assert_eq!(store.claim_request("req1", "alice", 12, "{}").await.unwrap(), issuing(RequestStatus::Issuing));

        // Undoing the claim, which only a failure to sign does, leaves the request as it was.
        store.release_request_claim("req1", "alice").await.unwrap();
        assert_eq!(store.request("bob", "req1").await.unwrap(), Some(request()));
        assert_eq!(store.claim_request("req1", "alice", 20, "{}").await.unwrap(), ClaimOutcome::Claimed);
        let CompleteOutcome::Approved(approved) = store.complete_approval("req1", token("t1", "alice", 20, None)).await.unwrap() else {
            panic!("it is claimed");
        };
        assert_eq!((approved.status, approved.token_id.as_deref()), (RequestStatus::Approved, Some("t1")));
        assert_eq!(store.claim_request("req1", "alice", 21, "{}").await.unwrap(), issuing(RequestStatus::Approved));
        assert_eq!(store.request("bob", "req1").await.unwrap(), None, "another operator cannot read alice's decided request");

        // A stop interrupts a claim for good, so that a restart cannot cause a second signature, and touches no other request.
        let second = RequestRecord { id: "req2".to_owned(), pickup_hash: None, ..request() };
        store.add_request(second).await.unwrap();
        assert_eq!(store.claim_request("req2", "alice", 30, "{}").await.unwrap(), ClaimOutcome::Claimed);
        drop(store);
        let store = Store::open(&dir.path().join("state")).unwrap();
        assert_eq!(store.claim_request("req2", "alice", 31, "{}").await.unwrap(), issuing(RequestStatus::Interrupted));
        assert_eq!(store.request("alice", "req2").await.unwrap().unwrap().status, RequestStatus::Interrupted);
        assert_eq!(store.request("alice", "req1").await.unwrap().unwrap().status, RequestStatus::Approved);
    }
}
