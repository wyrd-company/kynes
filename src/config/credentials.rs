//! The client's credentials file: the name and secret this client has at each
//! service, by the service's URL.
//!
//! It is a file of its own, read only for a command that sends the secret,
//! because a `client.yml` with a new setting would be refused by an installed
//! release that does not know it. It has the client's files' places and
//! rules, but no variable or flag sets anything in it, and a higher file's
//! entry for a service replaces the lower one's whole.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use reqwest::Url;
use serde_json::Value;

use super::layer::{self, Source};
use super::merge::Merged;
use super::model;
use super::schema::Schema;
use super::secret::Secret;
use super::vault::{hide_userinfo, server_id};
use super::{Inputs, Problem, Problems, redacted, sources};

/// The environment variable that names a credentials file in place of the
/// default locations.
pub const CREDENTIALS_ENV: &str = "KYNES_CREDENTIALS";

/// The file's name in the system and user directories.
pub const FILE_NAME: &str = "credentials.yml";

/// The JSON Schema of a credentials file, as committed.
pub fn schema() -> &'static str {
    Schema::CREDENTIALS
}

/// What this client is called at one service, and the source of its secret.
#[derive(Clone, Debug)]
pub struct Credential {
    pub name: String,
    pub secret: Secret,
}

/// The client's credentials, by the service they are for.
#[derive(Clone, Debug, Default)]
pub struct Credentials(BTreeMap<String, Credential>);

impl Credentials {
    /// The credentials for the service at `url`, compared by scheme, host,
    /// port and path, so no other service is ever sent them.
    pub fn for_service(&self, url: &Url) -> Option<&Credential> {
        self.0.get(&server_id(url))
    }
}

/// The merged credentials as the files gave them, for `config show`.
pub(super) struct Shown {
    pub files: Vec<PathBuf>,
    merged: Merged,
}

impl Shown {
    /// The entries, redacted as the settings are, their URLs too.
    pub fn redacted(&self) -> Value {
        match redacted(Schema::credentials(), &self.merged) {
            Value::Object(entries) => entries.into_iter().map(|(url, entry)| (hide_userinfo(&url), entry)).collect(),
            other => other,
        }
    }

    /// The source of each value, by a path that starts with the URL as
    /// [`Shown::redacted`] shows it.
    pub fn sources(&self) -> BTreeMap<String, Source> {
        sources(&self.merged, |path| [&[hide_userinfo(&path[0])], &path[1..]].concat())
    }
}

/// Loads and validates the credentials file or files. Reads no secret.
pub fn load_credentials(inputs: &Inputs) -> Result<Credentials, Problems> {
    load(inputs).map(|(credentials, _)| credentials)
}

pub(super) fn load(inputs: &Inputs) -> Result<(Credentials, Shown), Problems> {
    let schema = Schema::credentials();
    let mut problems = Vec::new();
    let mut files = Vec::new();
    let mut layers = Vec::new();
    for (path, explicit) in inputs.credentials_files() {
        if let Some(mut layer) = layer::read_file(&path, explicit, &mut problems) {
            layer::check(schema, &mut layer, &mut problems);
            layer::resolve_paths(schema, &mut layer, inputs.home.as_deref());
            files.push(path);
            layers.push(layer);
        }
    }
    if !problems.is_empty() {
        return Err(Problems(problems));
    }
    let mut merged = Merged::new();
    // Each service with an entry, and that entry's URL as its file writes it.
    let mut services = BTreeMap::<String, String>::new();
    for layer in &layers {
        let mut in_this_file = BTreeSet::new();
        for text in layer.value.as_object().into_iter().flat_map(|entries| entries.keys()) {
            let at = [text.clone()];
            let mut problem = |message| problems.push(Problem::new(&schema.shown(&at), layer.source_of(&at), message));
            let service = match Url::parse(text) {
                Ok(url) => server_id(&url),
                Err(error) => {
                    problem(format!("is not a URL: {error}"));
                    continue;
                }
            };
            if !in_this_file.insert(service.clone()) {
                problem(format!("is a second entry for {service}: URLs are compared by scheme, host, port and path"));
            }
            if let Some(lower) = services.insert(service, text.clone()) {
                merged.remove(&lower);
            }
        }
        merged.merge(schema, layer);
    }
    let credentials = model::credentials(schema, &merged, inputs, &mut problems, services);
    if problems.is_empty() { Ok((Credentials(credentials), Shown { files, merged })) } else { Err(Problems(problems)) }
}
