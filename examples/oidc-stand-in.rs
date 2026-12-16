//! Runs the stand-in OpenID Connect provider that the sign-in tests use, so Kynes can be signed in to by hand or from a browser without a real provider.
//!
//! ```sh
//! cargo run --example oidc-stand-in -- --operator alice
//! ```
//!
//! It signs every sign-in in as the one user its flags describe, without asking anything. Point Kynes's `oidc.issuer-url` at the issuer it prints, with the same client id and secret. Never expose it beyond the machine: anyone who reaches it is signed in.

#[path = "../tests/support/oidc.rs"]
mod oidc;

use std::net::SocketAddr;

use clap::{Parser, ValueEnum};
use oidc::{Options, Placement, StandIn, User};
use serde_json::Value;

/// A stand-in OpenID Connect provider that signs everyone in as one configured user. For tests and local runs only.
#[derive(Parser)]
#[command(name = "oidc-stand-in")]
struct Arguments {
    /// The address to listen on.
    #[arg(long, default_value = "127.0.0.1:9000")]
    listen: SocketAddr,
    /// The issuer URL to publish, when clients reach the provider by another address than --listen, such as from a container. Defaults to http:// and the listen address.
    #[arg(long)]
    issuer: Option<String>,
    #[arg(long, default_value = "kynes")]
    client_id: String,
    /// The client secret Kynes must present.
    #[arg(long, default_value = "stand-in-secret")]
    client_secret: String,
    /// The only redirect URI accepted, such as http://127.0.0.1:8080/auth/callback. Any is accepted without it.
    #[arg(long)]
    redirect_uri: Option<String>,
    /// The name of the claim that carries the operator's handle.
    #[arg(long, default_value = "operator")]
    claim: String,
    /// The claim's value. It is sent as given, so a value that is not a valid handle can be tried.
    #[arg(long, conflicts_with = "no_operator")]
    operator: Option<String>,
    /// Leave the claim out.
    #[arg(long)]
    no_operator: bool,
    /// Where the claim is sent.
    #[arg(long, value_enum, default_value_t = ClaimIn::IdToken)]
    claim_in: ClaimIn,
    /// The user's `sub` claim. Defaults to stand-in- and the operator.
    #[arg(long)]
    subject: Option<String>,
    /// Refuse every sign-in with access_denied.
    #[arg(long)]
    deny: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum ClaimIn {
    /// The ID token only.
    IdToken,
    /// The user-info response only.
    Userinfo,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let arguments = Arguments::parse();
    if arguments.operator.is_none() && !arguments.no_operator {
        eprintln!("error: give --operator <handle>, or --no-operator to leave the claim out");
        std::process::exit(2);
    }
    let placement = match arguments.claim_in {
        ClaimIn::IdToken => Placement::IdToken,
        ClaimIn::Userinfo => Placement::UserInfo,
    };
    let subject = arguments.subject.clone().unwrap_or_else(|| format!("stand-in-{}", arguments.operator.as_deref().unwrap_or("user")));
    let user = User { subject, claim: arguments.operator.clone().map(Value::String), placement };
    let options = Options {
        issuer: arguments.issuer,
        client_id: arguments.client_id,
        client_secret: arguments.client_secret,
        redirect_uri: arguments.redirect_uri,
        claim: arguments.claim,
        user,
        deny: arguments.deny,
        forgery: Default::default(),
    };
    let stand_in = StandIn::start(arguments.listen, options).await?;
    eprintln!("stand-in OIDC provider: issuer {} on {}", stand_in.issuer(), stand_in.address());
    stand_in.run_until_interrupted().await;
    Ok(())
}
