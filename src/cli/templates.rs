//! The team templates a configured client can read.

use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use serde::Deserialize;
use serde_json::Value;

use super::agent::{AgentArgs, AgentService, Answer};
use super::answers::Defined;
use super::holder::{Stop, usage};
use super::output::{say, show};
use super::render::is_plain;
use crate::token;

#[derive(Debug, Args)]
pub struct TemplatesArgs {
    /// Print only the team template with this name
    #[arg(value_name = "NAME", value_parser = NonEmptyStringValueParser::new())]
    name: Option<String>,
    /// Print the team's templates as a JSON array, or one named template as a JSON object.
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    agent: AgentArgs,
}

/// Values already checked against the API definition. Keep the entries as
/// received for JSON output, including whether optional fields are present.
#[derive(Deserialize)]
#[serde(transparent)]
struct Templates(Vec<Value>);

impl Defined for Templates {
    const ENDPOINT: (&'static str, &'static str) = ("get", "/api/agent/templates");
}

pub async fn run(args: TemplatesArgs) -> u8 {
    match list(args).await {
        Ok(()) => 0,
        Err(Stop(code)) => code,
    }
}

async fn list(args: TemplatesArgs) -> Result<(), Stop> {
    if args.name.as_deref().is_some_and(|name| !token::is_grant_name(name)) {
        return Err(usage(
            "a team template name starts with a lower-case letter or digit and uses only lower-case letters, digits and hyphens",
        ));
    }
    let service = AgentService::open(&args.agent, None).await?;
    let templates = team_templates(&service).await?;
    let selected = match args.name {
        Some(name) => {
            let Some(template) = templates.into_iter().find(|entry| entry["name"] == name) else {
                say!("error: no team template is named {name:?}");
                return Err(Stop(1));
            };
            template
        }
        None => Value::Array(templates),
    };
    if args.json {
        show!("{selected}");
    } else {
        let entries = selected.as_array().map_or(std::slice::from_ref(&selected), Vec::as_slice);
        if entries.is_empty() {
            show!("No team templates.");
        }
        for entry in entries {
            print_template(entry);
        }
        if !entries.is_empty() {
            show!("A template grants nothing. Its directives bind nobody until a signed token states them.");
        }
    }
    Ok(())
}

pub(super) async fn team_templates(service: &AgentService) -> Result<Vec<Value>, Stop> {
    match service.get().await? {
        Answer::Done(Templates(templates)) => Ok(templates),
        Answer::Refused(error) => {
            say!("error: {}", error.message);
            Err(Stop(3))
        }
        Answer::None(reason) => {
            say!("error: {reason}");
            Err(Stop(3))
        }
    }
}

pub(super) fn print_template(entry: &Value) {
    let name = entry["name"].as_str().expect("the template name was checked");
    show!("{name} (revision {})", entry["revision"]);
    show!("  --template {name}");
    print_terms(entry);
    let valid_for = entry["limits"]["valid-for-seconds"].as_u64();
    let max_tokens = entry["limits"]["max-tokens"].as_u64();
    if valid_for.is_some() || max_tokens.is_some() {
        show!("  Voucher limits (ignored for token requests)");
        if let Some(seconds) = valid_for {
            show!("    --valid-for {}", duration(seconds));
        }
        if let Some(tokens) = max_tokens {
            show!("    --max-tokens {tokens}");
        }
    }
}

pub(super) fn print_terms(entry: &Value) {
    show!("  --label={}", shell_word(entry["label"].as_str().expect("the label was checked")));
    if let Some(delegable) = entry["operator-choice"]["delegable"].as_bool() {
        show!("  {}", if delegable { "--operator-choice-delegable" } else { "--operator-choice" });
    }
    for row in entry["grants"].as_array().into_iter().flatten() {
        let flag = if row["delegable"] == true { "--delegable-grant" } else { "--grant" };
        let name = row["name"].as_str().expect("the grant name was checked");
        match row["value"].as_str() {
            Some(value) => show!("  {flag}={}", shell_word(&format!("{name}={value}"))),
            None => show!("  {flag} {name}=<value> (blank)"),
        }
    }
    for directive in entry["directives"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        show!("  --directive={}", shell_word(directive));
    }
    match entry["lifetime-seconds"].as_u64() {
        Some(seconds) => show!("  --ttl {}", duration(seconds)),
        None => show!("  Tokens never expire."),
    }
}

/// The longest exact unit a duration flag accepts.
pub(super) fn duration(seconds: u64) -> String {
    for (unit, suffix) in [(86_400, "d"), (3600, "h"), (60, "m")] {
        if seconds.is_multiple_of(unit) {
            return format!("{}{suffix}", seconds / unit);
        }
    }
    format!("{seconds}s")
}

fn needs_escape(character: char) -> bool {
    !matches!(character, '\'' | '"' | '\\') && !is_plain(character)
}

/// Quote as a shell word, with a visible escape for characters verification also marks.
fn shell_word(text: &str) -> String {
    if text.chars().any(needs_escape) {
        let mut escaped = String::new();
        for character in text.chars() {
            match character {
                '\\' | '\'' => {
                    escaped.push('\\');
                    escaped.push(character);
                }
                other if needs_escape(other) => {
                    use std::fmt::Write;
                    let point = u32::from(other);
                    if point <= 0x7f {
                        write!(escaped, "\\x{point:02x}").unwrap();
                    } else if point <= 0xffff {
                        write!(escaped, "\\u{point:04x}").unwrap();
                    } else {
                        write!(escaped, "\\U{point:08x}").unwrap();
                    }
                }
                other => escaped.push(other),
            }
        }
        format!("$'{escaped}'")
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}
