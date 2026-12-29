//! The clients that are trusted: certificate authorities, and individual public keys.
//!
//! Public keys are kept as OpenSSH lines without a comment, and found by their fingerprint. Nothing here says whether a proof is good; [`crate::server::auth::clients`] does.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior, params};
use serde::Serialize;

use super::{Store, StoreError};

/// Added by schema version 5.
pub(super) const SCHEMA: &str = "
CREATE TABLE client_cas (
    id TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    url TEXT UNIQUE,
    public_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL UNIQUE,
    allowed_principals TEXT,
    last_fetched_at INTEGER,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
CREATE TABLE client_keys (
    id TEXT PRIMARY KEY,
    public_key TEXT NOT NULL,
    fingerprint TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'revoked')),
    label TEXT,
    created_at INTEGER NOT NULL,
    approved_by TEXT,
    approved_at INTEGER,
    revoked_by TEXT,
    revoked_at INTEGER
) STRICT;
";

/// A certificate authority whose user certificates are accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaRecord {
    pub id: String,
    pub label: String,
    /// Where its public key is fetched from, or `None` when it was pasted.
    pub url: Option<String>,
    /// The current public key.
    pub public_key: String,
    pub fingerprint: String,
    /// The only names it may give, or `None` when it may give any.
    pub allowed_principals: Option<Vec<String>>,
    /// When the public key was last fetched successfully.
    pub last_fetched_at: Option<i64>,
    pub created_by: String,
    pub created_at: i64,
}

impl CaRecord {
    /// Whether it may certify a client of this name.
    pub fn allows(&self, principal: &str) -> bool {
        self.allowed_principals.as_ref().is_none_or(|allowed| allowed.iter().any(|name| name == principal))
    }
}

/// Where an individual key stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyStatus {
    Pending,
    Approved,
    /// For good: the key can never enroll again.
    Revoked,
}

impl KeyStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            KeyStatus::Pending => "pending",
            KeyStatus::Approved => "approved",
            KeyStatus::Revoked => "revoked",
        }
    }
}

impl FromSql for KeyStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<KeyStatus> {
        let text = value.as_str()?;
        [KeyStatus::Pending, KeyStatus::Approved, KeyStatus::Revoked]
            .into_iter()
            .find(|status| status.as_str() == text)
            .ok_or(FromSqlError::InvalidType)
    }
}

/// An individual public key that enrolled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRecord {
    pub id: String,
    pub public_key: String,
    pub fingerprint: String,
    pub status: KeyStatus,
    /// The client's name, which is only a proposal while the key is pending.
    pub label: Option<String>,
    pub created_at: i64,
    pub approved_by: Option<String>,
    pub approved_at: Option<i64>,
    pub revoked_by: Option<String>,
    pub revoked_at: Option<i64>,
}

/// Outcome of enrolling a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnrollOutcome {
    Added(KeyRecord),
    /// The key is there already, and nothing changed.
    Known(KeyRecord),
    /// As many keys are pending as may be, and nothing was stored.
    Full,
}

/// Outcome of an operator's decision about a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    /// The key as it is now, or as it was when it was rejected.
    Done(KeyRecord),
    NotFound,
    /// The key does not stand where this decision can be made, and nothing changed.
    WrongState(KeyStatus),
}

/// Outcome of replacing an authority's public key with the one fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefreshOutcome {
    Refreshed(CaRecord),
    /// Another authority has that public key, and this one keeps its own.
    KeyInUse,
    /// The authority was removed meanwhile, and stays so.
    NotFound,
}

/// What is stored about the signer of a call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trust {
    /// The entry of the key that signed, whether a certificate came with it or not.
    pub key: Option<KeyRecord>,
    /// The authority that has the public key asked about.
    pub ca: Option<CaRecord>,
}

const CA_COLUMNS: &str = "id, label, url, public_key, fingerprint, allowed_principals, last_fetched_at, created_by, created_at";

fn ca_record(row: &Row<'_>) -> rusqlite::Result<CaRecord> {
    let allowed: Option<String> = row.get(5)?;
    // A restriction that cannot be read is an error, so that it never reads as none.
    let allowed = allowed.map(|names| serde_json::from_str(&names)).transpose();
    Ok(CaRecord {
        id: row.get(0)?,
        label: row.get(1)?,
        url: row.get(2)?,
        public_key: row.get(3)?,
        fingerprint: row.get(4)?,
        allowed_principals: allowed
            .map_err(|error| rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(error)))?,
        last_fetched_at: row.get(6)?,
        created_by: row.get(7)?,
        created_at: row.get(8)?,
    })
}

const KEY_COLUMNS: &str = "id, public_key, fingerprint, status, label, created_at, approved_by, approved_at, revoked_by, revoked_at";

fn key_record(row: &Row<'_>) -> rusqlite::Result<KeyRecord> {
    Ok(KeyRecord {
        id: row.get(0)?,
        public_key: row.get(1)?,
        fingerprint: row.get(2)?,
        status: row.get(3)?,
        label: row.get(4)?,
        created_at: row.get(5)?,
        approved_by: row.get(6)?,
        approved_at: row.get(7)?,
        revoked_by: row.get(8)?,
        revoked_at: row.get(9)?,
    })
}

fn ca_where(connection: &Connection, column: &str, value: &str) -> rusqlite::Result<Option<CaRecord>> {
    connection.query_row(&format!("SELECT {CA_COLUMNS} FROM client_cas WHERE {column} = ?1"), [value], ca_record).optional()
}

fn key_where(connection: &Connection, column: &str, value: &str) -> rusqlite::Result<Option<KeyRecord>> {
    connection.query_row(&format!("SELECT {KEY_COLUMNS} FROM client_keys WHERE {column} = ?1"), [value], key_record).optional()
}

/// Whether a statement failed because a value that has to be unique is there already.
fn is_conflict(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(ErrorCode::ConstraintViolation)
}

impl Store {
    /// Every trusted authority, the newest first.
    pub async fn client_cas(&self) -> Result<Vec<CaRecord>, StoreError> {
        self.run(|connection| {
            let mut statement = connection.prepare(&format!("SELECT {CA_COLUMNS} FROM client_cas ORDER BY created_at DESC, id"))?;
            let rows = statement.query_map([], ca_record)?;
            rows.collect()
        })
        .await
    }

    pub async fn client_ca(&self, id: &str) -> Result<Option<CaRecord>, StoreError> {
        let id = id.to_owned();
        self.run(move |connection| ca_where(connection, "id", &id)).await
    }

    /// Whether an authority has this URL.
    pub async fn is_client_ca_url(&self, url: &str) -> Result<bool, StoreError> {
        let url = url.to_owned();
        self.run(move |connection| Ok(ca_where(connection, "url", &url)?.is_some())).await
    }

    /// Trusts an authority. Returns `false`, and changes nothing, when another has its public key or its URL.
    pub async fn add_client_ca(&self, record: CaRecord) -> Result<bool, StoreError> {
        self.run(move |connection| {
            let allowed = record.allowed_principals.as_ref().map(|names| serde_json::json!(names).to_string());
            let added = connection.execute(
                &format!("INSERT INTO client_cas ({CA_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"),
                params![
                    record.id,
                    record.label,
                    record.url,
                    record.public_key,
                    record.fingerprint,
                    allowed,
                    record.last_fetched_at,
                    record.created_by,
                    record.created_at
                ],
            );
            match added {
                Ok(_) => Ok(true),
                Err(error) if is_conflict(&error) => Ok(false),
                Err(error) => Err(error),
            }
        })
        .await
    }

    /// Replaces the public key of the authority `id` with one that was fetched at `at`. It never adds an authority.
    pub async fn refresh_client_ca(&self, id: &str, public_key: &str, fingerprint: &str, at: i64) -> Result<RefreshOutcome, StoreError> {
        let (id, public_key, fingerprint) = (id.to_owned(), public_key.to_owned(), fingerprint.to_owned());
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if ca_where(&transaction, "fingerprint", &fingerprint)?.is_some_and(|other| other.id != id) {
                // It may be the authority itself that is gone, which counts first.
                return Ok(if ca_where(&transaction, "id", &id)?.is_some() { RefreshOutcome::KeyInUse } else { RefreshOutcome::NotFound });
            }
            transaction.execute(
                "UPDATE client_cas SET public_key = ?2, fingerprint = ?3, last_fetched_at = ?4 WHERE id = ?1",
                params![id, public_key, fingerprint, at],
            )?;
            let record = ca_where(&transaction, "id", &id)?;
            transaction.commit()?;
            Ok(record.map_or(RefreshOutcome::NotFound, RefreshOutcome::Refreshed))
        })
        .await
    }

    /// Ends the trust in an authority. Returns whether it was there.
    pub async fn delete_client_ca(&self, id: &str) -> Result<bool, StoreError> {
        let id = id.to_owned();
        self.run(move |connection| Ok(connection.execute("DELETE FROM client_cas WHERE id = ?1", [id])? == 1)).await
    }

    /// What is stored about the key with the fingerprint `key` and the authority whose public key has the fingerprint `ca`, from one snapshot.
    pub async fn client_trust(&self, key: &str, ca: Option<&str>) -> Result<Trust, StoreError> {
        let (key, ca) = (key.to_owned(), ca.map(str::to_owned));
        self.run(move |connection| {
            let transaction = connection.transaction()?;
            let key = key_where(&transaction, "fingerprint", &key)?;
            let ca = match ca {
                Some(ca) => ca_where(&transaction, "fingerprint", &ca)?,
                None => None,
            };
            Ok(Trust { key, ca })
        })
        .await
    }

    /// Every key that enrolled and was not rejected, the newest first.
    pub async fn client_keys(&self) -> Result<Vec<KeyRecord>, StoreError> {
        self.run(|connection| {
            let mut statement = connection.prepare(&format!("SELECT {KEY_COLUMNS} FROM client_keys ORDER BY created_at DESC, id"))?;
            let rows = statement.query_map([], key_record)?;
            rows.collect()
        })
        .await
    }

    /// Stores a pending key, unless the key is there already or `most` are pending.
    pub async fn enroll_client_key(&self, record: KeyRecord, most: i64) -> Result<EnrollOutcome, StoreError> {
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(known) = key_where(&transaction, "fingerprint", &record.fingerprint)? {
                return Ok(EnrollOutcome::Known(known));
            }
            let pending: i64 = transaction.query_row("SELECT count(*) FROM client_keys WHERE status = 'pending'", [], |row| row.get(0))?;
            if pending >= most {
                return Ok(EnrollOutcome::Full);
            }
            transaction.execute(
                "INSERT INTO client_keys (id, public_key, fingerprint, status, label, created_at) VALUES (?1, ?2, ?3, 'pending', ?4, ?5)",
                params![record.id, record.public_key, record.fingerprint, record.label, record.created_at],
            )?;
            let added = key_where(&transaction, "id", &record.id)?;
            transaction.commit()?;
            Ok(added.map_or(EnrollOutcome::Full, EnrollOutcome::Added))
        })
        .await
    }

    /// Approves a pending key as the client `label`.
    pub async fn approve_client_key(&self, id: &str, label: &str, operator: &str, at: i64) -> Result<KeyOutcome, StoreError> {
        let (label, operator) = (label.to_owned(), operator.to_owned());
        self.decide_client_key(id, &[KeyStatus::Pending], move |connection, id| {
            connection.execute(
                "UPDATE client_keys SET status = 'approved', label = ?2, approved_by = ?3, approved_at = ?4 WHERE id = ?1",
                params![id, label, operator, at],
            )
        })
        .await
    }

    /// Forgets a pending key, which can then enroll again.
    pub async fn reject_client_key(&self, id: &str) -> Result<KeyOutcome, StoreError> {
        self.decide_client_key(id, &[KeyStatus::Pending], |connection, id| {
            connection.execute("DELETE FROM client_keys WHERE id = ?1", [id])
        })
        .await
    }

    /// Revokes an approved key for good. One that is revoked already stays as it is.
    pub async fn revoke_client_key(&self, id: &str, operator: &str, at: i64) -> Result<KeyOutcome, StoreError> {
        let operator = operator.to_owned();
        self.decide_client_key(id, &[KeyStatus::Approved, KeyStatus::Revoked], move |connection, id| {
            connection.execute(
                "UPDATE client_keys SET status = 'revoked', revoked_by = ?2, revoked_at = ?3 WHERE id = ?1 AND status = 'approved'",
                params![id, operator, at],
            )
        })
        .await
    }

    async fn decide_client_key(
        &self,
        id: &str,
        from: &'static [KeyStatus],
        decide: impl FnOnce(&Connection, &str) -> rusqlite::Result<usize> + Send + 'static,
    ) -> Result<KeyOutcome, StoreError> {
        let id = id.to_owned();
        self.run(move |connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(before) = key_where(&transaction, "id", &id)? else { return Ok(KeyOutcome::NotFound) };
            if !from.contains(&before.status) {
                return Ok(KeyOutcome::WrongState(before.status));
            }
            decide(&transaction, &id)?;
            let after = key_where(&transaction, "id", &id)?;
            transaction.commit()?;
            Ok(KeyOutcome::Done(after.unwrap_or(before)))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        (dir, store)
    }

    fn key(id: &str, fingerprint: &str) -> KeyRecord {
        KeyRecord {
            id: id.to_owned(),
            public_key: format!("ssh-ed25519 {fingerprint}"),
            fingerprint: fingerprint.to_owned(),
            status: KeyStatus::Pending,
            label: None,
            created_at: 1,
            approved_by: None,
            approved_at: None,
            revoked_by: None,
            revoked_at: None,
        }
    }

    fn ca(id: &str, fingerprint: &str, url: Option<&str>) -> CaRecord {
        CaRecord {
            id: id.to_owned(),
            label: "CA".to_owned(),
            url: url.map(str::to_owned),
            public_key: format!("ssh-ed25519 {fingerprint}"),
            fingerprint: fingerprint.to_owned(),
            allowed_principals: None,
            last_fetched_at: url.map(|_| 1),
            created_by: "alice".to_owned(),
            created_at: 1,
        }
    }

    #[tokio::test]
    async fn a_key_enrolls_once_while_there_is_room_and_a_revoked_one_never_again() {
        let (dir, store) = store();
        assert!(matches!(store.enroll_client_key(key("k1", "one"), 2).await.unwrap(), EnrollOutcome::Added(_)));
        assert_eq!(store.enroll_client_key(key("k2", "one"), 2).await.unwrap(), EnrollOutcome::Known(key("k1", "one")));
        assert!(matches!(store.enroll_client_key(key("k3", "two"), 2).await.unwrap(), EnrollOutcome::Added(_)));
        assert_eq!(store.enroll_client_key(key("k4", "three"), 2).await.unwrap(), EnrollOutcome::Full);
        assert!(matches!(store.enroll_client_key(key("k5", "one"), 2).await.unwrap(), EnrollOutcome::Known(_)), "also when it is full");

        // Only an approved key takes no room, and only an approved one is revoked.
        assert_eq!(store.revoke_client_key("k1", "alice", 5).await.unwrap(), KeyOutcome::WrongState(KeyStatus::Pending));
        let KeyOutcome::Done(approved) = store.approve_client_key("k1", "build-box", "alice", 5).await.unwrap() else { panic!() };
        assert_eq!((approved.status, approved.label.as_deref(), approved.approved_at), (KeyStatus::Approved, Some("build-box"), Some(5)));
        assert_eq!(store.approve_client_key("k1", "other", "bob", 6).await.unwrap(), KeyOutcome::WrongState(KeyStatus::Approved));
        assert_eq!(store.reject_client_key("k1").await.unwrap(), KeyOutcome::WrongState(KeyStatus::Approved));
        assert!(matches!(store.enroll_client_key(key("k6", "three"), 2).await.unwrap(), EnrollOutcome::Added(_)));

        let KeyOutcome::Done(revoked) = store.revoke_client_key("k1", "alice", 7).await.unwrap() else { panic!() };
        assert_eq!(store.revoke_client_key("k1", "bob", 8).await.unwrap(), KeyOutcome::Done(revoked.clone()));
        assert_eq!((revoked.revoked_by.as_deref(), revoked.revoked_at), (Some("alice"), Some(7)));
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.enroll_client_key(key("k7", "one"), 9).await.unwrap(), EnrollOutcome::Known(revoked));

        // A rejected one is forgotten, and enrolls again under another id, which the old decision does not reach.
        assert!(matches!(store.reject_client_key("k3").await.unwrap(), KeyOutcome::Done(_)));
        assert!(matches!(store.enroll_client_key(key("k8", "two"), 9).await.unwrap(), EnrollOutcome::Added(_)));
        assert_eq!(store.approve_client_key("k3", "x", "alice", 9).await.unwrap(), KeyOutcome::NotFound);
    }

    #[tokio::test]
    async fn two_authorities_share_neither_a_key_nor_a_url_and_a_refresh_restores_none_that_was_removed() {
        let (_dir, store) = store();
        assert!(store.add_client_ca(ca("a", "one", Some("https://a.example.com/"))).await.unwrap());
        assert!(!store.add_client_ca(ca("b", "one", None)).await.unwrap());
        assert!(!store.add_client_ca(ca("c", "two", Some("https://a.example.com/"))).await.unwrap());
        assert!(store.add_client_ca(ca("d", "two", None)).await.unwrap());
        assert!(store.add_client_ca(ca("e", "three", None)).await.unwrap(), "pasted ones have no URL in common");

        let refreshed = store.refresh_client_ca("a", "ssh-ed25519 four", "four", 9).await.unwrap();
        let RefreshOutcome::Refreshed(record) = refreshed else { panic!("{refreshed:?}") };
        assert_eq!((record.fingerprint.as_str(), record.last_fetched_at), ("four", Some(9)));
        assert_eq!(store.client_trust("x", Some("one")).await.unwrap(), Trust::default(), "only the new key counts");
        assert_eq!(store.refresh_client_ca("a", "ssh-ed25519 two", "two", 10).await.unwrap(), RefreshOutcome::KeyInUse);
        assert_eq!(store.client_ca("a").await.unwrap(), Some(record));

        assert!(store.delete_client_ca("a").await.unwrap());
        assert!(!store.delete_client_ca("a").await.unwrap());
        for fingerprint in ["five", "two"] {
            assert_eq!(store.refresh_client_ca("a", "ssh-ed25519 x", fingerprint, 11).await.unwrap(), RefreshOutcome::NotFound);
        }
        assert_eq!(store.client_ca("a").await.unwrap(), None);
    }
}
