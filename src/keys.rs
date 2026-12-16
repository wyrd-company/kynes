//! An operator's public key and the revoked list: pinned keys from configuration, then the service's public endpoints.
//!
//! This is the seam the architecture names for "the verifier trusts the
//! service for public keys". The rules are those of "Public keys and
//! revocation" in `docs/specifications/command-line.yml`: a pinned key wins
//! over the service's; the revoked list is fetched on every call unless the
//! client is offline; and, without `--offline`, a service that cannot be
//! reached is an error even when the key is pinned, because a revoked token
//! would otherwise read as the operator's word.

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

use reqwest::{StatusCode, Url};
use serde::Deserialize;

use crate::config::ClientConfig;
use crate::token::PublicKey;

/// How long one request to the service may take.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What a verifier needs from outside the token for one operator.
#[derive(Clone, Debug)]
pub struct Lookup {
    /// The operator's public key, or `None` when neither the configuration
    /// nor the service knows one.
    pub key: Option<PublicKey>,
    /// The revocation identifiers in lower-case hexadecimal, or `None` when
    /// the client is offline and revocation is not checked.
    pub revoked: Option<HashSet<String>>,
    /// Where the key came from.
    pub key_source: Option<KeySource>,
}

/// Where an operator's public key came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeySource {
    /// The configuration's `pinned-keys`.
    Pinned,
    /// The service's public endpoint.
    Service(Url),
}

/// Why the lookup could not be made. Each is the command line's exit code 3,
/// except [`KeysError::Configuration`], which is 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeysError {
    /// Offline, and the operator's key is not pinned.
    NotPinned { operator: String },
    /// The service did not answer, or did not answer as the HTTP
    /// specification says.
    Unreachable { url: String, detail: String },
    /// The configuration cannot be used: a pinned key that is not a key, or
    /// no service URL while online.
    Configuration(String),
}

impl fmt::Display for KeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeysError::NotPinned { operator } => write!(
                f,
                "the public key of operator {operator} is not pinned, and offline mode makes no network call; \
                 add it under pinned-keys in client.yml, or drop --offline"
            ),
            KeysError::Unreachable { url, detail } => write!(
                f,
                "cannot check the token: the Kynes service at {url} did not answer ({detail}); \
                 check service-url, or pass --offline to verify with pinned keys and no revocation check"
            ),
            KeysError::Configuration(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for KeysError {}

/// Finds `operator`'s public key and the revoked list as `config` says.
pub async fn lookup(config: &ClientConfig, operator: &str) -> Result<Lookup, KeysError> {
    let pinned = match config.pinned_keys.get(operator) {
        Some(text) => Some(parse_key(text).ok_or_else(|| {
            KeysError::Configuration(format!("pinned-keys.{operator}: {text:?} is not an Ed25519 public key in the ed25519/<hex> form"))
        })?),
        None => None,
    };
    if config.offline {
        return match pinned {
            Some(key) => Ok(Lookup { key: Some(key), revoked: None, key_source: Some(KeySource::Pinned) }),
            None => Err(KeysError::NotPinned { operator: operator.to_owned() }),
        };
    }
    let Some(base) = &config.service_url else {
        return Err(KeysError::Configuration(
            "service-url is not set: set it in client.yml, KYNES_SERVICE_URL or --service-url, or pass --offline".to_owned(),
        ));
    };
    let service = Service::new(base)?;
    let revoked = service.revocations().await?;
    let (key, key_source) = match pinned {
        Some(key) => (Some(key), Some(KeySource::Pinned)),
        None => match service.operator(operator).await? {
            Some(key) => (Some(key), Some(KeySource::Service(service.url(&format!("api/public/operators/{operator}"))))),
            None => (None, None),
        },
    };
    Ok(Lookup { key, revoked: Some(revoked), key_source })
}

/// Parses a public key written `ed25519/<64 lower-case hex digits>`.
pub fn parse_key(text: &str) -> Option<PublicKey> {
    let hex = text.strip_prefix("ed25519/")?;
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) {
        return None;
    }
    text.parse().ok()
}

/// The service's public endpoints.
struct Service {
    http: reqwest::Client,
    base: Url,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct OperatorKey {
    operator: String,
    public_key: String,
}

#[derive(Deserialize)]
struct Revocations {
    revoked: Vec<String>,
}

impl Service {
    fn new(base: &Url) -> Result<Service, KeysError> {
        crate::config::vault::ensure_tls_provider();
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent(concat!("kynes/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| KeysError::Unreachable { url: base.to_string(), detail: error.to_string() })?;
        Ok(Service { http, base: base.clone() })
    }

    /// `path` under the service URL, which may itself have a path.
    fn url(&self, path: &str) -> Url {
        let mut url = self.base.clone();
        let prefix = url.path().trim_end_matches('/').to_owned();
        url.set_path(&format!("{prefix}/{path}"));
        url.set_query(None);
        url.set_fragment(None);
        url
    }

    /// GETs `path` and returns its status and body.
    async fn get(&self, path: &str) -> Result<(StatusCode, Vec<u8>, Url), KeysError> {
        let url = self.url(path);
        let unreachable = |detail: String| KeysError::Unreachable { url: url.to_string(), detail };
        let response = self.http.get(url.clone()).header("Accept", "application/json").send().await.map_err(|error| {
            let mut detail = error.to_string();
            let mut source = std::error::Error::source(&error);
            while let Some(cause) = source {
                detail.push_str(&format!(": {cause}"));
                source = cause.source();
            }
            unreachable(detail)
        })?;
        let status = response.status();
        let body = response.bytes().await.map_err(|error| unreachable(error.to_string()))?;
        Ok((status, body.to_vec(), url))
    }

    async fn revocations(&self) -> Result<HashSet<String>, KeysError> {
        let (status, body, url) = self.get("api/public/revocations").await?;
        let unexpected = |detail: String| KeysError::Unreachable { url: url.to_string(), detail };
        if status != StatusCode::OK {
            return Err(unexpected(format!("it answered {status}")));
        }
        let list: Revocations =
            serde_json::from_slice(&body).map_err(|error| unexpected(format!("the revoked list does not parse: {error}")))?;
        Ok(list.revoked.into_iter().map(|id| id.to_ascii_lowercase()).collect())
    }

    async fn operator(&self, operator: &str) -> Result<Option<PublicKey>, KeysError> {
        let (status, body, url) = self.get(&format!("api/public/operators/{operator}")).await?;
        let unexpected = |detail: String| KeysError::Unreachable { url: url.to_string(), detail };
        match status {
            StatusCode::NOT_FOUND => return Ok(None),
            StatusCode::OK => {}
            _ => return Err(unexpected(format!("it answered {status}"))),
        }
        let answer: OperatorKey =
            serde_json::from_slice(&body).map_err(|error| unexpected(format!("the operator's key does not parse: {error}")))?;
        if answer.operator != operator {
            return Err(unexpected(format!("it answered for operator {:?} when asked for {operator}", answer.operator)));
        }
        parse_key(&answer.public_key)
            .map(Some)
            .ok_or_else(|| unexpected(format!("{:?} is not an Ed25519 public key in the ed25519/<hex> form", answer.public_key)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_key_is_ed25519_and_64_lower_case_hex_digits() {
        let key = crate::token::PrivateKey::new().public();
        let text = key.to_string();
        assert!(text.starts_with("ed25519/"), "{text}");
        assert_eq!(parse_key(&text), Some(key));
        for bad in [text.to_uppercase(), text.replace("ed25519/", "secp256r1/"), text[..text.len() - 2].to_owned(), "ed25519/".to_owned()] {
            assert_eq!(parse_key(&bad), None, "{bad}");
        }
    }

    #[test]
    fn a_service_url_with_a_path_keeps_it() {
        let service = Service::new(&Url::parse("https://example.com/kynes/?x=1").unwrap()).unwrap();
        assert_eq!(service.url("api/public/revocations").as_str(), "https://example.com/kynes/api/public/revocations");
        let service = Service::new(&Url::parse("https://example.com").unwrap()).unwrap();
        assert_eq!(service.url("api/public/revocations").as_str(), "https://example.com/api/public/revocations");
    }
}
