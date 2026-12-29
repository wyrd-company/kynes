//! Fetching the public keys of certificate authorities that are trusted by URL.
//!
//! The rules are those of "Client trust" in `docs/specifications/http-api.yml`. An operator chooses the URL. A certificate only says when to fetch it again, when its signer is not known.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use reqwest::{StatusCode, Url};
use tokio::sync::watch;
use tokio::time::{Instant, timeout_at};

use crate::agent_auth::{MAX_PUBLIC_KEY_BYTES, PublicKeyLine};
use crate::config::vault::{ensure_tls_provider, error_chain};
use crate::server::Service;
use crate::server::log::log;
use crate::server::store::StoreError;
use crate::server::store::clients::{CaRecord, RefreshOutcome};

/// How long one fetch may take, and all that a certificate starts together.
const TIMEOUT: Duration = Duration::from_secs(5);

/// How long after an automatic fetch the next one for the same authority may begin, in seconds.
const INTERVAL: i64 = 60;

/// What a refresh came to.
#[derive(Clone, Debug)]
pub enum Refreshed {
    Done(CaRecord),
    /// Nothing usable was fetched, for this reason, and the authority keeps its key.
    Failed(String),
    /// Another authority has the key that was fetched, and this one keeps its own.
    KeyInUse,
    /// The authority was removed.
    NotFound,
    Storage(String),
}

type Outcome = watch::Receiver<Option<Refreshed>>;

#[derive(Debug, Default)]
struct State {
    /// The fetch that is under way for each authority, by its id.
    under_way: HashMap<String, Outcome>,
    /// When the last automatic fetch of each authority began, by its id, and what the last fetch since then came to.
    tried: HashMap<String, (i64, Outcome)>,
}

/// Fetches the public keys of the authorities that have a URL.
#[derive(Debug, Default)]
pub struct Authorities {
    state: Mutex<State>,
    /// Whether `http` to a loopback address is taken too, which only tests use.
    loopback: bool,
}

impl Authorities {
    /// Takes `http` URLs of loopback addresses too, so that a test can serve one.
    pub fn for_tests() -> Authorities {
        Authorities { loopback: true, ..Authorities::default() }
    }

    /// Reads the URL of an authority, or says why it is none.
    pub fn check_url(&self, text: &str) -> Result<Url, &'static str> {
        let url = Url::parse(text).map_err(|_| "this is not a URL")?;
        let to_loopback = url.host_str().and_then(|host| host.parse::<Ipv4Addr>().ok()).is_some_and(|ip| ip.is_loopback());
        if !(url.scheme() == "https" || (self.loopback && url.scheme() == "http" && to_loopback)) || !url.has_host() {
            return Err("the URL of a certificate authority's public key starts with https:// and names a host");
        }
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err("leave the user name, password, query and fragment out of the URL");
        }
        Ok(url)
    }

    /// Reads the public key at `url`, with one plain GET that carries nothing about this service or its operators. The error says why there is none, without what was sent.
    pub async fn fetch(&self, url: &Url) -> Result<PublicKeyLine, String> {
        ensure_tls_provider();
        // The system's roots decide, whatever `vault.ca-file` says, and no proxy variable is read.
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .build()
            .map_err(|error| format!("cannot build the HTTP client: {error}"))?;
        let failed = |error: reqwest::Error| error_chain(&error.without_url());
        let mut response = http.get(url.clone()).send().await.map_err(failed)?;
        if response.status() != StatusCode::OK {
            return Err(format!("it answered {}", response.status()));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > MAX_PUBLIC_KEY_BYTES {
                return Err(format!("it answered with more than {MAX_PUBLIC_KEY_BYTES} bytes"));
            }
            body.extend_from_slice(&chunk);
        }
        let text = String::from_utf8(body).map_err(|_| "it answered with something other than text".to_owned())?;
        PublicKeyLine::parse(&text).map_err(str::to_owned)
    }

    /// Fetches the key of the authority `id` again, or joins the fetch that is under way. An automatic one is not begun within a minute of the last, whose outcome stands until then.
    fn begin(&self, service: &Arc<Service>, id: &str, url: Url, automatic: bool) -> Outcome {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(outcome) = state.under_way.get(id) {
            return outcome.clone();
        }
        let (sender, outcome) = watch::channel(None);
        let now = service.now().unix_timestamp();
        state.tried.retain(|_, (at, _)| (*at..*at + INTERVAL).contains(&now));
        if let Some((_, last)) = state.tried.get_mut(id) {
            if automatic {
                return last.clone();
            }
            *last = outcome.clone();
        } else if automatic {
            state.tried.insert(id.to_owned(), (now, outcome.clone()));
        }
        state.under_way.insert(id.to_owned(), outcome.clone());
        drop(state);
        let ending = Ending { service: service.clone(), id: id.to_owned() };
        // In a task of its own, so that whoever began it can go away while others wait for it.
        tokio::spawn(async move {
            let refreshed = refresh(&ending.service, &ending.id, &url).await;
            if let (true, Refreshed::Failed(reason) | Refreshed::Storage(reason)) = (automatic, &refreshed) {
                log!("warning: the public key of the client CA {} could not be refreshed: {reason}", ending.id);
            } else if let (true, Refreshed::KeyInUse) = (automatic, &refreshed) {
                log!(
                    "warning: the public key of the client CA {} could not be refreshed: another client CA has the key at its URL",
                    ending.id
                );
            }
            drop(ending);
            sender.send_replace(Some(refreshed));
        });
        outcome
    }

    /// Fetches the key of the authority `id` at an operator's request.
    pub async fn refresh(&self, service: &Arc<Service>, id: &str, url: Url) -> Refreshed {
        result(self.begin(service, id, url, false)).await
    }

    /// Fetches the key of every authority with a URL that may certify `principal`, all at once, and returns when each has ended or the time for them is over. An error says that a key could not be stored, so an authority may have one that is not known here.
    pub async fn refresh_for(&self, service: &Arc<Service>, principal: &str) -> Result<(), StoreError> {
        let eligible = service.store().client_cas().await?.into_iter().filter(|ca| ca.allows(principal));
        let begun: Vec<Outcome> =
            eligible.filter_map(|ca| Some(self.begin(service, &ca.id, Url::parse(ca.url.as_deref()?).ok()?, true))).collect();
        let until = Instant::now() + TIMEOUT;
        let mut stored = Ok(());
        for outcome in begun {
            if let Ok(Refreshed::Storage(reason)) = timeout_at(until, result(outcome)).await {
                stored = Err(StoreError(reason));
            }
        }
        stored
    }
}

/// Ends a fetch, however it ends, so that the next one can begin, and wakes whoever waits for a change of trust.
struct Ending {
    service: Arc<Service>,
    id: String,
}

impl Drop for Ending {
    fn drop(&mut self) {
        let authorities = self.service.clients().authorities();
        authorities.state.lock().unwrap_or_else(PoisonError::into_inner).under_way.remove(&self.id);
        self.service.progressed();
    }
}

async fn refresh(service: &Service, id: &str, url: &Url) -> Refreshed {
    let key = match service.clients().authorities().fetch(url).await {
        Ok(key) => key,
        // The authority may have been removed during the fetch, and then there is nothing left to report about its URL.
        Err(reason) => {
            return match service.store().client_ca(id).await {
                Ok(Some(_)) => Refreshed::Failed(reason),
                Ok(None) => Refreshed::NotFound,
                Err(error) => Refreshed::Storage(error.0),
            };
        }
    };
    match service.store().refresh_client_ca(id, &key.text, &key.fingerprint, service.now().unix_timestamp()).await {
        Ok(RefreshOutcome::Refreshed(record)) => Refreshed::Done(record),
        Ok(RefreshOutcome::KeyInUse) => Refreshed::KeyInUse,
        Ok(RefreshOutcome::NotFound) => Refreshed::NotFound,
        Err(error) => Refreshed::Storage(error.0),
    }
}

async fn result(mut outcome: Outcome) -> Refreshed {
    match outcome.wait_for(Option::is_some).await {
        Ok(refreshed) => refreshed.clone().unwrap_or(Refreshed::NotFound),
        Err(_) => Refreshed::Failed("it ended early".to_owned()),
    }
}
