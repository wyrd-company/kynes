//! Key custody: creating an operator keypair and signing a token request for an operator.
//!
//! [`Custody`] is the seam for keeping private keys outside the service. Signing is one of its operations, so [`crate::token::issue`] is called only inside an implementation of it, and no other module handles a private key. A private key never appears in a response, a log line or the database.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::{Mutex, PoisonError};

use reqwest::Method;
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::config::KeyCustody;
use crate::config::secret::SecretString;
use crate::config::vault::{VaultClient, VaultConnection};
use crate::token::{self, PrivateKey, PublicKey, RequestError, Token, TokenRequest};

/// A future that a [`Custody`] returns.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Keeps operators' private keys and signs with them.
pub trait Custody: Send + Sync {
    /// Creates a keypair for `operator`, keeps its private key and returns its public key. When a private key is already kept for the operator, it is kept as it is and its public key returned: a key is never replaced, because tokens signed with it would stop verifying, and an earlier creation may have stopped before the service recorded the public key.
    fn create<'a>(&'a self, operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>>;

    /// Signs `request` for `operator` at `now` with the operator's private key.
    fn sign<'a>(&'a self, operator: &'a str, request: &'a TokenRequest, now: OffsetDateTime) -> BoxFuture<'a, Result<Token, SignError>>;

    /// Checks that the keys can be reached, for start-up.
    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>>;
}

/// The keys could not be reached, read or written.
#[derive(Debug)]
pub struct CustodyError(pub String);

impl fmt::Display for CustodyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CustodyError {}

/// Why a token was not signed.
#[derive(Debug)]
pub enum SignError {
    /// The operator has no private key.
    NoKeypair,
    /// The request does not conform, or Biscuit could not sign it.
    Request(RequestError),
    Custody(CustodyError),
}

impl fmt::Display for SignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignError::NoKeypair => f.write_str("the operator has no keypair"),
            SignError::Request(error) => error.fmt(f),
            SignError::Custody(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SignError {}

/// Keys kept in memory, for tests. They are lost when the service stops.
#[derive(Default)]
pub struct Memory {
    keys: Mutex<HashMap<String, PrivateKey>>,
}

impl Memory {
    pub fn new() -> Memory {
        Memory::default()
    }

    /// The private key kept for `operator`, so a test can show that it appears nowhere else.
    pub fn private_key(&self, operator: &str) -> Option<PrivateKey> {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner).get(operator).cloned()
    }
}

impl Custody for Memory {
    fn create<'a>(&'a self, operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>> {
        Box::pin(async move {
            let mut keys = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
            // A private key's default is a new random Ed25519 key.
            Ok(keys.entry(operator.to_owned()).or_default().public())
        })
    }

    fn sign<'a>(&'a self, operator: &'a str, request: &'a TokenRequest, now: OffsetDateTime) -> BoxFuture<'a, Result<Token, SignError>> {
        Box::pin(async move {
            let key = self.private_key(operator).ok_or(SignError::NoKeypair)?;
            token::issue(request, operator, &key, now).map_err(SignError::Request)
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>> {
        Box::pin(async { Ok(()) })
    }
}

/// The field of the KV secret that holds the private key.
const PRIVATE_KEY_FIELD: &str = "private-key";

/// Keys kept in OpenBao's KV version 2 store at `<mount>/<path-prefix>/operators/<handle>`, read back for each signature and never cached. Each operation authenticates afresh, so a rotated credential is picked up.
pub struct OpenBao {
    vault: VaultConnection,
    custody: KeyCustody,
}

impl OpenBao {
    pub fn new(vault: VaultConnection, custody: KeyCustody) -> OpenBao {
        OpenBao { vault, custody }
    }

    fn path(&self, operator: &str) -> String {
        format!("{}/operators/{operator}", self.custody.path_prefix)
    }

    fn describe(&self, operator: &str) -> String {
        format!("{}/{} in OpenBao at {}", self.custody.mount, self.path(operator), self.vault.address)
    }

    async fn connect(&self) -> Result<(VaultClient, Option<SecretString>), CustodyError> {
        let client = self.vault.client().map_err(|error| CustodyError(error.0))?;
        let token = client.login().await.map_err(|error| CustodyError(error.0))?;
        Ok((client, token))
    }

    async fn read(&self, client: &VaultClient, token: Option<&SecretString>, operator: &str) -> Result<Option<PrivateKey>, CustodyError> {
        let Some(data) = client.get_kv(token, &self.custody.mount, &self.path(operator)).await.map_err(|error| CustodyError(error.0))?
        else {
            return Ok(None);
        };
        // The parse error is not shown: it could quote the stored text.
        let key = data.get(PRIVATE_KEY_FIELD).and_then(Value::as_str).and_then(|text| PrivateKey::from_str(text).ok());
        match key {
            Some(key) => Ok(Some(key)),
            None => Err(CustodyError(format!("{} holds no Biscuit private key in `{PRIVATE_KEY_FIELD}`", self.describe(operator)))),
        }
    }
}

impl Custody for OpenBao {
    fn create<'a>(&'a self, operator: &'a str) -> BoxFuture<'a, Result<PublicKey, CustodyError>> {
        Box::pin(async move {
            let (client, token) = self.connect().await?;
            if let Some(key) = self.read(&client, token.as_ref(), operator).await? {
                return Ok(key.public());
            }
            let key = PrivateKey::new();
            let data = json!({ PRIVATE_KEY_FIELD: key.to_prefixed_string() });
            // Check-and-set 0 writes only when no key exists, so two creations at once keep one key.
            let written = client.put_kv(token.as_ref(), &self.custody.mount, &self.path(operator), data, Some(0)).await;
            if let Err(error) = written {
                return match self.read(&client, token.as_ref(), operator).await? {
                    Some(kept) => Ok(kept.public()),
                    None => Err(CustodyError(error.0)),
                };
            }
            Ok(key.public())
        })
    }

    fn sign<'a>(&'a self, operator: &'a str, request: &'a TokenRequest, now: OffsetDateTime) -> BoxFuture<'a, Result<Token, SignError>> {
        Box::pin(async move {
            let (client, token) = self.connect().await.map_err(SignError::Custody)?;
            let key = self.read(&client, token.as_ref(), operator).await.map_err(SignError::Custody)?.ok_or(SignError::NoKeypair)?;
            token::issue(request, operator, &key, now).map_err(SignError::Request)
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), CustodyError>> {
        Box::pin(async move {
            let (client, token) = self.connect().await?;
            client.request(Method::GET, "auth/token/lookup-self", token.as_ref(), None).await.map_err(|error| CustodyError(error.0))?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::{Identity, Kind};

    fn request() -> TokenRequest {
        TokenRequest {
            label: "a label".to_owned(),
            subject: Identity::new(Kind::Other, "x").unwrap(),
            operator_choice: None,
            grants: Vec::new(),
            directives: Vec::new(),
            expires: None,
        }
    }

    #[tokio::test]
    async fn memory_custody_keeps_one_key_for_each_operator_and_signs_with_it() {
        let custody = Memory::new();
        let first = custody.create("alice").await.unwrap();
        assert_eq!(custody.create("alice").await.unwrap(), first, "a key is never replaced");
        assert_ne!(custody.create("bob").await.unwrap(), first);

        let now = OffsetDateTime::now_utc();
        let signed = custody.sign("alice", &request(), now).await.unwrap();
        let keys = |operator: &str| (operator == "alice").then_some(first);
        let context = token::Context { now, keys: &keys, revoked: Some(Default::default()), holder: None, asked: Vec::new() };
        assert!(token::verify(signed.as_str(), &context).valid);
        assert!(matches!(custody.sign("carol", &request(), now).await, Err(SignError::NoKeypair)));
    }
}
