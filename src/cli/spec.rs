//! `docs/specifications/command-line.cli.json`, derived from the command
//! line's definitions: every command, flag, environment variable and exit
//! code, in the ontology's CLI command specification format. A test compares
//! the committed file with [`spec`], so the binary and the file cannot drift.

use clap::{ArgAction, CommandFactory};
use serde_json::{Map, Value, json};

use super::Cli;
use super::holder::TOKEN_ENV;
use super::voucher::VOUCHER_ENV;
use crate::config::credentials::CREDENTIALS_ENV;
use crate::config::{CONFIG_ENV, Mode};

/// The ontology's format for a CLI command specification.
pub const FORMAT: &str = "https://commonclischema.org/draft/2026-04/schema";

/// The environment variables that stand in for an option, by the option's id.
fn env_vars(id: &str) -> Vec<String> {
    match id {
        "config" => vec![CONFIG_ENV.to_owned()],
        "credentials" => vec![CREDENTIALS_ENV.to_owned()],
        "token_file" | "token_stdin" => vec![TOKEN_ENV.to_owned()],
        "voucher_file" | "voucher_stdin" => vec![VOUCHER_ENV.to_owned()],
        "as" => ["T3CODE_THREAD_ID", "DAG_NAME", "DAG_RUN_ID"].map(str::to_owned).to_vec(),
        _ => [Mode::Client, Mode::Server]
            .iter()
            .flat_map(|mode| mode.settings())
            .filter(|setting| setting.flag.as_deref() == Some(id) || setting.flag.as_ref().is_some_and(|flag| id == format!("no-{flag}")))
            .map(|setting| setting.env.clone())
            .collect(),
    }
}

fn value_type(arg: &clap::Arg) -> Value {
    let possible: Vec<String> = arg.get_possible_values().iter().map(|value| value.get_name().to_owned()).collect();
    if !possible.is_empty() {
        return json!({ "type": "enum", "values": possible });
    }
    let name = arg.get_value_names().and_then(|names| names.first()).map(|name| name.as_str().to_owned()).unwrap_or_default();
    let kind = match name.as_str() {
        "PATH" => "path",
        "URL" => "url",
        "DURATION" => "duration",
        "JSON" => "string",
        _ => "string",
    };
    json!({ "type": kind })
}

fn text(styled: Option<&clap::builder::StyledStr>) -> Option<String> {
    styled.map(|styled| styled.to_string().trim().to_owned()).filter(|text| !text.is_empty())
}

fn option(command: &clap::Command, arg: &clap::Arg) -> Value {
    let mut flags: Vec<String> = arg.get_long().map(|long| format!("--{long}")).into_iter().collect();
    flags.extend(arg.get_short().map(|short| format!("-{short}")));
    let takes_value = matches!(arg.get_action(), ArgAction::Set | ArgAction::Append);
    let mut object = Map::new();
    object.insert("name".into(), json!(arg.get_id().as_str().replace('_', "-")));
    object.insert("flags".into(), json!(flags));
    object.insert("kind".into(), json!(if takes_value { "option" } else { "flag" }));
    if let Some(description) = text(arg.get_long_help().or(arg.get_help())) {
        object.insert("description".into(), json!(description));
    }
    if takes_value {
        object.insert("value".into(), value_type(arg));
    }
    object.insert("required".into(), json!(arg.is_required_set()));
    object.insert("repeatable".into(), json!(matches!(arg.get_action(), ArgAction::Append)));
    if let Some(default) = arg.get_default_values().first().filter(|_| takes_value) {
        object.insert("default".into(), json!(default.to_string_lossy()));
    }
    let conflicts: Vec<String> =
        command.get_arg_conflicts_with(arg).iter().map(|other| other.get_id().as_str().replace('_', "-")).collect();
    if !conflicts.is_empty() {
        object.insert("conflicts-with".into(), json!(conflicts));
    }
    let env = env_vars(arg.get_id().as_str());
    if !env.is_empty() {
        object.insert("env-vars".into(), json!(env));
    }
    Value::Object(object)
}

fn command(command: &clap::Command, path: &mut Vec<String>) -> Value {
    let mut object = Map::new();
    object.insert("name".into(), json!(command.get_name()));
    if let Some(summary) = text(command.get_about()) {
        object.insert("summary".into(), json!(summary));
    }
    object.insert("mode".into(), json!("non-interactive"));
    let positionals: Vec<Value> = command
        .get_positionals()
        .map(|arg| {
            let description = text(arg.get_long_help().or(arg.get_help())).unwrap_or_default();
            json!({ "name": arg.get_id().as_str(), "description": description, "required": arg.is_required_set(), "value": value_type(arg) })
        })
        .collect();
    if !positionals.is_empty() {
        object.insert("positional-arguments".into(), json!(positionals));
    }
    let options: Vec<Value> = command.get_arguments().filter(|arg| !arg.is_positional()).map(|arg| option(command, arg)).collect();
    if !options.is_empty() {
        object.insert("options".into(), json!(options));
    }
    let subcommands: Vec<Value> = command
        .get_subcommands()
        .map(|sub| {
            path.push(sub.get_name().to_owned());
            let value = self::command(sub, path);
            path.pop();
            value
        })
        .collect();
    if !subcommands.is_empty() {
        object.insert("subcommands".into(), json!(subcommands));
    }
    let at: Vec<&str> = path.iter().map(String::as_str).collect();
    let codes = super::exit_codes(&at);
    if !codes.is_empty() {
        let mut modes = vec![json!({ "name": "text", "machine-readable": false })];
        if command.get_arguments().any(|arg| arg.get_id() == "json") {
            modes.push(json!({ "name": "json", "machine-readable": true }));
        }
        let codes: Vec<Value> = codes.iter().map(|(code, meaning)| json!({ "code": code, "meaning": meaning })).collect();
        object.insert("output".into(), json!({ "modes": modes, "exit-codes": codes }));
    }
    let examples = super::examples(&at);
    if !examples.is_empty() {
        object.insert("examples".into(), json!(examples));
    }
    Value::Object(object)
}

/// The command line as `command-line.cli.json` holds it.
pub fn spec() -> Value {
    let mut root = Cli::command();
    root.build();
    let global: Vec<Value> = root.get_arguments().map(|arg| option(&root, arg)).collect();
    let commands: Vec<Value> = root.get_subcommands().map(|sub| command(sub, &mut vec![sub.get_name().to_owned()])).collect();
    json!({
        "$schema": FORMAT,
        "tool": {
            "name": root.get_name(),
            "mode": "non-interactive",
            "summary": text(root.get_about()).unwrap_or_default(),
        },
        "global-options": global,
        "commands": commands,
        "notes": [
            "Generated from the command line's definitions in src/cli. `KYNES_BLESS=1 cargo test --test command_line` rewrites it; a test fails when it and the binary differ.",
            "No command takes a token as an argument or a flag value: verify and attenuate read it from KYNES_TOKEN, --token-file or --token-stdin, and a flag wins over the variable.",
            "No command takes a voucher as an argument or a flag value: request reads it from KYNES_VOUCHER, --voucher-file or --voucher-stdin, and a flag wins over the variable.",
            "The settings' flags and environment variables are derived from docs/specifications/configuration.client.schema.json and configuration.server.schema.json, as docs/specifications/configuration.yml says.",
        ],
    })
}

/// [`spec`] as the committed file holds it: two-space JSON and a final newline.
pub fn spec_text() -> String {
    let mut text = serde_json::to_string_pretty(&spec()).expect("the specification serializes");
    text.push('\n');
    text
}
