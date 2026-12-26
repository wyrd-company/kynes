//! The service: sign-in, the HTTP interface, storage, key custody and the embedded web interface.
//!
//! It does nothing in the background: expiry is computed when tokens are listed, and the revoked list is a query.

pub mod api;
pub mod auth;
pub mod custody;
pub mod store;
pub mod ui;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use axum::Router;
use time::OffsetDateTime;
use tokio::net::TcpListener;

use crate::config::ServerConfig;
use auth::Sessions;
use auth::clients::Clients;
use auth::sign_in::SignIn;
use custody::{Custody, OpenBao};
use store::{Store, TokenRecord};

/// Where the service reads the time. Tests replace it to move time on.
pub type Clock = Arc<dyn Fn() -> OffsetDateTime + Send + Sync>;

/// A signed token whose approval commit failed after signing and is held for idempotent persistence retry without re-signing.
#[derive(Clone, Debug)]
pub(crate) struct PendingApproval {
    pub operator: String,
    pub decided_at: OffsetDateTime,
    pub final_request: String,
    pub token: TokenRecord,
}

/// Result of looking up a cached post-sign approval waiting for persistence retry.
pub(crate) enum PendingApprovalLookup {
    None,
    Matched(Box<PendingApproval>),
    EditedMismatch,
    OtherOperator,
}

/// Everything a request handler uses.
pub struct Service {
    store: Store,
    custody: Arc<dyn Custody>,
    sessions: Sessions,
    clients: Clients,
    sign_in: Option<SignIn>,
    clock: Clock,
    pending_approvals: Mutex<HashMap<String, PendingApproval>>,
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
            pending_approvals: Mutex::new(HashMap::new()),
        }
    }

    /// The same service, signing operators in through an OpenID Connect provider. Without it, `/auth/login` refuses every sign-in as `failed`.
    pub fn with_sign_in(self, sign_in: SignIn) -> Service {
        Service { sign_in: Some(sign_in), ..self }
    }

    /// The same service, accepting these clients' agents. Without it, no agent is accepted.
    pub fn with_clients(self, clients: Clients) -> Service {
        Service { clients, ..self }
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
        let now = (self.clock)();
        now.replace_nanosecond(0).unwrap_or(now)
    }

    pub(crate) fn store_pending_approval(&self, request_id: String, pending: PendingApproval) {
        self.pending_approvals.lock().unwrap_or_else(|poison| poison.into_inner()).insert(request_id, pending);
    }

    pub(crate) fn take_pending_approval(&self, request_id: &str, operator: &str, final_request: &str) -> PendingApprovalLookup {
        let mut guard = self.pending_approvals.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(existing) = guard.get(request_id) else {
            return PendingApprovalLookup::None;
        };
        if existing.operator != operator {
            return PendingApprovalLookup::OtherOperator;
        }
        if existing.final_request != final_request {
            return PendingApprovalLookup::EditedMismatch;
        }
        PendingApprovalLookup::Matched(Box::new(guard.remove(request_id).expect("checked present")))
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
    let clients = Clients::new(config.clients.clone());
    Ok(Service::new(store, Arc::new(custody), sessions).with_clients(clients).with_sign_in(sign_in))
}

/// Runs the service until it is interrupted or terminated. It reports the address it listens on on standard error.
pub async fn serve(config: &ServerConfig) -> Result<(), ServeError> {
    let service = start(config).await?;
    let address = config.listen_address;
    let listener = TcpListener::bind(address).await.map_err(|error| ServeError(format!("cannot listen on {address}: {error}")))?;
    let bound = listener.local_addr().map_err(|error| ServeError(format!("cannot listen on {address}: {error}")))?;
    let stopped = stopped()?;
    eprintln!("listening on http://{bound}");
    axum::serve(listener, router(Arc::new(service)))
        .with_graceful_shutdown(stopped)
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
