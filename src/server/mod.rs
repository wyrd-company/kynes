//! The service: sign-in, the HTTP interface, storage, key custody and the embedded web interface.
//!
//! It does nothing in the background: expiry is computed when tokens and vouchers are listed, the revoked list is a query, and a client CA's key is fetched when a call needs it.

pub mod api;
pub mod auth;
pub mod custody;
mod log;
pub mod store;
pub mod terms;
pub mod ui;

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use time::OffsetDateTime;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::config::ServerConfig;
use auth::Sessions;
use auth::authorities::Authorities;
use auth::clients::Clients;
use auth::sign_in::SignIn;
use custody::{Custody, OpenBao};
use log::log;
use store::{Store, TokenRecord};

/// Where the service reads the time. Tests replace it to move time on.
pub type Clock = Arc<dyn Fn() -> OffsetDateTime + Send + Sync>;

/// The time `clock` gives, to the second.
fn to_the_second(clock: &Clock) -> OffsetDateTime {
    let now = clock();
    now.replace_nanosecond(0).unwrap_or(now)
}

/// A token that was signed for an approved request, or for one that presented a voucher, and could not be stored yet. It is held in memory, so that storing it again signs nothing.
#[derive(Clone, Debug)]
pub(crate) struct Unstored {
    /// By which the submission that the token is for is recognised, for as long as the request's id is no proof of it.
    pub submission_hash: Option<String>,
    /// What was approved, as the request records it.
    pub approved: String,
    pub token: TokenRecord,
}

/// An attempt to sign or store the token of one request. It ends when this is dropped, however that comes about, and whoever waits hears of it.
pub(crate) struct Attempt {
    service: Arc<Service>,
    id: String,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        let mut attempts = self.service.attempts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = attempts.iter().position(|attempted| *attempted == self.id) {
            attempts.swap_remove(at);
        }
        drop(attempts);
        self.service.progressed();
    }
}

/// Everything a request handler uses.
pub struct Service {
    store: Store,
    custody: Arc<dyn Custody>,
    sessions: Sessions,
    clients: Clients,
    sign_in: Option<SignIn>,
    clock: Clock,
    /// By the request's id.
    unstored: Mutex<HashMap<String, Unstored>>,
    /// The id of each request whose token is being signed or stored now, once for each attempt.
    attempts: Mutex<Vec<String>>,
    /// Told of each decision, each end of an attempt and each change of client trust, for whoever waits for one.
    progress: watch::Sender<()>,
    stopping: AtomicBool,
}

impl fmt::Debug for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Service")
            .field("store", &self.store)
            .field("sessions", &self.sessions)
            .field("clients", &self.clients)
            .field("sign_in", &self.sign_in)
            .finish_non_exhaustive()
    }
}

impl Service {
    /// A service on the system clock.
    pub fn new(store: Store, custody: Arc<dyn Custody>, sessions: Sessions) -> Service {
        Service {
            store,
            custody,
            sessions,
            clients: Clients::default(),
            sign_in: None,
            clock: Arc::new(OffsetDateTime::now_utc),
            unstored: Mutex::default(),
            attempts: Mutex::default(),
            progress: watch::Sender::new(()),
            stopping: AtomicBool::new(false),
        }
    }

    /// The same service, signing operators in through an OpenID Connect provider. Without it, `/auth/login` refuses every sign-in as `failed`.
    pub fn with_sign_in(self, sign_in: SignIn) -> Service {
        Service { sign_in: Some(sign_in), ..self }
    }

    /// The same service, which also takes the URL of a client CA on a loopback address over `http`, so that a test can serve one. `kynes serve` never does.
    pub fn with_loopback_client_cas(self) -> Service {
        Service { clients: Clients::new(Authorities::for_tests()), ..self }
    }

    /// The same service with room for only `most` proofs of enrolling keys, so that a test can fill it. `kynes serve` has the room that the HTTP specification says.
    pub fn with_enrolling_room(self, most: usize) -> Service {
        Service { clients: self.clients.with_enrolling_room(most), ..self }
    }

    /// The same service on another clock.
    pub fn with_clock(self, clock: Clock) -> Service {
        Service { clock, ..self }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn custody(&self) -> &dyn Custody {
        self.custody.as_ref()
    }

    pub fn sessions(&self) -> &Sessions {
        &self.sessions
    }

    pub fn clients(&self) -> &Clients {
        &self.clients
    }

    pub fn sign_in(&self) -> Option<&SignIn> {
        self.sign_in.as_ref()
    }

    /// The current time to the second, which is as precise as a token's times are.
    pub fn now(&self) -> OffsetDateTime {
        to_the_second(&self.clock)
    }

    /// The clock itself, for what takes the time later.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Holds a token that could not be stored for the request `id`.
    pub(crate) fn hold_unstored(&self, id: String, unstored: Unstored) {
        self.unstored.lock().unwrap_or_else(PoisonError::into_inner).insert(id, unstored);
    }

    /// Takes the token held for the request `id`, when `wanted` accepts it, for the attempt that stores it or holds it again.
    pub(crate) fn take_unstored(self: &Arc<Self>, id: &str, wanted: impl FnOnce(&Unstored) -> bool) -> Option<(Unstored, Attempt)> {
        let mut held = self.unstored.lock().unwrap_or_else(PoisonError::into_inner);
        if !held.get(id).is_some_and(wanted) {
            return None;
        }
        // The attempt begins before the token is out of sight, so that nobody finds the request with neither.
        let attempt = self.attempt(id);
        held.remove(id).map(|unstored| (unstored, attempt))
    }

    /// Begins an attempt to sign or store the token of the request `id`.
    pub(crate) fn attempt(self: &Arc<Self>, id: &str) -> Attempt {
        self.attempts.lock().unwrap_or_else(PoisonError::into_inner).push(id.to_owned());
        Attempt { service: self.clone(), id: id.to_owned() }
    }

    /// Whether an attempt to sign or store the token of the request `id` is under way.
    pub(crate) fn is_attempted(&self, id: &str) -> bool {
        self.attempts.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|attempted| attempted == id)
    }

    /// Whether a token is held for the request `id`.
    pub(crate) fn is_unstored(&self, id: &str) -> bool {
        self.unstored.lock().unwrap_or_else(PoisonError::into_inner).contains_key(id)
    }

    /// The requests whose token is held and comes from the voucher `voucher_id`.
    pub(crate) fn unstored_of_voucher(&self, voucher_id: &str) -> Vec<String> {
        let held = self.unstored.lock().unwrap_or_else(PoisonError::into_inner);
        held.iter().filter(|(_, held)| held.token.voucher_id.as_deref() == Some(voucher_id)).map(|(id, _)| id.clone()).collect()
    }

    /// A receiver that sees every change from now on. Take it before reading what may change.
    pub(crate) fn progress(&self) -> watch::Receiver<()> {
        self.progress.subscribe()
    }

    /// Tells whoever waits that a request was decided, that an attempt ended or that client trust changed.
    pub(crate) fn progressed(&self) {
        self.progress.send_replace(());
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Ends every wait for a decision, so that a request held open does not keep the service from stopping.
    pub fn stop_waiting(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.progressed();
    }
}

/// The whole service: the HTTP interface, then the web interface for every other path.
pub fn router(service: Arc<Service>) -> Router {
    api::router(service).merge(ui::router())
}

/// Why the service did not start or stopped.
#[derive(Debug)]
pub struct ServeError(pub String);

impl fmt::Display for ServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ServeError {}

/// Builds the service from its configuration, and checks that the state directory, the cookie key and OpenBao are usable.
pub async fn start(config: &ServerConfig) -> Result<Service, ServeError> {
    let state_dir = config.state_dir.clone();
    let store = tokio::task::spawn_blocking(move || Store::open(&state_dir))
        .await
        .map_err(|error| ServeError(format!("the state directory could not be opened: {error}")))?
        .map_err(|error| ServeError(error.0))?;
    let sessions = Sessions::new(config.cookie_key.clone(), &config.public_url);
    sessions.check_key().await.map_err(|error| ServeError(error.to_string()))?;
    let custody = OpenBao::new(config.vault.clone(), config.key_custody.clone());
    custody.check().await.map_err(|error| ServeError(format!("OpenBao is not usable: {error}")))?;
    let sign_in = SignIn::new(config.oidc.clone(), &config.public_url);
    Ok(Service::new(store, Arc::new(custody), sessions).with_sign_in(sign_in))
}

/// Runs the service until it is interrupted or terminated. It reports the address it listens on on standard error.
pub async fn serve(config: &ServerConfig) -> Result<(), ServeError> {
    let service = start(config).await?;
    let address = config.listen_address;
    let listener = TcpListener::bind(address).await.map_err(|error| ServeError(format!("cannot listen on {address}: {error}")))?;
    let bound = listener.local_addr().map_err(|error| ServeError(format!("cannot listen on {address}: {error}")))?;
    let stopped = stopped()?;
    log!("listening on http://{bound}");
    let service = Arc::new(service);
    let stopping = service.clone();
    axum::serve(listener, router(service))
        .with_graceful_shutdown(async move {
            stopped.await;
            stopping.stop_waiting();
        })
        .await
        .map_err(|error| ServeError(format!("the service stopped: {error}")))
}

/// Resolves on an interrupt or a terminate signal, which a container runtime sends to stop the service. Call it before the service says it is listening, because a signal that arrives before the call kills the process.
fn stopped() -> Result<impl std::future::Future<Output = ()>, ServeError> {
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .map_err(|error| ServeError(format!("cannot register interrupt handler: {error}")))?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|error| ServeError(format!("cannot register terminate handler: {error}")))?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}
