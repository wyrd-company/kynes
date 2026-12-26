//! Vouchers, and the requests that present them.
//!
//! A voucher's text is never here: it is found by its SHA-256. How much of it is used is no column, but a count of the requests that presented it, taken in the transaction that adds the next one.
//!
//! Whether a voucher can be used, and everything else that depends on the time or on what is stored, is decided within the transaction that acts on it, which reads the clock itself. A transaction can wait for its turn, so a time that was read before it says nothing about the moment it acts.

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use time::OffsetDateTime;

use super::{
    RequestKind, RequestRecord, RequestStatus, Store, StoreError, TokenRecord, insert_request, request_by_id, select_tokens, token_record,
};
use crate::server::{Clock, to_the_second};

/// Added by schema version 4. A request that presents a voucher is stored already approved by it, so its operator has a keypair.
pub(super) const SCHEMA: &str = "
CREATE TABLE vouchers (
    id TEXT PRIMARY KEY,
    operator TEXT NOT NULL REFERENCES operators (handle),
    secret_hash TEXT NOT NULL UNIQUE,
    content TEXT NOT NULL,
    created INTEGER NOT NULL,
    expires INTEGER,
    max_tokens INTEGER CHECK (max_tokens >= 1),
    cancelled INTEGER
) STRICT;
CREATE INDEX vouchers_by_operator ON vouchers (operator, created);
ALTER TABLE requests ADD COLUMN presented_voucher_id TEXT REFERENCES vouchers (id);
ALTER TABLE requests ADD COLUMN voucher_hash TEXT;
ALTER TABLE requests ADD COLUMN voucher_id TEXT REFERENCES vouchers (id);
CREATE UNIQUE INDEX requests_by_voucher_hash ON requests (voucher_hash) WHERE voucher_hash IS NOT NULL;
CREATE UNIQUE INDEX requests_by_created_voucher ON requests (voucher_id) WHERE voucher_id IS NOT NULL;
CREATE INDEX requests_by_presented_voucher ON requests (presented_voucher_id);
CREATE INDEX requests_by_token ON requests (token_id);
";

/// A voucher, with how much of it is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoucherRecord {
    pub id: String,
    pub operator: String,
    /// The SHA-256 of the voucher's text, in lower-case hexadecimal.
    pub secret_hash: String,
    /// The terms and limits as they were approved, as JSON.
    pub content: String,
    pub created: i64,
    /// The last moment it can be used, whichever way that was given.
    pub expires: Option<i64>,
    pub max_tokens: Option<i64>,
    pub cancelled: Option<i64>,
    /// How many of its requests got a token, may still get one or were interrupted.
    pub used: i64,
    pub request_id: Option<String>,
    pub requested_by: Option<String>,
}

/// Why a voucher cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Cancelled,
    UsedUp,
    Expired,
}

impl VoucherRecord {
    /// Whether it can be used at `now`, or the first reason why not.
    pub fn usable(&self, now: i64) -> Result<(), Ended> {
        if self.cancelled.is_some() {
            Err(Ended::Cancelled)
        } else if self.max_tokens.is_some_and(|most| self.used >= most) {
            Err(Ended::UsedUp)
        } else if self.expires.is_some_and(|at| at < now) {
            Err(Ended::Expired)
        } else {
            Ok(())
        }
    }
}

/// Outcome of storing a request that presents a voucher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresentOutcome<T, E> {
    /// It is stored as claimed for the voucher's operator, and counts as a use.
    Claimed(T),
    /// The id is taken, by this request, and nothing was stored.
    Known(Box<RequestRecord>),
    /// The voucher cannot be used, and nothing was stored.
    Ended(Ended),
    NoVoucher,
    /// The request asks for something that the voucher does not allow, and nothing was stored.
    Refused(E),
}

/// Outcome of storing a voucher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreateOutcome<E> {
    Created(Box<VoucherRecord>),
    /// The operator has no keypair, and nothing was stored.
    NoKeypair,
    HashInUse,
    /// It does not conform, and nothing was stored.
    Refused(E),
}

pub enum ApproveOutcome<E> {
    Approved(Box<(RequestRecord, VoucherRecord)>),
    AlreadyDecided(Box<RequestRecord>),
    NotFound,
    NoKeypair,
    HashInUse,
    Refused(E),
}

/// Selects vouchers with how much of each is used. A denied request got no token, and one whose signing failed is gone.
const SELECT: &str = "
SELECT id, operator, secret_hash, content, created, expires, max_tokens, cancelled,
    (SELECT count(*) FROM requests WHERE presented_voucher_id = vouchers.id AND status IN ('issuing', 'approved', 'interrupted')) AS used,
    (SELECT id FROM requests WHERE voucher_id = vouchers.id) AS request_id,
    (SELECT json_extract(request, '$.requested-by') FROM requests WHERE voucher_id = vouchers.id) AS requested_by
FROM vouchers";

fn voucher_record(row: &Row<'_>) -> rusqlite::Result<VoucherRecord> {
    Ok(VoucherRecord {
        id: row.get("id")?,
        operator: row.get("operator")?,
        secret_hash: row.get("secret_hash")?,
        content: row.get("content")?,
        created: row.get("created")?,
        expires: row.get("expires")?,
        max_tokens: row.get("max_tokens")?,
        cancelled: row.get("cancelled")?,
        used: row.get("used")?,
        request_id: row.get("request_id")?,
        requested_by: row.get("requested_by")?,
    })
}

pub(super) fn by_id(connection: &Connection, id: &str) -> rusqlite::Result<Option<VoucherRecord>> {
    connection.query_row(&format!("{SELECT} WHERE id = ?1"), [id], voucher_record).optional()
}

/// A voucher hash cannot be reserved by two requests or approved for two vouchers.
pub(super) fn hash_in_use(connection: &Connection, hash: &str, own_request: Option<&str>) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM vouchers WHERE secret_hash = ?1) OR
                EXISTS(SELECT 1 FROM requests WHERE voucher_hash = ?1 AND id IS NOT ?2)",
        params![hash, own_request],
        |row| row.get(0),
    )
}

fn has_keypair(connection: &Connection, operator: &str) -> rusqlite::Result<bool> {
    connection.query_row("SELECT EXISTS (SELECT 1 FROM operators WHERE handle = ?1)", [operator], |row| row.get(0))
}

fn insert_voucher(connection: &Connection, record: &VoucherRecord) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO vouchers (id, operator, secret_hash, content, created, expires, max_tokens, cancelled)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            record.id,
            record.operator,
            record.secret_hash,
            record.content,
            record.created,
            record.expires,
            record.max_tokens,
            record.cancelled
        ],
    )?;
    Ok(())
}

/// A voucher and the tokens it produced, the first one first.
type WithTokens = (VoucherRecord, Vec<TokenRecord>);

fn with_tokens(connection: &Connection, voucher: VoucherRecord) -> rusqlite::Result<WithTokens> {
    let mut statement = connection.prepare(&format!(
        "{} WHERE id IN (SELECT token_id FROM requests WHERE presented_voucher_id = ?1) ORDER BY issued, id",
        select_tokens()
    ))?;
    let tokens = statement.query_map([&voucher.id], token_record)?.collect::<rusqlite::Result<_>>()?;
    Ok((voucher, tokens))
}

fn own_voucher(connection: &Connection, operator: &str, id: &str) -> rusqlite::Result<Option<WithTokens>> {
    let voucher = connection.query_row(&format!("{SELECT} WHERE operator = ?1 AND id = ?2"), [operator, id], voucher_record).optional()?;
    voucher.map(|voucher| with_tokens(connection, voucher)).transpose()
}

impl Store {
    /// Stores the voucher that `make` makes for `operator` at the time it is given, which is when the voucher is created.
    pub async fn create_voucher<E: Send + 'static>(
        &self,
        operator: &str,
        clock: &Clock,
        make: impl FnOnce(OffsetDateTime) -> Result<VoucherRecord, E> + Send + 'static,
    ) -> Result<CreateOutcome<E>, StoreError> {
        let (operator, clock) = (operator.to_owned(), clock.clone());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = match make(to_the_second(&clock)) {
                Ok(record) => record,
                Err(refused) => return Ok(CreateOutcome::Refused(refused)),
            };
            if !has_keypair(&transaction, &operator)? {
                return Ok(CreateOutcome::NoKeypair);
            }
            if hash_in_use(&transaction, &record.secret_hash, None)? {
                return Ok(CreateOutcome::HashInUse);
            }
            insert_voucher(&transaction, &record)?;
            transaction.commit()?;
            Ok(CreateOutcome::Created(Box::new(record)))
        })
        .await
    }

    /// Approves a pending voucher request and activates its hash in the same transaction.
    pub async fn approve_voucher<E: Send + 'static>(
        &self,
        operator: &str,
        id: &str,
        clock: &Clock,
        make: impl FnOnce(OffsetDateTime, String) -> Result<VoucherRecord, E> + Send + 'static,
    ) -> Result<ApproveOutcome<E>, StoreError> {
        let (operator, id, clock) = (operator.to_owned(), id.to_owned(), clock.clone());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(request) = request_by_id(&transaction, &id)? else { return Ok(ApproveOutcome::NotFound) };
            if request.kind != RequestKind::Voucher {
                return Ok(ApproveOutcome::NotFound);
            }
            if request.status != RequestStatus::Pending {
                return Ok(ApproveOutcome::AlreadyDecided(Box::new(request)));
            }
            // The HTTP handler checks template ownership on the immutable submission before calling this.
            let hash = request.voucher_hash.expect("a voucher request holds its hash");
            let record = match make(to_the_second(&clock), hash) {
                Ok(record) => record,
                Err(refused) => return Ok(ApproveOutcome::Refused(refused)),
            };
            if !has_keypair(&transaction, &operator)? {
                return Ok(ApproveOutcome::NoKeypair);
            }
            if hash_in_use(&transaction, &record.secret_hash, Some(&id))? {
                return Ok(ApproveOutcome::HashInUse);
            }
            insert_voucher(&transaction, &record)?;
            transaction.execute(
                "UPDATE requests SET status = 'approved', decided_by = ?2, decided_at = ?3, final_request = ?4, voucher_id = ?5
                 WHERE id = ?1",
                params![id, operator, record.created, record.content, record.id],
            )?;
            let request = request_by_id(&transaction, &id)?.expect("the transaction holds the approved request");
            let voucher = by_id(&transaction, &record.id)?.expect("the transaction holds the new voucher");
            transaction.commit()?;
            Ok(ApproveOutcome::Approved(Box::new((request, voucher))))
        })
        .await
    }

    /// Every voucher of `operator` with the tokens it produced, the most recently created first.
    pub async fn vouchers(&self, operator: &str) -> Result<Vec<WithTokens>, StoreError> {
        let operator = operator.to_owned();
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let vouchers = transaction
                .prepare(&format!("{SELECT} WHERE operator = ?1 ORDER BY created DESC, id"))?
                .query_map([operator], voucher_record)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            vouchers.into_iter().map(|voucher| with_tokens(&transaction, voucher)).collect()
        })
        .await
    }

    /// One of an operator's vouchers with the tokens it produced.
    pub async fn voucher(&self, operator: &str, id: &str) -> Result<Option<WithTokens>, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            own_voucher(&transaction, &operator, &id)
        })
        .await
    }

    /// Cancels one of an operator's vouchers, unless it is already cancelled, and with `revoke_tokens` revokes every token it produced. Both take effect or neither does. A token that is stored later than this finds the voucher cancelled. Returns `false` when the operator has no such voucher.
    pub async fn cancel_voucher(&self, operator: &str, id: &str, revoke_tokens: bool, clock: &Clock) -> Result<bool, StoreError> {
        let (operator, id, clock) = (operator.to_owned(), id.to_owned(), clock.clone());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let at = to_the_second(&clock).unix_timestamp();
            let found = transaction.execute(
                "UPDATE vouchers SET cancelled = coalesce(cancelled, ?3) WHERE operator = ?1 AND id = ?2",
                params![operator, id, at],
            )?;
            if found == 0 {
                return Ok(false);
            }
            if revoke_tokens {
                transaction.execute(
                    "UPDATE tokens SET revoked = ?2 \
                     WHERE revoked IS NULL AND id IN (SELECT token_id FROM requests WHERE presented_voucher_id = ?1)",
                    params![id, at],
                )?;
            }
            transaction.commit()?;
            Ok(true)
        })
        .await
    }

    /// Stores a request that presents the voucher whose text has this SHA-256, already claimed for the voucher's operator, whoever that is. `claim` makes it from the voucher at the time it is given, or refuses what it asks for.
    ///
    /// All of it is one transaction. A copy of the same submission that was stored first is found before the voucher that it may have used up, and the voucher is judged at the moment the use is reserved.
    pub async fn present_voucher<T: Send + 'static, E: Send + 'static>(
        &self,
        request_id: &str,
        secret_hash: String,
        clock: &Clock,
        claim: impl FnOnce(&VoucherRecord, OffsetDateTime) -> Result<(RequestRecord, T), E> + Send + 'static,
    ) -> Result<PresentOutcome<T, E>, StoreError> {
        let (request_id, clock) = (request_id.to_owned(), clock.clone());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(known) = request_by_id(&transaction, &request_id)? {
                return Ok(PresentOutcome::Known(Box::new(known)));
            }
            let voucher = transaction.query_row(&format!("{SELECT} WHERE secret_hash = ?1"), [secret_hash], voucher_record).optional()?;
            let Some(voucher) = voucher else { return Ok(PresentOutcome::NoVoucher) };
            let now = to_the_second(&clock);
            if let Err(ended) = voucher.usable(now.unix_timestamp()) {
                return Ok(PresentOutcome::Ended(ended));
            }
            let (record, claimed) = match claim(&voucher, now) {
                Ok(claimed) => claimed,
                Err(refused) => return Ok(PresentOutcome::Refused(refused)),
            };
            insert_request(&transaction, &record)?;
            transaction.commit()?;
            Ok(PresentOutcome::Claimed(claimed))
        })
        .await
    }
}
