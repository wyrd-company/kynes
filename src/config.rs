//! Loading and validating the client and server configuration, as the
//! application configuration standard requires and
//! `docs/specifications/configuration.yml` describes.
//!
//! Each mode has its own file and JSON Schema: the client reads
//! `client.yml` and the service reads `server.yml`. Layers, lowest
//! precedence first: built-in defaults, the system file, the user file (the
//! client only), environment variables, then command-line flags. `--config`
//! or `KYNES_CONFIG` replaces the files. Each layer is validated on its own,
//! then the merged result is checked as a whole. Loading never reads a
//! secret; see [`secret::Secret::resolve`].

mod layer;
mod merge;
mod model;
mod schema;
pub mod secret;
pub mod vault;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value;

pub use layer::{GivenFlag, Source};
pub use model::{ClientConfig, KeyCustody, OidcConfig, ServerConfig};
pub use schema::{Kind, Setting};

use layer::Layer;
use merge::Merged;
use schema::{Schema, Unit};

/// Which program's configuration: the command-line client or the service.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Client,
    Server,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Client => "client",
            Mode::Server => "server",
        }
    }

    /// The file name for this mode, in the system or user directory.
    pub fn file_name(self) -> &'static str {
        match self {
            Mode::Client => "client.yml",
            Mode::Server => "server.yml",
        }
    }

    /// The settings this mode exposes in the environment and on the command
    /// line, with their derived names.
    pub fn settings(self) -> &'static [Setting] {
        &Schema::get(self).settings
    }

    /// The JSON Schema of this mode's configuration files.
    pub fn schema(self) -> &'static str {
        Schema::text(self)
    }
}

/// The environment variable that names a configuration file in place of the
/// default locations.
pub const CONFIG_ENV: &str = "KYNES_CONFIG";

/// What the loader reads from outside: the process's environment and
/// directories, and the command line. Tests build one by hand. Its `Debug`
/// names the environment variables without their values, which may be
/// secrets such as `BAO_TOKEN`.
#[derive(Clone, Default)]
pub struct Inputs {
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    /// The system configuration directory, `/etc/kynes`.
    pub system_dir: PathBuf,
    /// `--config`, which wins over `KYNES_CONFIG`.
    pub config_path: Option<PathBuf>,
    /// Settings given as command-line flags.
    pub flags: Vec<GivenFlag>,
}

impl fmt::Debug for Inputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inputs")
            .field("env", &self.env.keys().collect::<Vec<_>>())
            .field("cwd", &self.cwd)
            .field("home", &self.home)
            .field("system_dir", &self.system_dir)
            .field("config_path", &self.config_path)
            .field("flags", &self.flags)
            .finish()
    }
}

impl Inputs {
    /// The running process's environment and directories.
    pub fn from_process() -> std::io::Result<Inputs> {
        let env: BTreeMap<String, String> =
            std::env::vars_os().filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?))).collect();
        let home = env.get("HOME").filter(|home| !home.is_empty()).map(PathBuf::from);
        Ok(Inputs {
            env,
            cwd: std::env::current_dir()?,
            home,
            system_dir: PathBuf::from("/etc/kynes"),
            config_path: None,
            flags: Vec::new(),
        })
    }

    /// The configuration files to read, lowest precedence first, each with
    /// whether it was named explicitly.
    pub fn files(&self, mode: Mode) -> Vec<(PathBuf, bool)> {
        let explicit = self.config_path.clone().or_else(|| self.env.get(CONFIG_ENV).filter(|path| !path.is_empty()).map(PathBuf::from));
        if let Some(path) = explicit {
            let path = if path.is_absolute() { path } else { self.cwd.join(path) };
            return vec![(path, true)];
        }
        let mut files = vec![(self.system_dir.join(mode.file_name()), false)];
        if mode == Mode::Client
            && let Some(dir) = self.user_dir()
        {
            files.push((dir.join(mode.file_name()), false));
        }
        files
    }

    /// `$XDG_CONFIG_HOME/kynes`, or `~/.config/kynes` when that is unset,
    /// empty or relative.
    fn user_dir(&self) -> Option<PathBuf> {
        match self.env.get("XDG_CONFIG_HOME").map(PathBuf::from) {
            Some(dir) if dir.is_absolute() => Some(dir.join("kynes")),
            _ => self.home.as_ref().map(|home| home.join(".config").join("kynes")),
        }
    }
}

/// One thing wrong with the configuration: the setting, where its value came
/// from, and what was expected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The setting's path, such as `oidc.client-id`; empty for a whole file.
    pub setting: String,
    pub source: Option<String>,
    pub message: String,
}

impl Problem {
    fn new(path: &[String], source: Option<String>, message: String) -> Problem {
        Problem { setting: path.join("."), source, message }
    }

    fn file(path: &Path, message: String) -> Problem {
        Problem { setting: String::new(), source: Some(Source::File(path.to_path_buf()).to_string()), message }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.setting.is_empty(), &self.source) {
            (true, Some(source)) => write!(f, "{source}: {}", self.message),
            (true, None) => f.write_str(&self.message),
            (false, Some(source)) => write!(f, "{} (from {source}): {}", self.setting, self.message),
            (false, None) => write!(f, "{}: {}", self.setting, self.message),
        }
    }
}

/// Every problem found, reported together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problems(pub Vec<Problem>);

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, problem) in self.0.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{problem}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Problems {}

/// A loaded configuration of either mode.
#[derive(Clone, Debug)]
pub enum Config {
    Client(ClientConfig),
    Server(Box<ServerConfig>),
}

/// The merged configuration as the layers gave it, with each value's source.
/// Its `Debug` shows the redacted configuration, never a literal secret.
pub struct Effective {
    pub mode: Mode,
    /// The files that were read.
    pub files: Vec<PathBuf>,
    merged: Merged,
}

impl fmt::Debug for Effective {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Effective").field("mode", &self.mode).field("files", &self.files).field("configuration", &self.redacted()).finish()
    }
}

impl Effective {
    /// The merged settings with defaults filled in, and every literal secret,
    /// every inline OpenBao credential and the user name and password of every
    /// URL setting replaced by `<redacted>`. A `command`'s arguments are shown.
    pub fn redacted(&self) -> Value {
        let schema = Schema::get(self.mode);
        let mut value = self.merged.value.clone();
        layer::visit(schema, &schema.view(&schema.root), &mut value, &mut Vec::new(), &mut |view, value, _| {
            if let Value::String(text) = value {
                *text = vault::hide_userinfo(text);
                return;
            }
            let Some(object) = value.as_object_mut() else { return };
            let fields: &[&str] = match schema.unit(view) {
                Unit::Secret => &["value"],
                Unit::Auth => &["role-id"],
                _ => &[],
            };
            for field in fields {
                if let Some(slot) = object.get_mut(*field) {
                    *slot = Value::String(secret::REDACTED.to_owned());
                }
            }
        });
        value
    }

    /// The source of each scalar and list, by dotted path.
    pub fn sources(&self) -> BTreeMap<String, Source> {
        self.merged.origins.iter().map(|(path, source)| (path.join("."), source.clone())).collect()
    }
}

/// Loads, layers and validates one mode's configuration.
pub fn load(mode: Mode, inputs: &Inputs) -> Result<(Config, Effective), Problems> {
    let schema = Schema::get(mode);
    let mut problems = Vec::new();
    let mut layers: Vec<Layer> = Vec::new();
    let mut files = Vec::new();
    for (path, explicit) in inputs.files(mode) {
        if let Some(layer) = layer::read_file(&path, explicit, &mut problems) {
            files.push(path);
            layers.push(layer);
        }
    }
    layers.push(layer::from_env(schema, inputs, &mut problems));
    layers.push(layer::from_flags(schema, mode, inputs, &mut problems));
    for layer in &mut layers {
        layer::check(schema, layer, &mut problems);
        layer::resolve_paths(schema, layer, inputs.home.as_deref());
    }
    if !problems.is_empty() {
        return Err(Problems(problems));
    }
    let mut merged = Merged::new();
    for layer in &layers {
        merged.merge(schema, layer);
    }
    merged.apply_defaults(schema);
    let config = model::build(schema, mode, &merged, inputs, &mut problems);
    match config {
        Some(config) if problems.is_empty() => Ok((config, Effective { mode, files, merged })),
        _ => Err(Problems(problems)),
    }
}

/// Loads the service's configuration.
pub fn load_server(inputs: &Inputs) -> Result<(ServerConfig, Effective), Problems> {
    match load(Mode::Server, inputs)? {
        (Config::Server(config), effective) => Ok((*config, effective)),
        (Config::Client(_), _) => unreachable!("the server mode builds a server configuration"),
    }
}

/// Loads the command-line client's configuration.
pub fn load_client(inputs: &Inputs) -> Result<(ClientConfig, Effective), Problems> {
    match load(Mode::Client, inputs)? {
        (Config::Client(config), effective) => Ok((config, effective)),
        (Config::Server(_), _) => unreachable!("the client mode builds a client configuration"),
    }
}
