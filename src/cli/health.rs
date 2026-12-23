//! `kynes health`: probes a running Kynes service's `/healthz` endpoint.
//!
//! Designed for container `HEALTHCHECK` in the shell-less distroless runtime image, and useful for operators verifying a local or remote instance.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use clap::Args;
use reqwest::{StatusCode, Url};
use serde::Deserialize;

/// Timeout for a single health probe request.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Default port when neither `--url` nor `KYNES_LISTEN_ADDRESS` is set.
const DEFAULT_PORT: u16 = 8080;

#[derive(Debug, Args)]
pub struct HealthArgs {
    /// Health endpoint URL to probe. When omitted, probes http://<host>:<port>/healthz derived from KYNES_LISTEN_ADDRESS (preserving a specific bind IP, mapping wildcard 0.0.0.0 or [::] to same-family loopback 127.0.0.1 or [::1], or defaulting to 127.0.0.1:8080 when unset).
    #[arg(long, value_name = "URL")]
    pub url: Option<String>,
}

#[derive(Deserialize)]
struct HealthBody {
    status: String,
}

/// Resolves the health URL from `--url`, or derives `http://<host>:<port>/healthz` from `KYNES_LISTEN_ADDRESS` (preserving a specific bind IP, mapping wildcard binds to same-family loopback, or defaulting to `127.0.0.1:8080`).
fn resolve_url(explicit: Option<&str>, listen_address: Option<&str>) -> Result<Url, String> {
    if let Some(raw) = explicit {
        let url = Url::parse(raw).map_err(|error| format!("invalid health URL {raw:?}: {error}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("invalid health URL {raw:?}: scheme must be http or https"));
        }
        return Ok(url);
    }
    let host_port = match listen_address.map(str::trim).filter(|value| !value.is_empty()) {
        Some(raw) => {
            let address: SocketAddr = raw.parse().map_err(|error| format!("invalid KYNES_LISTEN_ADDRESS {raw:?}: {error}"))?;
            match address.ip() {
                IpAddr::V6(ip) if ip.is_loopback() || ip.is_unspecified() => format!("[::1]:{}", address.port()),
                IpAddr::V6(ip) => format!("[{ip}]:{}", address.port()),
                IpAddr::V4(ip) if ip.is_unspecified() => format!("127.0.0.1:{}", address.port()),
                IpAddr::V4(ip) => format!("{ip}:{}", address.port()),
            }
        }
        None => format!("127.0.0.1:{DEFAULT_PORT}"),
    };
    Url::parse(&format!("http://{host_port}/healthz")).map_err(|error| format!("cannot build health URL: {error}"))
}

/// `kynes health`.
pub async fn run(args: HealthArgs) -> u8 {
    let listen_address = std::env::var("KYNES_LISTEN_ADDRESS").ok();
    let url = match resolve_url(args.url.as_deref(), listen_address.as_deref()) {
        Ok(url) => url,
        Err(message) => {
            eprintln!("error: {message}");
            return 2;
        }
    };
    crate::config::vault::ensure_tls_provider();
    let mut builder = reqwest::Client::builder().timeout(TIMEOUT).user_agent(concat!("kynes/", env!("CARGO_PKG_VERSION")));
    if args.url.is_none() {
        builder = builder.no_proxy();
    }
    let client = match builder.build() {
        Ok(client) => client,
        Err(error) => {
            eprintln!("error: cannot build HTTP client: {error}");
            return 1;
        }
    };
    let response = match client.get(url.clone()).header("Accept", "application/json").send().await {
        Ok(response) => response,
        Err(error) => {
            eprintln!("error: health check at {url} failed: {error}");
            return 1;
        }
    };
    let status = response.status();
    if status != StatusCode::OK {
        eprintln!("error: health check at {url} answered {status}");
        return 1;
    }
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("error: health check at {url} returned an unreadable body: {error}");
            return 1;
        }
    };
    let body: HealthBody = match serde_json::from_slice(&bytes) {
        Ok(body) => body,
        Err(error) => {
            eprintln!("error: health check at {url} returned an unreadable body: {error}");
            return 1;
        }
    };
    if body.status != "ok" {
        eprintln!("error: health check at {url} reported status {:?}", body.status);
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_explicit_and_default_health_urls() {
        assert_eq!(resolve_url(None, None).unwrap().as_str(), "http://127.0.0.1:8080/healthz");
        assert_eq!(resolve_url(None, Some("0.0.0.0:7470")).unwrap().as_str(), "http://127.0.0.1:7470/healthz");
        assert_eq!(resolve_url(None, Some("127.0.0.1:9090")).unwrap().as_str(), "http://127.0.0.1:9090/healthz");
        assert_eq!(resolve_url(None, Some("127.0.0.2:7470")).unwrap().as_str(), "http://127.0.0.2:7470/healthz");
        assert_eq!(resolve_url(None, Some("[::]:8081")).unwrap().as_str(), "http://[::1]:8081/healthz");
        assert_eq!(resolve_url(Some("https://kynes.example.com/healthz"), None).unwrap().as_str(), "https://kynes.example.com/healthz");
        assert!(resolve_url(Some("ftp://kynes.example.com/healthz"), None).is_err());
        assert!(resolve_url(None, Some("not-an-address")).is_err());
    }
}
