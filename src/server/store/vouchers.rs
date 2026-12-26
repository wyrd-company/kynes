//! Vouchers, and the requests that present them.
//!
//! A voucher's text is never here: it is found by its SHA-256. How much of it is used is no column, but a count of the requests that presented it, taken in the transaction that adds the next one.

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::{RequestRecord, Store, StoreError, TokenRecord, insert_request, request_by_id, select_tokens, token_record};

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

/// What there is for a submission that presents a voucher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookUp {
    /// The request itself, which an earlier copy of the submission stored.
    Known(Box<RequestRecord>),
    /// The voucher, whoever its operator is.
    Voucher(Box<VoucherRecord>),
    NoVoucher,
}

/// Outcome of storing a request that presents a voucher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresentOutcome {
    /// It is stored as claimed for the voucher's operator, and counts as a use.
    Claimed,
    /// The id is taken, by this request, and nothing was stored.
    Known(Box<RequestRecord>),
    /// The voucher cannot be used, and nothing was stored.
    Refused(Ended),
}

/// Selects vouchers with how much of each is used. A denied request got no token, and one whose signing failed is gone.
const SELECT: &str = "
SELECT id, operator, secret_hash, content, created, expires, max_tokens, cancelled,
    (SELECT count(*) FROM requests WHERE presented_voucher_id = vouchers.id AND status IN ('issuing', 'approved', 'interrupted')) AS used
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
    })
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
    pub async fn add_voucher(&self, record: VoucherRecord) -> Result<(), StoreError> {
        self.run(move |connection| {
            connection.execute(
                "INSERT INTO vouchers (id, operator, secret_hash, content, created, expires, max_tokens, cancelled) \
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

    /// The request with this id or, while there is none, the voucher whose text has this SHA-256. Both are read at one moment, so a voucher that the request itself has used up is never taken for one that ended before it.
    pub async fn look_up_voucher(&self, request_id: &str, secret_hash: String) -> Result<LookUp, StoreError> {
        let request_id = request_id.to_owned();
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            if let Some(known) = request_by_id(&transaction, &request_id)? {
                return Ok(LookUp::Known(Box::new(known)));
            }
            let voucher = transaction.query_row(&format!("{SELECT} WHERE secret_hash = ?1"), [secret_hash], voucher_record).optional()?;
            Ok(voucher.map_or(LookUp::NoVoucher, |voucher| LookUp::Voucher(Box::new(voucher))))
        })
        .await
    }

    /// Cancels one of an operator's vouchers at `at`, unless it is already cancelled, and with `revoke_tokens` revokes every token it produced. Both take effect or neither does. A token that is stored later than this finds the voucher cancelled.
    pub async fn cancel_voucher(&self, operator: &str, id: &str, revoke_tokens: bool, at: i64) -> Result<Option<WithTokens>, StoreError> {
        let (operator, id) = (operator.to_owned(), id.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let found = transaction.execute(
                "UPDATE vouchers SET cancelled = coalesce(cancelled, ?3) WHERE operator = ?1 AND id = ?2",
                params![operator, id, at],
            )?;
            if found == 0 {
                return Ok(None);
            }
            if revoke_tokens {
                transaction.execute(
                    "UPDATE tokens SET revoked = ?2 \
                     WHERE revoked IS NULL AND id IN (SELECT token_id FROM requests WHERE presented_voucher_id = ?1)",
                    params![id, at],
                )?;
            }
            let cancelled = own_voucher(&transaction, &operator, &id)?;
            transaction.commit()?;
            Ok(cancelled)
        })
        .await
    }

    /// Stores a request that presents a voucher, already claimed for its operator, when the voucher can be used at `now`.
    pub async fn present_voucher(&self, record: RequestRecord, now: i64) -> Result<PresentOutcome, StoreError> {
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(known) = request_by_id(&transaction, &record.id)? {
                return Ok(PresentOutcome::Known(Box::new(known)));
            }
            let voucher = transaction.query_row(&format!("{SELECT} WHERE id = ?1"), [&record.presented_voucher_id], voucher_record)?;
            if let Err(ended) = voucher.usable(now) {
                return Ok(PresentOutcome::Refused(ended));
            }
            insert_request(&transaction, &record)?;
            transaction.commit()?;
            Ok(PresentOutcome::Claimed)
        })
        .await
    }
}
