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
use serde_json::Value;

use super::answers::{self, Defined, ServiceError};
use super::config::{ClientModes, FlagModes};
use super::holder::{self, ClientArgs, Stop, usage};
use super::pickup::RequestId;
use crate::config::secret::{REDACTED, SecretString};
use crate::config::vault::error_chain;
use crate::config::{GivenFlag, load_credentials};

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
/// [`AgentService::call`] keeps the client's secrets out of it.
pub(super) enum Answer<T> {
    /// It did what was asked. This is exactly what it sent.
    Done(T),
    /// It refused.
    Refused(ServiceError),
    /// It did not answer, for the reason given: nothing came, or a server
    /// error, a redirect, or something that Kynes does not answer there. A
    /// proxy in front of a service that is restarting may answer 404 or an
    /// error of its own, which says nothing about the request.
    None(String),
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
        if let Some(recorded) = recorded {
            // As the flag would, so that nothing else has to be configured and nothing that is wins over it.
            inputs.flags.push(GivenFlag { name: "service-url".to_owned(), value: recorded.to_string() });
        }
        let config = holder::load_config(&inputs)?;
        if config.offline {
            return Err(usage("this command calls the service, which offline mode rules out: drop --offline or set offline: false"));
        }
        let Some(base) = config.service_url else {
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

    /// Sends `body` to the endpoint that answers `T` about the request `id`,
    /// which may hold it open for as long as `hold`, and returns the answer.
    /// Only what the endpoint is defined to answer is one. Refused credentials
    /// stop the command.
    ///
    /// The service may repeat a secret. In an error it is replaced. A
    /// successful answer is never changed, because a changed id, URL or token
    /// is wrong and does not look it: one that holds a secret stops the
    /// command, and nothing of it is shown.
    pub async fn call<T: Defined>(&self, id: &RequestId, body: String, hold: Duration) -> Result<Answer<T>, Stop> {
        self.send::<T>(reqwest::Method::POST, Some(id), Some(body), hold).await
    }

    /// Reads an agent endpoint that needs neither a request id nor a body, with the same checks as a submission.
    pub async fn get<T: Defined>(&self) -> Result<Answer<T>, Stop> {
        self.send::<T>(reqwest::Method::GET, None, None, Duration::ZERO).await
    }

    async fn send<T: Defined>(
        &self,
        method: reqwest::Method,
        id: Option<&RequestId>,
        body: Option<String>,
        hold: Duration,
    ) -> Result<Answer<T>, Stop> {
        let mut url = self.base.clone();
        let prefix = url.path().trim_end_matches('/');
        let path = match id {
            Some(id) => T::ENDPOINT.1.replace("{id}", &id.to_string()),
            None => T::ENDPOINT.1.to_owned(),
        };
        url.set_path(&format!("{prefix}{path}"));
        let shown = url.clone();
        let unreachable =
            |what: &str, error: reqwest::Error| Ok(Answer::None(format!("{what} {shown}: {}", error_chain(&error.without_url()))));
        let request = self
            .http
            .request(method, url)
            .timeout(TIMEOUT + hold)
            .basic_auth(&self.name, Some(self.secret.expose()))
            .header("Accept", "application/json");
        let request = match body {
            Some(body) => request.header("Content-Type", "application/json").body(body),
            None => request,
        };
        let sent = request.send().await;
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
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if status.is_success() && self.is_in(&body) {
            eprintln!(
                "error: the answer of the service at {shown} holds a secret of this client, so nothing of it can be shown: tell whoever \
                 runs the service"
            );
            return Err(Stop(3));
        }
        let said = body["message"].as_str().map(|message| self.redacted(message));
        if status.is_server_error() {
            let said = said.map(|said| format!(": {said}")).unwrap_or_default();
            return Ok(Answer::None(format!("the service at {shown} answered {status}{said}")));
        }
        Ok(match answers::read::<T>(id, status.as_u16(), body) {
            Some(Ok(done)) => Answer::Done(done),
            Some(Err(ServiceError { code, message, field })) => {
                Answer::Refused(ServiceError { code, message: self.redacted(&message), field: field.map(|field| self.redacted(&field)) })
            }
            None => {
                let said = said.map(|said| format!(". It said: {said}")).unwrap_or_default();
                Answer::None(format!("{shown} answered {status}, but not as Kynes does: check that service-url leads to Kynes{said}"))
            }
        })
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
