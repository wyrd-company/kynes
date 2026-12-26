//! How the agent commands call the service: with the client's name and
//! secret, over `https` or to a loopback address only.
//!
//! The rules are those of "The client's credentials" in
//! `docs/specifications/command-line.yml`. Everything that stops a command
//! with exit code 2 before it sends anything is checked before the secret is
//! read, and the secret is read before anything is sent.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use clap::Args;
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::config::{ClientModes, FlagModes};
use super::holder::{self, ClientArgs, Stop, usage};
use crate::config::load_credentials;
use crate::config::secret::{REDACTED, SecretString};
use crate::config::vault::error_chain;

/// How long one request to the service may take, beside the time the service
/// is asked to hold it open.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The client's configuration and credentials, for a command that calls the
/// service's agent endpoints.
#[derive(Debug, Args)]
pub struct AgentArgs<M: FlagModes = ClientModes> {
    #[command(flatten)]
    pub client: ClientArgs<M>,
    /// Read this file of the client's credentials in place of the default locations. Also KYNES_CREDENTIALS.
    #[arg(long, value_name = "PATH")]
    pub credentials: Option<PathBuf>,
}

/// What one request to the service came to. A command may print any of it:
/// [`AgentService::post`] keeps the client's secrets out of it.
pub(super) enum Answer<T> {
    /// It did what was asked. This is exactly what it sent.
    Done(T),
    /// It refused, with a status and a code that Kynes gives here.
    Refused(ServiceError),
    /// It did not answer, for the reason given: nothing came, or a server
    /// error, a redirect, or something Kynes does not send. A proxy in front
    /// of a service that is restarting may answer 404 or an error of its own,
    /// which says nothing about the request.
    None(String),
}

/// The statuses and codes with which an endpoint of Kynes refuses a request.
pub type Refusals = &'static [(u16, &'static str)];

/// The body of an answer of Kynes that is an error.
#[derive(Deserialize)]
pub(super) struct ServiceError {
    pub code: String,
    pub message: String,
    pub field: Option<String>,
}

/// The service's agent endpoints, and what this client calls them with.
pub(super) struct AgentService {
    http: reqwest::Client,
    base: Url,
    name: String,
    secret: SecretString,
    /// The pickup secret of the request it is called about, which is not
    /// printed either.
    pickup_secret: Option<SecretString>,
}

impl AgentService {
    /// Finds the service and this client's credentials for it, and reads the
    /// secret. Sends nothing. The service is the configured one, unless it is
    /// `recorded`.
    pub async fn open<M: FlagModes>(args: &AgentArgs<M>, recorded: Option<&Url>) -> Result<AgentService, Stop> {
        let mut inputs = holder::inputs(&args.client)?;
        inputs.credentials_path = args.credentials.clone();
        let config = holder::load_config(&inputs)?;
        if config.offline {
            return Err(usage("this command calls the service, which offline mode rules out: drop --offline or set offline: false"));
        }
        let Some(base) = recorded.cloned().or(config.service_url) else {
            return Err(usage("service-url is not set: set it in client.yml, KYNES_SERVICE_URL or --service-url"));
        };
        let shown = without_userinfo(&base);
        let plain = base.scheme() != "https";
        if plain && !is_loopback(&base) {
            return Err(usage(format_args!(
                "the client's secret is not sent to {shown}, because it is neither https nor on a loopback address: set service-url to the \
                 service's https address"
            )));
        }
        let credentials = load_credentials(&inputs).map_err(|problems| {
            for problem in &problems.0 {
                eprintln!("error: {problem}");
            }
            usage("the client's credentials are not valid; `kynes config validate --mode client` checks them")
        })?;
        let Some(credential) = credentials.for_service(&base) else {
            return Err(usage(format_args!(
                "there are no credentials for the service at {shown}: add an entry for that URL to ~/.config/kynes/credentials.yml, with the \
                 name and secret of a client that the service is configured with"
            )));
        };
        let secret = credential.secret.resolve_client_secret().await.map_err(|error| {
            usage(format_args!("the secret of the client {} for the service at {shown} cannot be used: {error}", credential.name))
        })?;

        crate::config::vault::ensure_tls_provider();
        let mut builder = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent(concat!("kynes/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none());
        if plain {
            // Nothing but this machine sees the secret: no proxy, and `localhost` is a loopback address whatever a resolver says.
            let loopback = [IpAddr::from(Ipv4Addr::LOCALHOST), IpAddr::from(Ipv6Addr::LOCALHOST)].map(|ip| SocketAddr::new(ip, 0));
            builder = builder.no_proxy().resolve_to_addrs("localhost", &loopback);
        }
        let http = builder.build().map_err(|error| {
            eprintln!("error: cannot build the HTTP client: {}", error.without_url());
            Stop(3)
        })?;
        // A user name and password in the URL would be sent as credentials of their own, beside the client's.
        Ok(AgentService { http, base: shown, name: credential.name.clone(), secret, pickup_secret: None })
    }

    /// The service's URL, without a user name, password, query or fragment.
    pub fn url(&self) -> &Url {
        &self.base
    }

    /// The same service, called about the request that has this pickup secret.
    pub fn about(self, pickup_secret: SecretString) -> AgentService {
        AgentService { pickup_secret: Some(pickup_secret), ..self }
    }

    /// Sends `body` to the agent endpoint at `path`, which may hold the request
    /// open for as long as `hold`, and returns its answer. A successful one
    /// that `whole` does not accept is none that Kynes gives, and neither is a
    /// refusal whose status and code are not in `refusals`. Refused credentials
    /// stop the command.
    ///
    /// The service may repeat a secret. In an error it is replaced. A
    /// successful answer is never changed, because a changed id, URL or token
    /// is wrong and does not look it: one that holds a secret stops the
    /// command, and nothing of it is shown.
    pub async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: String,
        hold: Duration,
        whole: impl Fn(&T) -> bool,
        refusals: Refusals,
    ) -> Result<Answer<T>, Stop> {
        let mut url = self.base.clone();
        let prefix = url.path().trim_end_matches('/').to_owned();
        url.set_path(&format!("{prefix}/api/agent/{path}"));
        let shown = url.clone();
        let unreachable =
            |what: &str, error: reqwest::Error| Ok(Answer::None(format!("{what} {shown}: {}", error_chain(&error.without_url()))));
        let sent = self
            .http
            .post(url)
            .timeout(TIMEOUT + hold)
            .basic_auth(&self.name, Some(self.secret.expose()))
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(error) => return unreachable("could not reach the service at", error),
        };
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(usage(format_args!(
                "the service at {shown} refused the credentials of the client {}: check that the service is configured with that client, and \
                 that both read the same secret",
                self.name
            )));
        }
        if status.is_redirection() {
            let reason = "and a redirect is not followed: set service-url to where it leads";
            return Ok(Answer::None(format!("the service at {shown} answered {status}, {reason}")));
        }
        let body = match response.bytes().await {
            Ok(body) => body,
            Err(error) => return unreachable("could not read the answer from", error),
        };
        let not_kynes = |said: Option<String>| {
            let said = said.map(|said| format!(". It said: {said}")).unwrap_or_default();
            Ok(Answer::None(format!("{shown} answered {status}, but not as Kynes does: check that service-url leads to Kynes{said}")))
        };
        if status.is_success() {
            let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
            if self.is_in(&body) {
                eprintln!(
                    "error: the answer of the service at {shown} holds a secret of this client, so nothing of it can be shown: tell whoever \
                     runs the service"
                );
                return Err(Stop(3));
            }
            return match serde_json::from_value(body) {
                Ok(done) if whole(&done) => Ok(Answer::Done(done)),
                _ => not_kynes(None),
            };
        }
        let error = serde_json::from_slice(&body).ok().map(|ServiceError { code, message, field }| ServiceError {
            // Compared below, and shown only when it is one of Kynes's.
            code,
            message: self.redacted(&message),
            field: field.map(|field| self.redacted(&field)),
        });
        if status.is_server_error() {
            let message = error.map(|error| format!(": {}", error.message)).unwrap_or_default();
            return Ok(Answer::None(format!("the service at {shown} answered {status}{message}")));
        }
        match error {
            Some(error) if refusals.contains(&(status.as_u16(), error.code.as_str())) => Ok(Answer::Refused(error)),
            other => not_kynes(other.map(|error| error.message)),
        }
    }

    /// The secrets the service receives, in the forms it does: the client's as
    /// it is and within the Basic credentials, and the pickup secret.
    fn secrets(&self) -> Vec<String> {
        let secret = self.secret.expose();
        let pickup_secret = self.pickup_secret.iter().map(|secret| secret.expose().to_owned());
        [secret.to_owned(), STANDARD_NO_PAD.encode(format!("{}:{secret}", self.name))].into_iter().chain(pickup_secret).collect()
    }

    /// `text` with each secret replaced wherever it holds it.
    fn redacted(&self, text: &str) -> String {
        self.secrets().iter().fold(text.to_owned(), |text, secret| text.replace(secret, REDACTED))
    }

    /// Whether any text in `value`, or any name in it, holds a secret.
    fn is_in(&self, value: &Value) -> bool {
        let holds = |text: &str| self.secrets().iter().any(|secret| text.contains(secret));
        match value {
            Value::String(text) => holds(text),
            Value::Array(items) => items.iter().any(|item| self.is_in(item)),
            Value::Object(fields) => fields.iter().any(|(name, field)| holds(name) || self.is_in(field)),
            Value::Null | Value::Bool(_) | Value::Number(_) => false,
        }
    }
}

/// `url` without its user name, password, query and fragment: the service it
/// names, as a message may show it.
fn without_userinfo(url: &Url) -> Url {
    let mut url = url.clone();
    // Neither setter fails on an http or https URL.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    url
}

/// Whether `url`'s host is a loopback address, or `localhost`.
fn is_loopback(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let host = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')).unwrap_or(host);
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_address_and_localhost_are_on_this_machine() {
        let loopback = |url: &str| is_loopback(&Url::parse(url).unwrap());
        for here in ["http://127.0.0.1:8080", "http://127.9.9.9", "http://[::1]:8080/kynes", "http://LOCALHOST:8080", "http://2130706433"] {
            assert!(loopback(here), "{here}");
        }
        for elsewhere in [
            "http://kynes.internal",
            "http://10.0.0.1",
            "http://0.0.0.0:8080",
            "http://[::]",
            "http://localhost.example.com",
            "http://127.0.0.1.example.com",
            "http://127.0.0.1@example.com",
        ] {
            assert!(!loopback(elsewhere), "{elsewhere}");
        }
    }
}
