//! The merged configuration checked as a whole and turned into typed
//! settings: required settings, settings that depend on each other, and the
//! OpenBao server each secret is read from.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use reqwest::Url;
use serde_json::Value;

use super::credentials::Credential;
use super::layer::{Source, sources_under};
use super::merge::{Merged, lookup, vault_path};
use super::schema::Schema;
use super::secret::{Secret, SecretSource, SecretString, VaultRead, parse_duration};
use super::vault::{VaultAddress, VaultAuth, VaultConnection};
use super::{Config, Inputs, Mode, Problem};

/// The service's settings.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub listen_address: SocketAddr,
    pub public_url: Url,
    pub state_dir: PathBuf,
    pub oidc: OidcConfig,
    pub cookie_key: Secret,
    /// The secret of each client whose agents may call the service, by the client's name.
    pub clients: BTreeMap<String, Secret>,
    /// The OpenBao server that keeps operators' private keys.
    pub vault: VaultConnection,
    pub key_custody: KeyCustody,
}

#[derive(Clone, Debug)]
pub struct OidcConfig {
    pub issuer_url: Url,
    pub client_id: String,
    pub client_secret: Secret,
    pub claim: String,
    pub scopes: Vec<String>,
}

/// Where private keys are kept: `<mount>/<path-prefix>/operators/<handle>`
/// in a KV version 2 store.
#[derive(Clone, Debug)]
pub struct KeyCustody {
    pub mount: String,
    pub path_prefix: String,
}

/// The command-line client's settings.
#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub service_url: Option<Url>,
    pub offline: bool,
    /// Operators' public keys in the `ed25519/<hex>` form, by handle.
    pub pinned_keys: BTreeMap<String, String>,
}

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

struct Builder<'a> {
    schema: &'a Schema,
    merged: &'a Merged,
    inputs: &'a Inputs,
    problems: &'a mut Vec<Problem>,
}

pub(super) fn build(schema: &Schema, mode: Mode, merged: &Merged, inputs: &Inputs, problems: &mut Vec<Problem>) -> Option<Config> {
    let mut builder = Builder { schema, merged, inputs, problems };
    builder.check_required();
    match mode {
        Mode::Client => builder.client().map(Config::Client),
        Mode::Server => builder.server().map(|config| Config::Server(Box::new(config))),
    }
}

/// The client's credentials from the merged credentials files: `services`
/// holds each service and the URL its entry is written under.
pub(super) fn credentials(
    schema: &Schema,
    merged: &Merged,
    inputs: &Inputs,
    problems: &mut Vec<Problem>,
    services: BTreeMap<String, String>,
) -> BTreeMap<String, Credential> {
    let mut builder = Builder { schema, merged, inputs, problems };
    services
        .into_iter()
        .filter_map(|(service, url)| {
            let at = [url];
            Some((service, Credential { name: builder.string(&join(&at, "name"))?, secret: builder.secret(&join(&at, "secret"))? }))
        })
        .collect()
}

fn path(text: &str) -> Vec<String> {
    text.split('.').map(str::to_owned).collect()
}

fn join(path: &[String], segment: &str) -> Vec<String> {
    let mut joined = path.to_vec();
    joined.push(segment.to_owned());
    joined
}

impl Builder<'_> {
    fn get(&self, at: &[String]) -> Option<&Value> {
        lookup(&self.merged.value, at)
    }

    fn string(&self, at: &[String]) -> Option<String> {
        self.get(at).and_then(Value::as_str).map(str::to_owned)
    }

    fn problem(&mut self, at: &[String], message: impl Into<String>) {
        let source = sources_under(&self.merged.origins, at);
        self.problems.push(Problem::new(&self.schema.shown(at), source, message.into()));
    }

    fn check_required(&mut self) {
        for at in self.schema.required() {
            if self.get(&at).is_none() {
                let hint = self.how_to_set(&at);
                self.problem(&at, format!("is required: {hint}"));
            }
        }
    }

    /// Says where a missing setting can be given.
    fn how_to_set(&self, at: &[String]) -> String {
        let settings: Vec<_> = self.schema.settings.iter().filter(|setting| setting.path.starts_with(at)).collect();
        let pick = settings
            .iter()
            .find(|setting| setting.path.len() == at.len())
            .or_else(|| settings.iter().find(|setting| setting.path.last().is_some_and(|last| last == "file" || last == "mode")));
        match pick {
            Some(setting) => {
                let flag = setting.flag.as_ref().map(|flag| format!(", or --{flag}")).unwrap_or_default();
                format!("set `{}` in the configuration file, or {}{flag}", at.join("."), setting.env)
            }
            None => format!("set `{}` in the configuration file", at.join(".")),
        }
    }

    fn url(&mut self, at: &[String]) -> Option<Url> {
        let text = self.string(at)?;
        match Url::parse(&text) {
            Ok(url) => Some(url),
            Err(error) => {
                self.problem(at, format!("is not a URL: {error}"));
                None
            }
        }
    }

    fn client(&mut self) -> Option<ClientConfig> {
        let offline = self.get(&path("offline")).and_then(Value::as_bool).unwrap_or(false);
        let service_url = self.url(&path("service-url"));
        if !offline && self.get(&path("service-url")).is_none() {
            let hint = self.how_to_set(&path("service-url"));
            self.problem(&path("service-url"), format!("is required unless `offline` is true: {hint}"));
        }
        let pinned_keys = match self.get(&path("pinned-keys")) {
            Some(Value::Object(keys)) => keys.iter().filter_map(|(handle, key)| Some((handle.clone(), key.as_str()?.to_owned()))).collect(),
            _ => BTreeMap::new(),
        };
        Some(ClientConfig { service_url, offline, pinned_keys })
    }

    fn server(&mut self) -> Option<ServerConfig> {
        let listen_address = self.string(&path("listen-address")).and_then(|text| match text.parse::<SocketAddr>() {
            Ok(address) => Some(address),
            Err(_) => {
                self.problem(&path("listen-address"), "is not an IP address and port, such as 127.0.0.1:8080");
                None
            }
        });
        let public_url = self.url(&path("public-url"));
        let state_dir = self.string(&path("state-dir")).map(PathBuf::from);
        let issuer_url = self.url(&path("oidc.issuer-url"));
        let client_id = self.string(&path("oidc.client-id"));
        let client_secret = self.secret(&path("oidc.client-secret"));
        let claim = self.string(&path("oidc.claim"));
        let scopes = self
            .get(&path("oidc.scopes"))
            .and_then(Value::as_array)
            .map(|scopes| scopes.iter().filter_map(Value::as_str).map(str::to_owned).collect());
        let cookie_key = self.secret(&path("cookie-key"));
        let names: Vec<String> =
            self.get(&path("clients")).and_then(Value::as_object).map(|clients| clients.keys().cloned().collect()).unwrap_or_default();
        let clients = names.into_iter().filter_map(|name| Some((name.clone(), self.secret(&join(&path("clients"), &name))?))).collect();
        let vault = self.top_level_vault();
        let key_custody =
            KeyCustody { mount: self.string(&path("key-custody.mount"))?, path_prefix: self.string(&path("key-custody.path-prefix"))? };
        Some(ServerConfig {
            listen_address: listen_address?,
            public_url: public_url?,
            state_dir: state_dir?,
            oidc: OidcConfig {
                issuer_url: issuer_url?,
                client_id: client_id?,
                client_secret: client_secret?,
                claim: claim?,
                scopes: scopes?,
            },
            cookie_key: cookie_key?,
            clients,
            vault: vault?,
            key_custody,
        })
    }

    /// The directory a secret's helper runs in: that of the file that
    /// declared it, or the working directory.
    fn dir_of(&self, at: &[String]) -> PathBuf {
        let source = self.merged.origins.iter().find(|(path, _)| path.starts_with(at)).map(|(_, source)| source);
        match source {
            Some(Source::File(file)) => file.parent().map(PathBuf::from).unwrap_or_default(),
            _ => self.inputs.cwd.clone(),
        }
    }

    fn secret(&mut self, at: &[String]) -> Option<Secret> {
        let object = self.get(at)?.as_object()?.clone();
        let dir = self.dir_of(at);
        let source = if let Some(value) = object.get("value").and_then(Value::as_str) {
            SecretSource::Value(SecretString::new(value.to_owned()))
        } else if let Some(file) = object.get("file").and_then(Value::as_str) {
            SecretSource::File(PathBuf::from(file))
        } else if let Some(Value::Array(argv)) = object.get("command") {
            let argv = argv.iter().filter_map(Value::as_str).map(str::to_owned).collect();
            let timeout = match object.get("timeout").and_then(Value::as_str) {
                Some(text) => match parse_duration(text) {
                    Some(timeout) => timeout,
                    None => {
                        self.problem(&join(at, "timeout"), "is too long");
                        return None;
                    }
                },
                None => DEFAULT_TIMEOUT,
            };
            SecretSource::Command { argv, timeout }
        } else if object.contains_key("vault") {
            SecretSource::Vault(Box::new(self.vault_read(&join(at, "vault"))?))
        } else {
            return None;
        };
        Some(Secret { source, dir })
    }

    fn address(&mut self, at: &[String]) -> Option<VaultAddress> {
        let text = self.string(at)?;
        match VaultAddress::parse(&text) {
            Ok(address) => Some(address),
            Err(message) => {
                self.problem(at, message);
                None
            }
        }
    }

    /// The top-level OpenBao server, whose `auth` must be bound to it.
    fn top_level_vault(&mut self) -> Option<VaultConnection> {
        let block = vault_path();
        let address = self.address(&join(&block, "address"))?;
        let auth_path = join(&block, "auth");
        self.get(&auth_path)?;
        self.check_binding(&auth_path, &address, &join(&block, "address"))?;
        let auth = self.auth(&auth_path)?;
        Some(VaultConnection {
            address,
            namespace: self.string(&join(&block, "namespace")),
            ca_file: self.string(&join(&block, "ca-file")).map(PathBuf::from),
            auth,
        })
    }

    /// A secret's OpenBao block, with missing connection settings taken from
    /// the top-level `vault`, and its `auth` or the top-level one.
    fn vault_read(&mut self, at: &[String]) -> Option<VaultRead> {
        let top = vault_path();
        let own_address = join(at, "address");
        let address_path = if self.get(&own_address).is_some() { own_address } else { join(&top, "address") };
        let Some(address) = self.address(&address_path) else {
            if self.get(&address_path).is_none() {
                self.problem(at, "has no OpenBao address: set `vault.address`, or this secret's own `address`");
            }
            return None;
        };
        let own_auth = join(at, "auth");
        let auth_path = if self.get(&own_auth).is_some() {
            own_auth
        } else {
            let top_auth = join(&top, "auth");
            let binding = self.merged.bindings.get(&top_auth);
            if self.get(&top_auth).is_none() || binding.and_then(|binding| binding.server.as_ref()) != Some(&address.server_id()) {
                let bound = match binding {
                    Some(binding) => self.bound_to(binding),
                    None => "there is none".to_owned(),
                };
                self.problem(at, format!("reads from OpenBao at {address}, but no `auth` applies to that server (the top-level `vault.auth` {bound}): give this secret its own `auth`, such as `auth: {{ mode: none }}` for a socket that needs none"));
                return None;
            }
            top_auth
        };
        self.check_binding(&auth_path, &address, &address_path)?;
        let auth = self.auth(&auth_path)?;
        let connection = VaultConnection {
            address,
            namespace: self.string(&join(at, "namespace")).or_else(|| self.string(&join(&top, "namespace"))),
            ca_file: self.string(&join(at, "ca-file")).or_else(|| self.string(&join(&top, "ca-file"))).map(PathBuf::from),
            auth,
        };
        Some(VaultRead {
            connection,
            mount: self.string(&join(at, "mount")).unwrap_or_else(|| "secret".to_owned()),
            path: self.string(&join(at, "path"))?,
            key: self.string(&join(at, "key"))?,
        })
    }

    fn bound_to(&self, binding: &super::merge::Binding) -> String {
        match (&binding.address, &binding.source) {
            (Some(address), Some(source)) if binding.paired => {
                format!("is bound to {address}, the server that its token variable is for ({source})")
            }
            (Some(address), Some(source)) => format!("is bound to {address}, the server in effect where it was set ({source})"),
            (Some(address), None) => format!("is bound to {address}"),
            _ => "was set where no server was in effect, so it is bound to none".to_owned(),
        }
    }

    /// Fails unless the `auth` mapping at `auth_path` is bound to `address`.
    fn check_binding(&mut self, auth_path: &[String], address: &VaultAddress, address_path: &[String]) -> Option<()> {
        let binding = self.merged.bindings.get(auth_path).cloned();
        if binding.as_ref().and_then(|binding| binding.server.as_ref()) == Some(&address.server_id()) {
            return Some(());
        }
        let remedy = match &binding {
            Some(binding) if binding.paired => "a token variable is used only with the server of its own address variable",
            _ => "set the authentication in the same place as the address it is for",
        };
        let bound = binding.map(|binding| self.bound_to(&binding)).unwrap_or_default();
        let address_source = sources_under(&self.merged.origins, address_path).unwrap_or_else(|| "default".to_owned());
        self.problem(auth_path, format!("{bound}, but the server is {address} (from {address_source}); {remedy}"));
        None
    }

    fn auth(&mut self, at: &[String]) -> Option<VaultAuth> {
        match self.string(&join(at, "mode"))?.as_str() {
            "none" => Some(VaultAuth::None),
            "token" => Some(VaultAuth::Token(self.secret(&join(at, "token"))?)),
            "approle" => Some(VaultAuth::AppRole {
                mount: self.string(&join(at, "mount")).unwrap_or_else(|| "approle".to_owned()),
                role_id: self.string(&join(at, "role-id"))?,
                secret_id: self.secret(&join(at, "secret-id"))?,
            }),
            _ => None,
        }
    }
}
