//! Submitting proposed terms and limits for an operator to approve as a voucher.

use std::time::Duration;

use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::agent::AgentArgs;
use super::holder::{self, Stop, usage};
use super::pickup::{self, RequestKind, WaitArgs};
use super::request::{check_template, operator_choice, parse_rfc3339, request_grants, request_identity};
use crate::identity::Identity;
use crate::token::{Grant, LABEL_MAX};

#[derive(Debug, Args)]
pub struct RequestVoucherArgs {
    /// Start from a team template (NAME) or a personal template (OPERATOR/NAME).
    #[arg(long, value_name = "NAME")]
    template: Option<String>,
    /// Explain what the voucher is for, in at most 200 characters. Required without a template.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    label: Option<String>,
    /// State who is asking as <kind>:<id>. Defaults to the detected holder identity.
    #[arg(long = "as", value_name = "KIND:ID")]
    requester: Option<Identity>,
    /// Ask for the operator choice grant in each token.
    #[arg(long)]
    operator_choice: bool,
    /// Ask for the operator choice grant as delegable in each token.
    #[arg(long)]
    operator_choice_delegable: bool,
    /// Ask for a non-delegable grant in each token. May repeat.
    #[arg(long, value_name = "NAME=VALUE")]
    grant: Vec<Grant>,
    /// Ask for a delegable grant in each token. May repeat.
    #[arg(long, value_name = "NAME=VALUE")]
    delegable_grant: Vec<Grant>,
    /// Suggest a directive that binds every holder. May repeat.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    directive: Vec<String>,
    /// Ask for each token to last this long from signing, such as 90m, 2h or 1d.
    #[arg(long, value_name = "DURATION", value_parser = holder::parse_ttl)]
    ttl: Option<Duration>,
    /// Ask to use the voucher for this long from approval, such as 8h.
    #[arg(long, value_name = "DURATION", value_parser = holder::parse_ttl, conflicts_with = "valid_until")]
    valid_for: Option<Duration>,
    /// Ask to use the voucher until this RFC 3339 timestamp.
    #[arg(long, value_name = "TIME", value_parser = parse_rfc3339)]
    valid_until: Option<OffsetDateTime>,
    /// Ask for at most this many tokens.
    #[arg(long, value_name = "NUMBER", value_parser = clap::value_parser!(i64).range(1..))]
    max_tokens: Option<i64>,
    #[command(flatten)]
    wait: WaitArgs,
    /// Print the outcome as one JSON object.
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    agent: AgentArgs,
}

pub async fn run(args: RequestVoucherArgs) -> u8 {
    pickup::submit(RequestKind::Voucher, async { content(&args) }, &args.agent, &args.wait, args.json).await
}

fn content(args: &RequestVoucherArgs) -> Result<Map<String, Value>, Stop> {
    check_template(args.template.as_deref())?;
    if args.label.is_none() && args.template.is_none() {
        return Err(usage("say what the voucher is for with --label or --template"));
    }
    if args.label.as_ref().is_some_and(|label| label.chars().count() > LABEL_MAX) {
        return Err(usage(format_args!("the label is longer than {LABEL_MAX} characters")));
    }
    let requester = request_identity(args.requester.as_ref(), "requester")?;
    let grants = request_grants(&args.grant, &args.delegable_grant)?;
    let now = OffsetDateTime::now_utc();
    let seconds = |duration: Duration, flag: &str| {
        duration
            .try_into()
            .ok()
            .and_then(|duration: time::Duration| now.checked_add(duration))
            .map(|_| duration.as_secs())
            .ok_or_else(|| usage(format_args!("the duration given with {flag} is too long")))
    };
    let mut limits = Map::new();
    if let Some(count) = args.max_tokens {
        limits.insert("max-tokens".to_owned(), json!(count));
    }
    if let Some(duration) = args.valid_for {
        limits.insert("valid-for-seconds".to_owned(), json!(seconds(duration, "--valid-for")?));
    }
    if let Some(deadline) = args.valid_until {
        if deadline <= now {
            return Err(usage("the time given with --valid-until must be in the future"));
        }
        let deadline = deadline
            .checked_to_offset(time::UtcOffset::UTC)
            .and_then(|at| at.format(&Rfc3339).ok())
            .ok_or_else(|| usage("the time given with --valid-until could not be formatted in UTC"))?;
        limits.insert("expires-at".to_owned(), json!(deadline));
    }
    let mut content = Map::new();
    content.insert("requested-by".to_owned(), json!({ "kind": requester.kind().as_str(), "id": requester.id() }));
    content.insert("operator-choice".to_owned(), json!(operator_choice(args.operator_choice, args.operator_choice_delegable)));
    content.insert("grants".to_owned(), json!(grants));
    content.insert("directives".to_owned(), json!(args.directive));
    if let Some(template) = &args.template {
        content.insert("template".to_owned(), json!(template));
    }
    if let Some(label) = &args.label {
        content.insert("label".to_owned(), json!(label));
    }
    if let Some(ttl) = args.ttl {
        content.insert("lifetime-seconds".to_owned(), json!(seconds(ttl, "--ttl")?));
    }
    if !limits.is_empty() {
        content.insert("limits".to_owned(), json!(limits));
    }
    Ok(content)
}
