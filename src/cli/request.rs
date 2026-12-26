//! `kynes request`: submits a token request to the Kynes service, for an operator to review, edit, approve or deny, or for a voucher to approve at once.

use std::collections::HashSet;
use std::time::Duration;

use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::agent::AgentArgs;
use super::holder::{self, Stop, usage};
use super::pickup::{self, WaitArgs};
use super::voucher::{Voucher, VoucherSource};
use crate::identity::{self, Identity};
use crate::token::{self, Grant, LABEL_MAX, OPERATOR_GRANT};

#[derive(Debug, Args)]
pub struct RequestArgs {
    #[command(flatten)]
    pub voucher: VoucherSource,
    /// Short name for the requested token explaining what it is for (at most 200 characters). Required without a template or a voucher, and an error with a voucher, which states it.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    pub label: Option<String>,
    /// Start from a team template (NAME) or a personal template (OPERATOR/NAME). An error with a voucher, which has terms of its own.
    #[arg(long, value_name = "NAME")]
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
    /// Ask for a non-delegable grant, written <name>=<value>. May repeat. With a voucher, the token holds what the grant and operator choice flags name and nothing else, or without any of them all that the voucher does.
    #[arg(long, value_name = "NAME=VALUE")]
    pub grant: Vec<Grant>,
    /// Ask for a delegable grant, written <name>=<value>. May repeat.
    #[arg(long, value_name = "NAME=VALUE")]
    pub delegable_grant: Vec<Grant>,
    /// Ask for a token with none of the voucher's grants. Needs a voucher.
    #[arg(long, conflicts_with_all = ["grant", "delegable_grant", "operator_choice", "operator_choice_delegable"])]
    pub no_grants: bool,
    /// Suggest a directive that binds every holder. May repeat. An error with a voucher, which states its own.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    pub directive: Vec<String>,
    /// Request a token that lasts this long, counted from when it is signed, such as 90m, 2h or 1d. With a voucher, no longer than its tokens last.
    #[arg(long, value_name = "DURATION", value_parser = holder::parse_ttl, conflicts_with = "expires_at")]
    pub ttl: Option<Duration>,
    /// Request an expiry at this RFC 3339 timestamp, such as 2026-12-25T08:00:00Z. With a voucher, no later than its tokens expire.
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

pub(super) fn parse_rfc3339(text: &str) -> Result<OffsetDateTime, String> {
    OffsetDateTime::parse(text, &Rfc3339).map_err(|_| format!("{text:?} is not an RFC 3339 timestamp such as 2026-12-25T08:00:00Z"))
}

/// Checks the flags that depend on whether a voucher is presented. It may come from a variable that an earlier command left behind, so the message says where from.
fn check_flags(args: &RequestArgs, voucher: Option<&Voucher>) -> Result<(), Stop> {
    let given = [("--label", args.label.is_some()), ("--directive", !args.directive.is_empty()), ("--template", args.template.is_some())];
    match (voucher, &args.label) {
        (Some(Voucher { source, .. }), _) => match given.iter().find(|(_, given)| *given) {
            Some((flag, _)) => Err(usage(format_args!(
                "{flag} cannot be given with a voucher, which states the terms of every token, and {source} gives one: leave out {flag}, \
                 or the voucher to ask an operator instead"
            ))),
            None => Ok(()),
        },
        (None, _) if args.no_grants => Err(usage("--no-grants is for a request that presents a voucher: without one, name no grant")),
        (None, None) if args.template.is_some() => Ok(()),
        (None, None) => Err(usage(
            "say what the token is for with --label or --template, or present a voucher with --voucher-file, --voucher-stdin or KYNES_VOUCHER",
        )),
        (None, Some(label)) if label.chars().count() > LABEL_MAX => {
            Err(usage(format_args!("the label is longer than {LABEL_MAX} characters")))
        }
        (None, Some(_)) => Ok(()),
    }
}

/// `kynes request`.
pub async fn run(args: RequestArgs) -> u8 {
    // The content is made within the time that --timeout gives, because reading a voucher can take any time.
    pickup::submit(pickup::RequestKind::Token, content(&args), &args.agent, &args.wait, args.json).await
}

/// What the request asks for, without its kind and pickup hash.
async fn content(args: &RequestArgs) -> Result<Map<String, Value>, Stop> {
    let voucher = args.voucher.read().await?;
    check_flags(args, voucher.as_ref())?;
    check_template(args.template.as_deref())?;
    let subject = request_identity(args.subject.as_ref(), "subject")?;
    let grants = request_grants(&args.grant, &args.delegable_grant)?;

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

    let operator_choice = operator_choice(args.operator_choice, args.operator_choice_delegable);

    let names_grants = !grants.is_empty() || operator_choice.is_some() || args.no_grants;
    let mut content = vec![("subject", json!({ "kind": subject.kind().as_str(), "id": subject.id() })), ("expires-at", json!(expires_at))];
    if let Some(voucher) = &voucher {
        content.push(("voucher", json!(voucher.text.expose())));
    } else {
        content.push(("directives", json!(args.directive)));
        content.extend(args.label.as_ref().map(|label| ("label", json!(label))));
        content.extend(args.template.as_ref().map(|template| ("template", json!(template))));
    }
    // To a voucher, either field says that the token is to hold what the two name and nothing else.
    if voucher.is_none() || names_grants {
        content.extend([("operator-choice", json!(operator_choice)), ("grants", json!(grants))]);
    }
    // Without a time to live the field is left out, because a service that has no lifetimes yet refuses it.
    content.extend(args.ttl.map(|ttl| ("lifetime-seconds", json!(ttl.as_secs()))));
    Ok(content.into_iter().map(|(name, value)| (name.to_owned(), value)).collect())
}

pub(super) fn check_template(template: Option<&str>) -> Result<(), Stop> {
    if let Some(template) = template {
        let (owner, name) = template.split_once('/').map_or((None, template), |(owner, name)| (Some(owner), name));
        if !token::is_grant_name(name) || owner.is_some_and(|owner| !token::is_handle(owner)) {
            return Err(usage("give a template name, or operator/name for a personal template"));
        }
    }
    Ok(())
}

pub(super) fn request_identity(given: Option<&Identity>, role: &str) -> Result<Identity, Stop> {
    if let Some(given) = given {
        return Ok(given.clone());
    }
    let detected = identity::detect(&holder::environment());
    match detected.as_slice() {
        [] => Err(usage(format_args!(
            "no {role} identity was detected (T3CODE_THREAD_ID, or DAG_NAME and DAG_RUN_ID): pass --as <kind>:<id>"
        ))),
        [one] => Ok(one.clone()),
        many => {
            let listed = many.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            Err(usage(format_args!("multiple identities were detected ({listed}); pass --as <kind>:<id> to choose one")))
        }
    }
}

pub(super) fn request_grants(grant: &[Grant], delegable_grant: &[Grant]) -> Result<Vec<Value>, Stop> {
    let mut grants = Vec::with_capacity(grant.len() + delegable_grant.len());
    let mut seen = HashSet::new();
    for (grant, delegable) in grant.iter().map(|grant| (grant, false)).chain(delegable_grant.iter().map(|grant| (grant, true))) {
        if grant.name == OPERATOR_GRANT {
            return Err(usage("a grant named operator is requested with --operator-choice or --operator-choice-delegable, not --grant"));
        }
        if !seen.insert(grant) {
            return Err(usage(format_args!("the grant {grant} is given twice")));
        }
        grants.push(json!({ "name": grant.name, "value": grant.value, "delegable": delegable }));
    }
    Ok(grants)
}

pub(super) fn operator_choice(choice: bool, delegable: bool) -> Option<Value> {
    (choice || delegable).then(|| json!({ "delegable": delegable }))
}
