//! Reaching OpenBao: its address, which may be a Unix socket, the client
//! built strictly from the configuration, authentication, and reading a KV
//! version 2 secret.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::{Method, Url};
use serde_json::Value;

use super::layer::clean;
use super::secret::{REDACTED, Secret, SecretError, SecretString};

/// `text` with a URL's user name and password replaced by `<redacted>`, for
/// a message or `config show`. Other text is returned as it is.
pub(super) fn hide_userinfo(text: &str) -> String {
    match Url::parse(text) {
        Ok(mut url) if !url.username().is_empty() || url.password().is_some() => {
            // Neither setter fails on a URL that holds either.
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.as_str().replacen("://", &format!("://{REDACTED}@"), 1)
        }
        _ => text.to_owned(),
    }
}

/// A server's identity as its URL gives it: the scheme, lower-case host, port
/// and path without a trailing slash. The path is the one a request is sent
/// to, so `/a//b` and `/a/b` are two servers.
pub(super) fn server_id(url: &Url) -> String {
    let port = url.port_or_known_default().unwrap_or_default();
    let host = url.host_str().unwrap_or_default().to_lowercase();
    format!("{}://{host}:{port}{}", url.scheme(), url.path().trim_end_matches('/'))
}

/// Where an OpenBao server listens. Its `Display` and `Debug` hide a URL's
/// user name and password, and leave out its query and fragment, which do not
/// identify the server.
#[derive(Clone, PartialEq, Eq)]
pub enum VaultAddress {
    Http(Url),
    /// The socket's absolute path, cleaned lexically.
    Unix(PathBuf),
}

impl VaultAddress {
    /// Parses an address already resolved by the loader: a Unix socket path
    /// is absolute by then.
    pub fn parse(text: &str) -> Result<VaultAddress, String> {
        if let Some(path) = text.strip_prefix("unix://") {
            if path.is_empty() {
                return Err("a `unix://` address needs the socket's path".to_owned());
            }
            return Ok(VaultAddress::Unix(clean(Path::new(path))));
        }
        let url = Url::parse(text).map_err(|error| format!("is not a URL: {error}"))?;
        match url.scheme() {
            "http" | "https" if url.host_str().is_some() => Ok(VaultAddress::Http(url)),
            _ => Err("expected an http://, https:// or unix:// address".to_owned()),
        }
    }

    /// The server's identity, compared to bind `auth` mappings: the scheme,
    /// host, port and path of a URL, or a socket's canonical path.
    pub fn server_id(&self) -> String {
        match self {
            VaultAddress::Http(url) => server_id(url),
            VaultAddress::Unix(path) => format!("unix://{}", path.display()),
        }
    }
}

impl fmt::Display for VaultAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultAddress::Http(url) => {
                let mut url = url.clone();
                url.set_query(None);
                url.set_fragment(None);
                f.write_str(&hide_userinfo(url.as_str()))
            }
            VaultAddress::Unix(path) => write!(f, "unix://{}", path.display()),
        }
    }
}

impl fmt::Debug for VaultAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VaultAddress({self})")
    }
}

/// How to authenticate to OpenBao. Its `Debug` prints `<redacted>` for the
/// AppRole role id, as `config show` does.
#[derive(Clone)]
pub enum VaultAuth {
    None,
    Token(Secret),
    AppRole { mount: String, role_id: String, secret_id: Secret },
}

impl fmt::Debug for VaultAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultAuth::None => f.write_str("None"),
            VaultAuth::Token(token) => f.debug_tuple("Token").field(token).finish(),
            VaultAuth::AppRole { mount, role_id: _, secret_id } => f
                .debug_struct("AppRole")
                .field("mount", mount)
                .field("role_id", &format_args!("{REDACTED}"))
                .field("secret_id", secret_id)
                .finish(),
        }
    }
}

/// Everything needed to talk to one OpenBao server.
#[derive(Clone, Debug)]
pub struct VaultConnection {
    pub address: VaultAddress,
    pub namespace: Option<String>,
    /// Used only for an `https://` address.
    pub ca_file: Option<PathBuf>,
    pub auth: VaultAuth,
}

#[derive(Debug)]
pub struct VaultError(pub String);

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VaultError {}

const TIMEOUT: Duration = Duration::from_secs(30);

/// Installs ring as the process's TLS provider, which reqwest's
/// `rustls-no-provider` leaves to the application.
pub fn ensure_tls_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // rustls 0.23.48 deprecated ring's provider because it has no
        // post-quantum key exchange. ring is kept for now: aws-lc-rs builds C
        // with cmake and adds the OpenSSL license.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// An HTTP client for one OpenBao server.
pub struct VaultClient {
    http: reqwest::Client,
    base: Url,
    connection: VaultConnection,
}

impl VaultConnection {
    /// Builds the client from this configuration alone: no `BAO_*` or
    /// `VAULT_*` variable and no proxy variable is read. A Unix socket uses
    /// no TLS settings, so its CA file is never loaded.
    pub fn client(&self) -> Result<VaultClient, VaultError> {
        ensure_tls_provider();
        let builder = reqwest::Client::builder().no_proxy().timeout(TIMEOUT).redirect(reqwest::redirect::Policy::none());
        let (builder, base) = match &self.address {
            VaultAddress::Unix(path) => (builder.unix_socket(path.clone()), Url::parse("http://localhost/").expect("a fixed URL")),
            VaultAddress::Http(url) => {
                let builder = match &self.ca_file {
                    Some(ca_file) => {
                        let pem = std::fs::read(ca_file)
                            .map_err(|error| VaultError(format!("cannot read the OpenBao CA file {}: {error}", ca_file.display())))?;
                        let certificates = reqwest::Certificate::from_pem_bundle(&pem).map_err(|error| {
                            VaultError(format!("the OpenBao CA file {} is not PEM certificates: {error}", ca_file.display()))
                        })?;
                        builder.tls_certs_only(certificates)
                    }
                    None => builder,
                };
                (builder, url.clone())
            }
        };
        let http = builder.build().map_err(|error| VaultError(format!("cannot build the OpenBao client: {error}")))?;
        Ok(VaultClient { http, base, connection: self.clone() })
    }
}

impl VaultClient {
    fn url(&self, api_path: &str) -> Url {
        let mut url = self.base.clone();
        let prefix = url.path().trim_end_matches('/').to_owned();
        url.set_path(&format!("{prefix}/v1/{api_path}"));
        url
    }

    /// Sends one request to the OpenBao API and returns its status and body, whatever the status.
    async fn send(
        &self,
        method: Method,
        api_path: &str,
        token: Option<&SecretString>,
        body: Option<&Value>,
    ) -> Result<(reqwest::StatusCode, String), VaultError> {
        let mut request = self.http.request(method, self.url(api_path)).header("X-Vault-Request", "true");
        if let Some(namespace) = &self.connection.namespace {
            request = request.header("X-Vault-Namespace", namespace);
        }
        if let Some(token) = token {
            request = request.header("X-Vault-Token", token.expose());
        }
        if let Some(body) = body {
            request = request.header("Content-Type", "application/json").body(body.to_string());
        }
        let server = &self.connection.address;
        // The HTTP client's errors carry the whole URL, query and all; `server` already names the address.
        let response = request
            .send()
            .await
            .map_err(|error| VaultError(format!("cannot reach OpenBao at {server}: {}", error_chain(&error.without_url()))))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| VaultError(format!("cannot read OpenBao's response from {server}: {}", error.without_url())))?;
        Ok((status, text))
    }

    /// The error for a response that is not a success.
    fn refusal(&self, status: reqwest::StatusCode, api_path: &str, text: &str) -> VaultError {
        // OpenBao's `errors` never echo a request's credentials or body.
        let errors = serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|body| body.get("errors").cloned())
            .map(|errors| format!(": {errors}"))
            .unwrap_or_default();
        VaultError(format!("OpenBao at {} answered {status} for /v1/{api_path}{errors}", self.connection.address))
    }

    fn json(&self, api_path: &str, text: &str) -> Result<Value, VaultError> {
        serde_json::from_str(text).map_err(|_| {
            VaultError(format!("OpenBao at {} answered /v1/{api_path} with something other than JSON", self.connection.address))
        })
    }

    /// Sends one request to the OpenBao API and returns its JSON body.
    pub async fn request(
        &self,
        method: Method,
        api_path: &str,
        token: Option<&SecretString>,
        body: Option<&Value>,
    ) -> Result<Value, VaultError> {
        let (status, text) = self.send(method, api_path, token, body).await?;
        if !status.is_success() {
            return Err(self.refusal(status, api_path, &text));
        }
        self.json(api_path, &text)
    }

    /// The data of a KV version 2 secret, or `None` when there is no such secret.
    pub async fn get_kv(
        &self,
        token: Option<&SecretString>,
        mount: &str,
        path: &str,
    ) -> Result<Option<serde_json::Map<String, Value>>, VaultError> {
        let api_path = format!("{mount}/data/{path}");
        let (status, text) = self.send(Method::GET, &api_path, token, None).await?;
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(self.refusal(status, &api_path, &text));
        }
        match self.json(&api_path, &text)?.pointer_mut("/data/data").map(Value::take) {
            Some(Value::Object(data)) => Ok(Some(data)),
            _ => Err(VaultError(format!("OpenBao at {} returned no data for {mount}/{path}", self.connection.address))),
        }
    }

    /// Writes a KV version 2 secret. With `cas`, the write happens only when the secret's current version is that one, `0` meaning the secret does not exist.
    pub async fn put_kv(
        &self,
        token: Option<&SecretString>,
        mount: &str,
        path: &str,
        data: Value,
        cas: Option<u64>,
    ) -> Result<(), VaultError> {
        let mut body = serde_json::json!({ "data": data });
        if let Some(cas) = cas {
            body["options"] = serde_json::json!({ "cas": cas });
        }
        self.request(Method::POST, &format!("{mount}/data/{path}"), token, Some(&body)).await.map(drop)
    }

    /// The token to send, from the configured authentication: none, a
    /// token, or an AppRole login.
    pub async fn login(&self) -> Result<Option<SecretString>, SecretError> {
        match &self.connection.auth {
            VaultAuth::None => Ok(None),
            VaultAuth::Token(token) => Ok(Some(Box::pin(token.resolve()).await?)),
            VaultAuth::AppRole { mount, role_id, secret_id } => {
                let secret_id = Box::pin(secret_id.resolve()).await?;
                let body = serde_json::json!({ "role_id": role_id, "secret_id": secret_id.expose() });
                let response = self.request(Method::POST, &format!("auth/{mount}/login"), None, Some(&body)).await?;
                let token = response
                    .pointer("/auth/client_token")
                    .and_then(Value::as_str)
                    .ok_or_else(|| VaultError("OpenBao's AppRole login returned no client token".to_owned()))?;
                Ok(Some(SecretString::new(token.to_owned())))
            }
        }
    }

    /// Reads one key of a KV version 2 secret.
    pub async fn read_kv(&self, mount: &str, path: &str, key: &str) -> Result<SecretString, SecretError> {
        let token = self.login().await?;
        let Some(data) = self.get_kv(token.as_ref(), mount, path).await? else {
            return Err(SecretError(format!("there is no secret {mount}/{path} in OpenBao at {}", self.connection.address)));
        };
        match data.get(key) {
            Some(Value::String(value)) => Ok(SecretString::new(value.clone())),
            Some(_) => Err(SecretError(format!("the key `{key}` of {mount}/{path} in OpenBao is not text"))),
            None => Err(SecretError(format!("{mount}/{path} in OpenBao has no key `{key}`"))),
        }
    }
}

/// An error's text followed by that of each of its causes, which say more.
pub(crate) fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

impl From<VaultError> for SecretError {
    fn from(error: VaultError) -> SecretError {
        SecretError(error.0)
    }
}
