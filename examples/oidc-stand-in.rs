//! Runs the stand-in OpenID Connect provider that the sign-in tests use, so Kynes can be signed in to by hand or from a browser without a real provider.
//!
//! ```sh
//! cargo run --example oidc-stand-in -- --operator alice
//! ```
//!
//! It signs every sign-in in as the one user its flags describe, without asking anything. Given more than one user, such as `--operator alice --no-operator`, it asks which of them signs in, on a page of links; a request whose `login_hint` is a user's subject skips the page. Point Kynes's `oidc.issuer-url` at the issuer it prints, with the same client id and secret. Never expose it beyond the machine: anyone who reaches it is signed in.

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
    /// A user whose claim has this value, sent as given, so a value that is not a valid handle can be tried. May repeat, to offer a choice of users.
    #[arg(long)]
    operator: Vec<String>,
    /// A user without the claim. With --operator, it is offered as one more choice.
    #[arg(long)]
    no_operator: bool,
    /// Where the claim is sent.
    #[arg(long, value_enum, default_value_t = ClaimIn::IdToken)]
    claim_in: ClaimIn,
    /// The user's `sub` claim, for a single user. Defaults to stand-in- and the operator, or stand-in-user for the user without the claim.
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
    let placement = match arguments.claim_in {
        ClaimIn::IdToken => Placement::IdToken,
        ClaimIn::Userinfo => Placement::UserInfo,
    };
    let mut users: Vec<User> = arguments
        .operator
        .iter()
        .map(|operator| User { subject: format!("stand-in-{operator}"), claim: Some(Value::String(operator.clone())), placement })
        .collect();
    if arguments.no_operator {
        users.push(User { subject: "stand-in-user".to_owned(), claim: None, placement });
    }
    match (users.len(), &arguments.subject) {
        (0, _) => {
            eprintln!("error: give --operator <handle>, or --no-operator to leave the claim out");
            std::process::exit(2);
        }
        (1, Some(subject)) => users[0].subject = subject.clone(),
        (_, Some(_)) => {
            eprintln!("error: --subject is for a single user");
            std::process::exit(2);
        }
        _ => {}
    }
    let user = users.remove(0);
    let options = Options {
        issuer: arguments.issuer,
        client_id: arguments.client_id,
        client_secret: arguments.client_secret,
        redirect_uri: arguments.redirect_uri,
        claim: arguments.claim,
        user,
        others: users,
        deny: arguments.deny,
        forgery: Default::default(),
    };
    let stand_in = StandIn::start(arguments.listen, options).await?;
    eprintln!("stand-in OIDC provider: issuer {} on {}", stand_in.issuer(), stand_in.address());
    stand_in.run_until_interrupted().await;
    Ok(())
}
