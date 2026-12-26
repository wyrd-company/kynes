//! `kynes verify` and `kynes attenuate`: what a holder of a token runs.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use serde_json::json;
use time::OffsetDateTime;

use super::config::{ClientModes, FlagModes, SettingFlags};
use super::{render, voucher};
use crate::config::{self, ClientConfig, Inputs};
use crate::identity::{self, Identity};
use crate::keys::{self, KeysError, Lookup};
use crate::token::{self, Context, Delegation, Grant, Keep, PublicKey, Reason, Refusal, Verification};

/// The environment variable that carries a token. A flag wins over it.
pub const TOKEN_ENV: &str = "KYNES_TOKEN";

/// Where the token is read from. It is never a command-line argument.
#[derive(Debug, Args)]
pub struct TokenSource {
    /// Read the token from this file. Without this flag or --token-stdin, the token is read from KYNES_TOKEN.
    #[arg(long, value_name = "PATH", conflicts_with = "token_stdin")]
    pub token_file: Option<PathBuf>,
    /// Read the token from standard input. Without this flag or --token-file, the token is read from KYNES_TOKEN.
    #[arg(long)]
    pub token_stdin: bool,
}

/// The client's configuration: a file in place of the default ones, and the
/// settings' flags.
#[derive(Debug, Args)]
pub struct ClientArgs<M: FlagModes = ClientModes> {
    /// Read this configuration file in place of the default locations. Also KYNES_CONFIG.
    #[arg(long, short = 'c', value_name = "PATH")]
    pub config: Option<PathBuf>,
    #[command(flatten)]
    pub settings: SettingFlags<M>,
}

#[derive(Debug, Args)]
pub struct VerifyArgs {
    #[command(flatten)]
    pub token: TokenSource,
    /// Check the token for this identity, written <kind>:<id>, in place of those detected from the environment. May repeat.
    #[arg(long = "as", id = "as", value_name = "KIND:ID", conflicts_with = "no_holder")]
    pub holder: Vec<Identity>,
    /// Do not check whether you hold the token; the result says the holder was not checked.
    #[arg(long)]
    pub no_holder: bool,
    /// Ask whether the token holds this grant, written <name>=<value>. May repeat.
    #[arg(long, value_name = "NAME=VALUE")]
    pub grant: Vec<Grant>,
    /// Print the result as one JSON object, as docs/specifications/token.schema.json defines it.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub client: ClientArgs,
}

#[derive(Debug, Args)]
pub struct AttenuateArgs {
    #[command(flatten)]
    pub token: TokenSource,
    /// Delegate as this identity, written <kind>:<id>, in place of those detected from the environment. May repeat.
    #[arg(long = "as", id = "as", value_name = "KIND:ID")]
    pub holder: Vec<Identity>,
    /// The recipient, written <kind>:<id>: a thread or workflow that already exists.
    #[arg(long, value_name = "KIND:ID", required = true)]
    pub to: Identity,
    /// Pass on this grant, written <name>=<value>; it must be one you hold and may pass on. May repeat.
    #[arg(long, value_name = "NAME=VALUE", conflicts_with = "keep_all")]
    pub keep: Vec<Grant>,
    /// Pass on every grant you hold and may pass on. With neither this nor --keep, the recipient gets the directives only.
    #[arg(long)]
    pub keep_all: bool,
    /// Expire the new token this long from now, such as 90m, 2h or 1d; it cannot be later than the token's own expiry.
    #[arg(long, value_name = "DURATION", value_parser = parse_ttl)]
    pub ttl: Option<Duration>,
    /// Add a directive that binds the recipient and everyone after them. May repeat.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    pub directive: Vec<String>,
    /// Seal the new token, so that no one can delegate it further.
    #[arg(long)]
    pub seal: bool,
    /// Print the outcome as one JSON object: the new token, or the refusal and its reason.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub client: ClientArgs,
}

/// Parses a time to live: a positive number and `s`, `m`, `h` or `d`.
pub(super) fn parse_ttl(text: &str) -> Result<Duration, String> {
    parse_duration(text, "a time to live")
}

/// Parses `what` as [`parse_ttl`] does.
pub(super) fn parse_duration(text: &str, what: &str) -> Result<Duration, String> {
    let invalid = || format!("{text:?} is not {what}: write a number and a unit, such as 90m, 2h or 1d");
    let split = text.find(|character: char| !character.is_ascii_digit()).ok_or_else(invalid)?;
    let (number, unit) = text.split_at(split);
    let number: u64 = number.parse().map_err(|_| invalid())?;
    let seconds = match unit {
        "s" => Some(number),
        "m" => number.checked_mul(60),
        "h" => number.checked_mul(3600),
        "d" => number.checked_mul(86_400),
        _ => None,
    }
    .ok_or_else(invalid)?;
    if seconds == 0 {
        return Err(format!("{text:?} is not {what}: it must be longer than zero"));
    }
    Ok(Duration::from_secs(seconds))
}

/// The process's environment, without the variables whose name or value is
/// not Unicode.
pub(super) fn environment() -> HashMap<String, String> {
    std::env::vars_os().filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?))).collect()
}

/// A failure before the token could be checked, with the exit code it means.
pub(super) struct Stop(pub(super) u8);

pub(super) fn usage(message: impl std::fmt::Display) -> Stop {
    // What was given in the wrong place may be a voucher.
    eprintln!("error: {}", voucher::redacted(&message.to_string()));
    Stop(2)
}

/// Reads the token from the flag that names its source, or from
/// `KYNES_TOKEN`. Surrounding whitespace is trimmed.
fn read_token(source: &TokenSource, env: &HashMap<String, String>) -> Result<String, Stop> {
    let text = if let Some(path) = &source.token_file {
        std::fs::read_to_string(path).map_err(|error| usage(format_args!("cannot read the token file {}: {error}", path.display())))?
    } else if source.token_stdin {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| usage(format_args!("cannot read the token from standard input: {error}")))?;
        text
    } else {
        match env.get(TOKEN_ENV).filter(|token| !token.trim().is_empty()) {
            Some(token) => token.clone(),
            None => return Err(usage("no token was given: set KYNES_TOKEN, or pass --token-file <path> or --token-stdin")),
        }
    };
    Ok(text.trim().to_owned())
}

/// The process's environment with what `args` names.
pub(super) fn inputs<M: FlagModes>(args: &ClientArgs<M>) -> Result<Inputs, Stop> {
    let mut inputs = Inputs::from_process().map_err(|error| usage(format_args!("cannot read the working directory: {error}")))?;
    inputs.config_path = args.config.clone();
    inputs.flags = args.settings.given.clone();
    Ok(inputs)
}

pub(super) fn load_config(inputs: &Inputs) -> Result<ClientConfig, Stop> {
    match config::load_client(inputs) {
        Ok((config, _)) => Ok(config),
        Err(problems) => {
            for problem in &problems.0 {
                eprintln!("error: {problem}");
            }
            eprintln!("The client configuration is not valid; `kynes config validate --mode client` checks it.");
            Err(Stop(2))
        }
    }
}

/// The holder's identities: those given with `--as`, else those detected,
/// else `None`.
fn holder(given: &[Identity], env: &HashMap<String, String>) -> Option<Vec<Identity>> {
    if !given.is_empty() {
        return Some(given.to_vec());
    }
    Some(identity::detect(env)).filter(|detected| !detected.is_empty())
}

/// Looks up the key and the revoked list for the token's operator. A text
/// without the wire form needs neither: it is malformed whatever they are.
async fn look_up(token: &str, config: &ClientConfig) -> Result<(HashMap<String, PublicKey>, Lookup), Stop> {
    let Some(operator) = token::operator_of(token) else {
        return Ok((HashMap::new(), Lookup { key: None, revoked: None, key_source: None }));
    };
    match keys::lookup(config, operator).await {
        Ok(lookup) => Ok((lookup.key.iter().map(|key| (operator.to_owned(), *key)).collect(), lookup)),
        Err(error @ KeysError::Configuration(_)) => Err(usage(error)),
        Err(error) => {
            eprintln!("error: {error}");
            Err(Stop(3))
        }
    }
}

/// What the text rendering says about the rules that were skipped.
pub(super) struct Notes {
    pub offline: bool,
    pub no_holder: bool,
    pub key_source: Option<keys::KeySource>,
}

/// `kynes verify`.
pub async fn verify(args: VerifyArgs) -> u8 {
    match run_verify(args).await {
        Ok(code) | Err(Stop(code)) => code,
    }
}

async fn run_verify(args: VerifyArgs) -> Result<u8, Stop> {
    let env = environment();
    let token = read_token(&args.token, &env)?;
    let config = load_config(&inputs(&args.client)?)?;
    let holder = if args.no_holder { None } else { holder(&args.holder, &env) };
    let (keys, lookup) = look_up(&token, &config).await?;
    let context = Context { now: OffsetDateTime::now_utc(), keys: &keys, revoked: lookup.revoked, holder, asked: args.grant };
    let verification = token::verify(&token, &context);
    let notes = Notes { offline: config.offline, no_holder: args.no_holder, key_source: lookup.key_source };

    if args.json {
        println!("{}", serde_json::to_string(&verification).expect("a verification serializes"));
    } else {
        print!("{}", render::verification(&verification, &context, &notes));
    }
    Ok(verify_outcome(&verification, &context))
}

/// Names the failure on standard error, and returns the exit code.
fn verify_outcome(verification: &Verification, context: &Context) -> u8 {
    if !verification.valid {
        let reason = verification.reason.unwrap_or(Reason::Malformed);
        eprintln!("error: the token is not valid: {reason}: {}", render::explain(reason, verification, context));
        return 1;
    }
    let missing: Vec<_> = verification.asked.iter().filter(|asked| !asked.held).collect();
    for asked in &missing {
        eprintln!("error: not held: {}", render::grant(&asked.grant));
    }
    if missing.is_empty() { 0 } else { 4 }
}

/// `kynes attenuate`.
pub async fn attenuate(args: AttenuateArgs) -> u8 {
    match run_attenuate(args).await {
        Ok(code) | Err(Stop(code)) => code,
    }
}

async fn run_attenuate(args: AttenuateArgs) -> Result<u8, Stop> {
    let env = environment();
    let token = read_token(&args.token, &env)?;
    let config = load_config(&inputs(&args.client)?)?;
    let Some(holder) = holder(&args.holder, &env) else {
        return Err(usage(
            "no holder identity was detected (T3CODE_THREAD_ID, or DAG_NAME and DAG_RUN_ID), so the delegation cannot name who makes it: \
             pass --as <kind>:<id>",
        ));
    };
    let (keys, lookup) = look_up(&token, &config).await?;
    let now = OffsetDateTime::now_utc();
    let expires = match args.ttl {
        Some(ttl) => Some(
            now.checked_add(ttl.try_into().map_err(|_| usage("the time to live is too long"))?)
                .ok_or_else(|| usage("the time to live is too long"))?,
        ),
        None => None,
    };
    let delegation = Delegation {
        to: args.to,
        keep: if args.keep_all { Keep::All } else { Keep::Only(args.keep) },
        directives: args.directive,
        expires,
        seal: args.seal,
    };
    let context = Context { now, keys: &keys, revoked: lookup.revoked, holder: Some(holder), asked: Vec::new() };
    match token::delegate(&token, &delegation, &context) {
        Ok(delegated) => {
            if args.json {
                println!("{}", json!({ "delegated": true, "token": delegated.as_str() }));
            } else {
                println!("{delegated}");
            }
            if config.offline {
                eprintln!("note: revocation was not checked, because the client is offline.");
            }
            Ok(0)
        }
        Err(refusal) => {
            let reason = refusal.reason();
            let message = match &refusal {
                Refusal::Invalid(verification) => {
                    format!(
                        "the token is not valid: {}",
                        render::explain(verification.reason.unwrap_or(Reason::Malformed), verification, &context)
                    )
                }
                other => other.to_string(),
            };
            eprintln!("error: cannot delegate: {reason}: {message}");
            if args.json {
                let verification = match &refusal {
                    Refusal::Invalid(verification) => serde_json::to_value(verification).expect("a verification serializes"),
                    _ => serde_json::Value::Null,
                };
                println!("{}", json!({ "delegated": false, "reason": reason, "message": message, "verification": verification }));
            }
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_to_live_is_a_positive_number_and_a_unit() {
        assert_eq!(parse_ttl("90m"), Ok(Duration::from_secs(5400)));
        assert_eq!(parse_ttl("2h"), Ok(Duration::from_secs(7200)));
        assert_eq!(parse_ttl("1d"), Ok(Duration::from_secs(86_400)));
        assert_eq!(parse_ttl("30s"), Ok(Duration::from_secs(30)));
        for bad in ["", "h", "2", "2w", "-1h", "1.5h", "0m", "2 h", "99999999999999999999d"] {
            assert!(parse_ttl(bad).is_err(), "{bad:?}");
        }
    }
}
