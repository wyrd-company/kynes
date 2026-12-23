//! SQLite storage for operators, tokens and grant names: one file, `kynes.db`, in the state directory.
//!
//! The schema is created when the file is new, and there are no migrations. Times are Unix seconds. Every call runs on a blocking thread, one at a time.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

/// The database's file name in the state directory.
pub const FILE_NAME: &str = "kynes.db";

/// The grant names a new database offers.
pub const DEFAULT_GRANT_NAMES: [&str; 2] = ["merge", "release"];

/// The schema this version writes, kept in SQLite's `user_version`.
const SCHEMA_VERSION: i64 = 1;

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
}

const TOKEN_COLUMNS: &str = "id, operator, label, subject, request, token, revocation_id, issued, expires, revoked";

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
    })
}

/// The service's database.
#[derive(Clone)]
pub struct Store {
    connection: Arc<Mutex<Connection>>,
    path: PathBuf,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store").field("path", &self.path).finish_non_exhaustive()
    }
}

impl Store {
    /// Opens `kynes.db` in `state_dir`, creating the directory and the schema when they are new, and checks that the database can be written.
    pub fn open(state_dir: &Path) -> Result<Store, StoreError> {
        let unusable = |error: &dyn fmt::Display| StoreError(format!("the state directory {} is not usable: {error}", state_dir.display()));
        if state_dir.exists() && !state_dir.is_dir() {
            return Err(unusable(&"it is not a directory"));
        }
        std::fs::create_dir_all(state_dir).map_err(|error| unusable(&error))?;
        let path = state_dir.join(FILE_NAME);
        let mut connection = Connection::open(&path).map_err(|error| unusable(&error))?;
        connection.busy_timeout(Duration::from_secs(5)).map_err(|error| unusable(&error))?;
        connection.pragma_update(None, "foreign_keys", true).map_err(|error| unusable(&error))?;
        prepare(&mut connection).map_err(|error| unusable(&error))?;
        Ok(Store { connection: Arc::new(Mutex::new(connection)), path })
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
        self.run(move |connection| {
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
        })
        .await
    }

    /// An operator's tokens, the most recently issued first: every one, or with `live_at` only those neither revoked nor expired at that time.
    pub async fn tokens(&self, operator: &str, live_at: Option<i64>) -> Result<Vec<TokenRecord>, StoreError> {
        let operator = operator.to_owned();
        self.run(move |connection| {
            let mut statement = connection.prepare(&format!(
                "SELECT {TOKEN_COLUMNS} FROM tokens WHERE operator = ?1 \
                 AND (?2 IS NULL OR (revoked IS NULL AND (expires IS NULL OR expires >= ?2))) \
                 ORDER BY issued DESC, id"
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
                .query_row(
                    &format!("SELECT {TOKEN_COLUMNS} FROM tokens WHERE operator = ?1 AND id = ?2"),
                    params![operator, id],
                    token_record,
                )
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
                .query_row(
                    &format!("SELECT {TOKEN_COLUMNS} FROM tokens WHERE operator = ?1 AND id = ?2"),
                    params![operator, id],
                    token_record,
                )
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
}

fn write_grant_names(connection: &Connection, names: &[impl AsRef<str>]) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM grant_names", [])?;
    let mut insert = connection.prepare("INSERT INTO grant_names (position, name) VALUES (?1, ?2)")?;
    for (position, name) in names.iter().enumerate() {
        insert.execute(params![position as i64, name.as_ref()])?;
    }
    Ok(())
}

/// Creates the schema in a new database, refuses one this version did not write, and proves the database can be written: setting `user_version` takes the write lock and writes the file's header.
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
            write_grant_names(&transaction, &DEFAULT_GRANT_NAMES).map_err(|error| error.to_string())?;
        }
        SCHEMA_VERSION => {}
        other => return Err(format!("{FILE_NAME} has schema version {other}, which this version of Kynes does not read")),
    }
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
}
