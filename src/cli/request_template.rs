//! Propose a template from the JSON printed by `kynes templates <name> --json`.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use serde_json::{Map, Value, json};

use super::agent::{AgentArgs, AgentService};
use super::holder::{Stop, usage};
use super::pickup::{self, RequestId, WaitArgs};
use super::request::request_identity;
use super::templates::team_templates;
use super::voucher;
use crate::identity::Identity;
use crate::token;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Scope {
    Personal,
    Team,
}

#[derive(Debug, Args)]
pub struct RequestTemplateArgs {
    /// The proposed template as one JSON object. Use - to read from standard input.
    #[arg(long, value_name = "PATH")]
    file: PathBuf,
    /// Scope for a new template. Defaults to team. Omit for a revision.
    #[arg(long, value_enum)]
    scope: Option<Scope>,
    /// Who says they are asking, written <kind>:<id>. Defaults to the detected identity.
    #[arg(long = "as", id = "as", value_name = "KIND:ID")]
    author: Option<Identity>,
    #[command(flatten)]
    wait: WaitArgs,
    /// Print the outcome as one JSON object.
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    agent: AgentArgs,
}

pub async fn run(args: RequestTemplateArgs) -> u8 {
    pickup::submit_prepared(pickup::RequestKind::Template, &args.agent, &args.wait, args.json, async |service| {
        let author = request_identity(args.author.as_ref(), "subject")?;
        prepare(service, args.file, args.scope, author).await
    })
    .await
}

async fn prepare(service: &AgentService, file: PathBuf, scope: Option<Scope>, author: Identity) -> Result<Map<String, Value>, Stop> {
    // An open pipe can wait indefinitely. A dedicated reader lets the command
    // finish at its deadline even if the input has not closed.
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = send.send(read(&file));
        })
        .map_err(|error| usage(format_args!("cannot start reading the template: {error}")))?;
    let body = receive
        .await
        .map_err(|_| usage("could not read the template"))?
        .map_err(|error| usage(format_args!("could not read --file: {error}")))?;
    if voucher::is_in(&body) {
        return Err(usage("--file contains the text of a voucher, which whoever reads the proposal could use"));
    }
    let Value::Object(mut body) = body else {
        return Err(usage("expected one JSON object in --file"));
    };
    const TERMS: &[&str] = &["label", "operator-choice", "grants", "directives", "lifetime-seconds", "limits"];
    if let Some(field) = body.keys().find(|key| !TERMS.contains(&key.as_str()) && !matches!(key.as_str(), "id" | "name" | "revision")) {
        return Err(if field == "scope" {
            usage("scope is not a field in --file: use --scope for a new template")
        } else {
            usage(format_args!("unknown field {field:?} in --file: use the fields printed by `kynes templates <name> --json`"))
        });
    }
    let name = body
        .remove("name")
        .filter(|name| name.as_str().is_some_and(token::is_grant_name))
        .ok_or_else(|| usage("give a template name with lower-case letters, digits and hyphens, starting with a letter or digit"))?;
    let revision = body.remove("revision");
    if let Some(id) = body.remove("id") {
        let id: RequestId = id
            .as_str()
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| usage("give the id of the template as printed by `kynes templates <name> --json`"))?;
        let revision = revision
            .and_then(|value| value.as_i64())
            .filter(|number| *number >= 1)
            .ok_or_else(|| usage("a template with an id needs its current revision number"))?;
        if scope.is_some() {
            return Err(usage("--scope applies only to a new template; a revision keeps the template's scope"));
        }
        let id = id.to_string();
        let team = team_templates(service).await?;
        if team.iter().any(|entry| entry["id"] == id && entry["name"] != name) {
            return Err(usage("a revision keeps the template's name; remove its id to propose a new template"));
        }
        body.insert("revises".to_owned(), json!(id));
        body.insert("replaces".to_owned(), json!(revision));
    } else {
        body.insert("name".to_owned(), name);
        if let Some(scope) = scope {
            body.insert(
                "scope".to_owned(),
                json!(match scope {
                    Scope::Personal => "personal",
                    Scope::Team => "team",
                }),
            );
        }
    }
    body.insert("requested-by".to_owned(), json!({ "kind": author.kind().as_str(), "id": author.id() }));
    Ok(body)
}

fn read(file: &Path) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let mut bytes = Vec::new();
    if file == Path::new("-") {
        io::stdin().lock().take(65_537).read_to_end(&mut bytes)?;
    } else {
        fs::File::open(file)?.take(65_537).read_to_end(&mut bytes)?;
    }
    if bytes.len() > 65_536 {
        return Err(io::Error::other("a template file must be at most 64 KiB").into());
    }
    // serde's diagnostic can repeat a supplied value. Keep the location only.
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::other(format!("expected one JSON object at line {}, column {}", error.line(), error.column())).into())
}
