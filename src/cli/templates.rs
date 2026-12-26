//! The team templates a configured client can read.

use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use serde::Deserialize;
use serde_json::Value;

use super::agent::{AgentArgs, AgentService, Answer};
use super::answers::Defined;
use super::holder::{Stop, usage};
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
    let Templates(templates) = match service.get().await? {
        Answer::Done(templates) => templates,
        Answer::Refused(error) => {
            eprintln!("error: {}", error.message);
            return Err(Stop(3));
        }
        Answer::None(reason) => {
            eprintln!("error: {reason}");
            return Err(Stop(3));
        }
    };
    let selected = match args.name {
        Some(name) => {
            let Some(template) = templates.into_iter().find(|entry| entry["name"] == name) else {
                eprintln!("error: no team template is named {name:?}");
                return Err(Stop(1));
            };
            template
        }
        None => Value::Array(templates),
    };
    if args.json {
        println!("{selected}");
    } else {
        let entries = selected.as_array().map_or(std::slice::from_ref(&selected), Vec::as_slice);
        if entries.is_empty() {
            println!("No team templates.");
        }
        for entry in entries {
            print_template(entry);
        }
        if !entries.is_empty() {
            println!("A template grants nothing. Its directives bind nobody until a signed token states them.");
        }
    }
    Ok(())
}

fn print_template(entry: &Value) {
    let name = entry["name"].as_str().expect("the template name was checked");
    println!("{name} (revision {})", entry["revision"]);
    println!("  --template {name}");
    println!("  --label={}", shell_word(entry["label"].as_str().expect("the label was checked")));
    if let Some(delegable) = entry["operator-choice"]["delegable"].as_bool() {
        println!("  {}", if delegable { "--operator-choice-delegable" } else { "--operator-choice" });
    }
    for row in entry["grants"].as_array().into_iter().flatten() {
        let flag = if row["delegable"] == true { "--delegable-grant" } else { "--grant" };
        let name = row["name"].as_str().expect("the grant name was checked");
        match row["value"].as_str() {
            Some(value) => println!("  {flag}={}", shell_word(&format!("{name}={value}"))),
            None => println!("  {flag} {name}=<value> (blank)"),
        }
    }
    for directive in entry["directives"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        println!("  --directive={}", shell_word(directive));
    }
    if let Some(seconds) = entry["lifetime-seconds"].as_u64() {
        println!("  --ttl {seconds}s");
    }
    if let Some(seconds) = entry["limits"]["valid-for-seconds"].as_u64() {
        println!("  --valid-for {seconds}s");
    }
    if let Some(tokens) = entry["limits"]["max-tokens"].as_u64() {
        println!("  --max-tokens {tokens}");
    }
}

// Quote terminal text as a shell word. Bash-style escapes keep control
// characters out of the terminal while retaining the form of the flag.
fn shell_word(text: &str) -> String {
    if text.chars().any(char::is_control) {
        let escaped: String = text
            .chars()
            .map(|character| match character {
                '\u{0}'..='\u{1f}' | '\u{7f}' => format!("\\x{:02x}", u32::from(character)),
                '\\' | '\'' => format!("\\{character}"),
                other if other.is_control() => format!("\\u{:04x}", u32::from(other)),
                other => other.to_string(),
            })
            .collect();
        format!("$'{escaped}'")
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}
