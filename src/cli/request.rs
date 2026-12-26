//! `kynes request`: submits a token request to the Kynes service for an operator to review, edit, approve or deny.

use std::collections::HashSet;
use std::time::Duration;

use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::agent::{AgentArgs, AgentService, Answer, ServiceError};
use super::holder::{self, Stop, usage};
use crate::identity::{self, Identity};
use crate::token::{Grant, LABEL_MAX, OPERATOR_GRANT};

#[derive(Debug, Args)]
pub struct RequestArgs {
    /// Short name for the requested token explaining what it is for (at most 200 characters).
    #[arg(long, value_name = "TEXT", required = true, value_parser = NonEmptyStringValueParser::new())]
    pub label: String,
    /// Subject identity to request the token for, written <kind>:<id>, in place of the one detected from the environment.
    #[arg(long = "as", id = "as", value_name = "KIND:ID")]
    pub subject: Option<Identity>,
    /// Ask for the operator choice grant (`operator=<handle>`).
    #[arg(long)]
    pub operator_choice: bool,
    /// Ask for the operator choice grant (`operator=<handle>`) as delegable; implies --operator-choice.
    #[arg(long)]
    pub operator_choice_delegable: bool,
    /// Ask for a non-delegable grant, written <name>=<value>. May repeat.
    #[arg(long, value_name = "NAME=VALUE")]
    pub grant: Vec<Grant>,
    /// Ask for a delegable grant, written <name>=<value>. May repeat.
    #[arg(long, value_name = "NAME=VALUE")]
    pub delegable_grant: Vec<Grant>,
    /// Suggest a directive that binds every holder. May repeat.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    pub directive: Vec<String>,
    /// Request an expiry this long from now, such as 90m, 2h or 1d.
    #[arg(long, value_name = "DURATION", value_parser = holder::parse_ttl, conflicts_with = "expires_at")]
    pub ttl: Option<Duration>,
    /// Request an expiry at this RFC 3339 timestamp, such as 2026-12-25T08:00:00Z.
    #[arg(long, value_name = "TIME", value_parser = parse_rfc3339, conflicts_with = "ttl")]
    pub expires_at: Option<OffsetDateTime>,
    /// Print the submitted request as one JSON object.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub agent: AgentArgs,
}

fn parse_rfc3339(text: &str) -> Result<OffsetDateTime, String> {
    OffsetDateTime::parse(text, &Rfc3339).map_err(|_| format!("{text:?} is not an RFC 3339 timestamp such as 2026-12-25T08:00:00Z"))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
struct SubmittedResponse {
    id: String,
    status: String,
    created_at: String,
    review_url: String,
}

/// The hash of a new pickup secret, which is not kept yet.
fn pickup_hash() -> Result<String, Stop> {
    use ring::rand::SecureRandom;
    let mut secret = [0u8; 32];
    ring::rand::SystemRandom::new().fill(&mut secret).map_err(|_| usage("the system's random number generator failed"))?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &secret);
    Ok(digest.as_ref().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// `kynes request`.
pub async fn run(args: RequestArgs) -> u8 {
    match run_inner(args).await {
        Ok(code) | Err(Stop(code)) => code,
    }
}

async fn run_inner(args: RequestArgs) -> Result<u8, Stop> {
    if args.label.chars().count() > LABEL_MAX {
        return Err(usage(format_args!("the label is longer than {LABEL_MAX} characters")));
    }
    let env = holder::environment();
    let subject = match args.subject {
        Some(subject) => subject,
        None => {
            let detected = identity::detect(&env);
            match detected.as_slice() {
                [] => {
                    return Err(usage(
                        "no subject identity was detected (T3CODE_THREAD_ID, or DAG_NAME and DAG_RUN_ID): pass --as <kind>:<id>",
                    ));
                }
                [one] => one.clone(),
                many => {
                    let listed = many.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
                    return Err(usage(format_args!("multiple identities were detected ({listed}); pass --as <kind>:<id> to choose one")));
                }
            }
        }
    };

    let mut grants = Vec::with_capacity(args.grant.len() + args.delegable_grant.len());
    let mut seen = HashSet::new();
    for (grant, delegable) in
        args.grant.into_iter().map(|grant| (grant, false)).chain(args.delegable_grant.into_iter().map(|grant| (grant, true)))
    {
        if grant.name == OPERATOR_GRANT {
            return Err(usage("a grant named operator is requested with --operator-choice or --operator-choice-delegable, not --grant"));
        }
        if !seen.insert(grant.clone()) {
            return Err(usage(format_args!("the grant {grant} is given twice")));
        }
        grants.push(json!({
            "name": grant.name,
            "value": grant.value,
            "delegable": delegable,
        }));
    }

    let now = OffsetDateTime::now_utc();
    let expires_at = match (args.ttl, args.expires_at) {
        (Some(ttl), None) => {
            let at = now
                .checked_add(ttl.try_into().map_err(|_| usage("the time to live is too long"))?)
                .ok_or_else(|| usage("the time to live is too long"))?;
            let at = at.to_offset(time::UtcOffset::UTC).replace_nanosecond(0).unwrap_or(at);
            Some(at.format(&Rfc3339).map_err(|_| usage("the expiry time could not be formatted"))?)
        }
        (None, Some(at)) => {
            if at <= now {
                return Err(usage("the expiry time must be in the future"));
            }
            let at = at.to_offset(time::UtcOffset::UTC).replace_nanosecond(0).unwrap_or(at);
            Some(at.format(&Rfc3339).map_err(|_| usage("the expiry time could not be formatted"))?)
        }
        (None, None) => None,
        (Some(_), Some(_)) => return Err(usage("--ttl and --expires-at cannot be used together")),
    };

    let operator_choice = if args.operator_choice_delegable {
        Some(json!({ "delegable": true }))
    } else if args.operator_choice {
        Some(json!({ "delegable": false }))
    } else {
        None
    };

    let payload = json!({
        "kind": "token",
        "pickup-hash": pickup_hash()?,
        "label": args.label,
        "subject": {
            "kind": subject.kind().as_str(),
            "id": subject.id(),
        },
        "operator-choice": operator_choice,
        "grants": grants,
        "directives": args.directive,
        "expires-at": expires_at,
    });

    let service = AgentService::open(&args.agent).await?;
    let submitted: SubmittedResponse = match service.post("requests", payload.to_string()).await? {
        Answer::Done(StatusCode::CREATED, body) => serde_json::from_value(body).map_err(|error| {
            eprintln!("error: the service returned an unreadable response: {error}");
            Stop(3)
        })?,
        Answer::Done(status, _) => {
            eprintln!("error: the service answered {status}");
            return Ok(3);
        }
        Answer::Refused(status, ServiceError { code, message, field }) => {
            let message = message.as_deref().unwrap_or("the service refused the token request");
            match (field.as_deref(), code.as_deref()) {
                (Some(field), _) if !field.is_empty() => eprintln!("error: token request rejected ({field}): {message}"),
                (_, Some(code)) => eprintln!("error: token request rejected ({code}): {message}"),
                _ => eprintln!("error: token request rejected ({status}): {message}"),
            }
            return Ok(1);
        }
    };
    if args.json {
        println!("{}", serde_json::to_string(&submitted).expect("a submitted response serializes"));
    } else {
        println!("Token request submitted.");
        println!("Id:         {}", submitted.id);
        println!("Status:     {}", submitted.status);
        println!("Review URL: {}", submitted.review_url);
    }
    Ok(0)
}
