//! The service: sign-in, the HTTP interface, storage, key custody and the embedded web interface.

pub mod api;
pub mod auth;
pub mod custody;
pub mod store;
pub mod ui;

use tokio::net::TcpListener;

/// Runs the service on `listen` until it is interrupted. It reports the address it bound on standard error.
pub async fn serve(listen: &str) -> std::io::Result<()> {
    let listener = TcpListener::bind(listen).await?;
    eprintln!("listening on http://{}", listener.local_addr()?);
    axum::serve(listener, ui::router()).with_graceful_shutdown(async { tokio::signal::ctrl_c().await.unwrap_or_default() }).await
}
