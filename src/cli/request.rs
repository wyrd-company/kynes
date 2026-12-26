//! `kynes request`: submits a token request to the Kynes service for an operator to review, edit, approve or deny.

use std::collections::HashSet;
use std::time::Duration;

use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::agent::AgentArgs;
use super::holder::{self, Stop, usage};
use super::pickup::{self, WaitArgs};
use crate::identity::{self, Identity};
use crate::token::{self, Grant, LABEL_MAX, OPERATOR_GRANT};

#[derive(Debug, Args)]
pub struct RequestArgs {
    /// Short name explaining what the token is for (at most 200 characters). Required unless a template is named.
    #[arg(long, value_name = "TEXT", required_unless_present = "template", value_parser = NonEmptyStringValueParser::new())]
    pub label: Option<String>,
    /// Start from a team template (NAME) or a personal template (OPERATOR/NAME).
    #[arg(long, value_name = "NAME", value_parser = parse_template)]
    pub template: Option<String>,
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
    /// Request a token that lasts this long, counted from when it is signed, such as 90m, 2h or 1d.
    #[arg(long, value_name = "DURATION", value_parser = holder::parse_ttl, conflicts_with = "expires_at")]
    pub ttl: Option<Duration>,
    /// Request an expiry at this RFC 3339 timestamp, such as 2026-12-25T08:00:00Z.
    #[arg(long, value_name = "TIME", value_parser = parse_rfc3339, conflicts_with = "ttl")]
    pub expires_at: Option<OffsetDateTime>,
    #[command(flatten)]
    pub wait: WaitArgs,
    /// Print the outcome as one JSON object.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub agent: AgentArgs,
}

fn parse_template(text: &str) -> Result<String, String> {
    let (owner, name) = text.split_once('/').map_or((None, text), |(owner, name)| (Some(owner), name));
    if !token::is_grant_name(name) || owner.is_some_and(|owner| !token::is_handle(owner)) {
        return Err("give a template name, or operator/name for a personal template".to_owned());
    }
    Ok(text.to_owned())
}

fn parse_rfc3339(text: &str) -> Result<OffsetDateTime, String> {
    OffsetDateTime::parse(text, &Rfc3339).map_err(|_| format!("{text:?} is not an RFC 3339 timestamp such as 2026-12-25T08:00:00Z"))
}

/// `kynes request`.
pub async fn run(args: RequestArgs) -> u8 {
    match run_inner(args).await {
        Ok(code) | Err(Stop(code)) => code,
    }
}

async fn run_inner(args: RequestArgs) -> Result<u8, Stop> {
    if args.label.as_ref().is_some_and(|label| label.chars().count() > LABEL_MAX) {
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
    let expires_at = match args.expires_at {
        Some(at) if at <= now => return Err(usage("the expiry time must be in the future")),
        Some(at) => {
            let at = at.checked_to_offset(time::UtcOffset::UTC).ok_or_else(|| usage("the expiry time is after the year 9999"))?;
            let at = at.replace_nanosecond(0).unwrap_or(at);
            Some(at.format(&Rfc3339).map_err(|_| usage("the expiry time could not be formatted"))?)
        }
        None => None,
    };
    if let Some(ttl) = args.ttl {
        let lasts = ttl.try_into().ok().and_then(|ttl: time::Duration| now.checked_add(ttl));
        lasts.ok_or_else(|| usage("the time to live is too long"))?;
    }

    let operator_choice = if args.operator_choice_delegable {
        Some(json!({ "delegable": true }))
    } else if args.operator_choice {
        Some(json!({ "delegable": false }))
    } else {
        None
    };

    let content = [
        ("subject", json!({ "kind": subject.kind().as_str(), "id": subject.id() })),
        ("operator-choice", json!(operator_choice)),
        ("grants", json!(grants)),
        ("directives", json!(args.directive)),
        ("expires-at", json!(expires_at)),
    ];
    // Without a time to live the field is left out, because a service that has no lifetimes yet refuses it.
    let lifetime = args.ttl.map(|ttl| ("lifetime-seconds", json!(ttl.as_secs())));
    let label = args.label.map(|label| ("label", json!(label)));
    let template = args.template.map(|template| ("template", json!(template)));
    let content = content.into_iter().chain(lifetime).chain(label).chain(template).map(|(name, value)| (name.to_owned(), value)).collect();
    Ok(pickup::submit("token", content, &args.agent, &args.wait, args.json).await)
}
