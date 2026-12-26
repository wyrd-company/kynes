//! `kynes config validate` and `kynes config show`, and the command-line
//! flags derived from the configuration schemas, which `kynes serve` and the
//! client's commands flatten into their own arguments.

use std::marker::PhantomData;
use std::path::PathBuf;

use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Args, FromArgMatches, Subcommand, ValueEnum};
use serde_json::{Value, json};

use super::output::{say, show, show_text};
use crate::config::{self, GivenFlag, Inputs, Inspection, Kind, Mode, Problem, Problems};

/// Which modes' settings a [`SettingFlags`] offers.
pub trait FlagModes {
    const MODES: &'static [Mode];
    /// The flags the command does not take, because it knows the setting's value.
    const WITHOUT: &'static [&'static str] = &[];
}

/// The client's settings: for `verify` and `attenuate`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClientModes;

/// The client's settings without the service's URL: for `collect`, which calls the service its request was sent to.
#[derive(Clone, Copy, Debug, Default)]
pub struct RecordedServiceModes;

/// The service's settings: for `serve`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ServerModes;

/// Both modes' settings: for `config`, which is told the mode by `--mode`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AllModes;

impl FlagModes for ClientModes {
    const MODES: &'static [Mode] = &[Mode::Client];
}

impl FlagModes for RecordedServiceModes {
    const MODES: &'static [Mode] = &[Mode::Client];
    const WITHOUT: &'static [&'static str] = &["service-url"];
}

impl FlagModes for ServerModes {
    const MODES: &'static [Mode] = &[Mode::Server];
}

impl FlagModes for AllModes {
    const MODES: &'static [Mode] = &[Mode::Client, Mode::Server];
}

/// The settings given as flags, one flag for each setting the schema
/// exposes, named from its YAML path. A boolean has a `--no-` form, and a
/// list is a JSON array. No flag takes a literal secret.
#[derive(Clone, Debug)]
pub struct SettingFlags<M> {
    pub given: Vec<GivenFlag>,
    modes: PhantomData<M>,
}

impl<M> Default for SettingFlags<M> {
    fn default() -> Self {
        SettingFlags { given: Vec::new(), modes: PhantomData }
    }
}

fn from_command_line(matches: &ArgMatches, id: &str) -> bool {
    matches.value_source(id) == Some(ValueSource::CommandLine)
}

impl<M: FlagModes> FromArgMatches for SettingFlags<M> {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        let mut flags = SettingFlags::default();
        flags.update_from_arg_matches(matches)?;
        Ok(flags)
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), clap::Error> {
        for mode in M::MODES {
            for setting in mode.settings() {
                let Some(flag) = setting.flag.as_ref().filter(|flag| !M::WITHOUT.contains(&flag.as_str())) else { continue };
                let negated = format!("no-{flag}");
                let value = match setting.kind {
                    Kind::Bool if from_command_line(matches, flag) && matches.get_flag(flag) => Some("true".to_owned()),
                    Kind::Bool if from_command_line(matches, &negated) && matches.get_flag(&negated) => Some("false".to_owned()),
                    Kind::Bool => None,
                    _ if from_command_line(matches, flag) => matches.get_one::<String>(flag).cloned(),
                    _ => None,
                };
                if let Some(value) = value {
                    self.given.push(GivenFlag { name: flag.clone(), value });
                }
            }
        }
        Ok(())
    }
}

impl<M: FlagModes> Args for SettingFlags<M> {
    fn augment_args(command: clap::Command) -> clap::Command {
        let mut command = command.next_help_heading("Settings (see `--help`)");
        for mode in M::MODES {
            for setting in mode.settings() {
                let Some(flag) = setting.flag.as_ref().filter(|flag| !M::WITHOUT.contains(&flag.as_str())) else { continue };
                let help = setting.description.clone().unwrap_or_default();
                let help =
                    format!("{} [{}: {}]", help.split(". ").next().unwrap_or_default().trim_end_matches('.'), mode.name(), setting.env);
                let arg = Arg::new(flag.clone()).long(flag.clone()).help(help).hide_short_help(true);
                command = match setting.kind {
                    Kind::Bool => {
                        let negated = format!("no-{flag}");
                        command.arg(arg.action(ArgAction::SetTrue).overrides_with(negated.clone())).arg(
                            Arg::new(negated.clone())
                                .long(negated)
                                .action(ArgAction::SetTrue)
                                .overrides_with(flag.clone())
                                .help(format!("Sets `{}` to false", setting.path.join(".")))
                                .hide_short_help(true),
                        )
                    }
                    Kind::StringList => command.arg(arg.value_name("JSON").action(ArgAction::Set)),
                    Kind::String => command.arg(arg.value_name(value_name(setting)).action(ArgAction::Set)),
                };
            }
        }
        command
    }

    fn augment_args_for_update(command: clap::Command) -> clap::Command {
        Self::augment_args(command)
    }
}

fn value_name(setting: &config::Setting) -> &'static str {
    match setting.path.last().map(String::as_str) {
        Some("file" | "ca-file" | "state-dir") => "PATH",
        Some("command") => "JSON",
        Some(last) if last.ends_with("url") || last == "address" => "URL",
        _ => "VALUE",
    }
}

/// The mode as the command line names it.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ModeArg {
    /// The command-line client: `client.yml`.
    Client,
    /// The service: `server.yml`.
    Server,
}

impl From<ModeArg> for Mode {
    fn from(mode: ModeArg) -> Mode {
        match mode {
            ModeArg::Client => Mode::Client,
            ModeArg::Server => Mode::Server,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Check the configuration: each file, environment variable and flag on its own, then the merged result. Reads no secret.
    #[command(after_long_help = super::help_tail(&["config", "validate"]))]
    Validate(Inspect),
    /// Print the merged configuration and where each value came from. Never prints a secret, and reads none.
    #[command(after_long_help = super::help_tail(&["config", "show"]))]
    Show(Inspect),
}

#[derive(Debug, Args)]
pub struct Inspect {
    /// Whose configuration: the command-line client's or the service's.
    #[arg(long, value_enum)]
    pub mode: ModeArg,
    /// Read this file in place of the default locations. Also `KYNES_CONFIG`.
    #[arg(long, short = 'c', value_name = "PATH")]
    pub config: Option<PathBuf>,
    /// Read this file of the client's credentials in place of the default locations. Also `KYNES_CREDENTIALS`.
    #[arg(long, value_name = "PATH")]
    pub credentials: Option<PathBuf>,
    /// Print the result as one JSON object.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub settings: SettingFlags<AllModes>,
}

/// Runs `kynes config`. Exits 0 when the configuration is valid and 2 when
/// it is not, as for any configuration error.
pub fn run(command: ConfigCommand) -> u8 {
    let (inspect, show) = match command {
        ConfigCommand::Validate(inspect) => (inspect, false),
        ConfigCommand::Show(inspect) => (inspect, true),
    };
    let mode = Mode::from(inspect.mode);
    let mut inputs = match Inputs::from_process() {
        Ok(inputs) => inputs,
        Err(error) => {
            say!("error: cannot read the working directory: {error}");
            return 2;
        }
    };
    inputs.config_path = inspect.config;
    inputs.flags = inspect.settings.given;
    inputs.credentials_path = inspect.credentials;
    let inspected = if mode == Mode::Server && inputs.credentials_path.is_some() {
        Err(Problems(vec![Problem {
            setting: String::new(),
            source: Some("flag --credentials".to_owned()),
            message: "is not a server setting".to_owned(),
        }]))
    } else {
        config::inspect(mode, &inputs)
    };
    match inspected {
        Ok(inspection) if show => {
            if inspect.json {
                show!(
                    "{}",
                    json!({ "mode": mode.name(), "files": inspection.files, "configuration": inspection.configuration, "sources": sources(&inspection) })
                );
            } else {
                show_text!("{}", render(mode, &inspection));
            }
            0
        }
        Ok(inspection) => {
            if inspect.json {
                show!("{}", json!({ "valid": true, "mode": mode.name(), "files": inspection.files, "errors": [] }));
            } else {
                show!("The {} configuration is valid.", mode.name());
                for file in &inspection.files {
                    show!("Read {}", file.display());
                }
            }
            0
        }
        Err(problems) => {
            report(mode, &problems, inspect.json && !show);
            2
        }
    }
}

fn report(mode: Mode, problems: &Problems, json: bool) {
    for problem in &problems.0 {
        say!("error: {problem}");
    }
    if json {
        let errors: Vec<Value> = problems
            .0
            .iter()
            .map(|problem| json!({ "setting": problem.setting, "source": problem.source, "message": problem.message }))
            .collect();
        show!("{}", json!({ "valid": false, "mode": mode.name(), "errors": errors }));
    } else {
        say!("The {} configuration is not valid.", mode.name());
    }
}

fn sources(inspection: &Inspection) -> Value {
    inspection.sources.iter().map(|(path, source)| (path.clone(), Value::String(source.to_string()))).collect()
}

/// The merged configuration as YAML, each value followed by its source.
fn render(mode: Mode, inspection: &Inspection) -> String {
    let mut text = format!("# The effective {} configuration.\n", mode.name());
    if inspection.files.is_empty() {
        text.push_str("# No configuration file was found.\n");
    }
    for file in &inspection.files {
        text.push_str(&format!("# Read {}\n", file.display()));
    }
    render_mapping(&inspection.configuration, &mut Vec::new(), &inspection.sources, &mut text);
    text
}

fn render_mapping(value: &Value, path: &mut Vec<String>, sources: &std::collections::BTreeMap<String, config::Source>, text: &mut String) {
    let Value::Object(object) = value else { return };
    for (key, child) in object {
        path.push(key.clone());
        let indent = "  ".repeat(path.len() - 1);
        match child {
            Value::Object(inner) if !inner.is_empty() => {
                text.push_str(&format!("{indent}{key}:\n"));
                render_mapping(child, path, sources, text);
            }
            _ => {
                let source = sources.get(&path.join(".")).map(|source| format!("  # {source}")).unwrap_or_default();
                text.push_str(&format!("{indent}{key}: {child}{source}\n"));
            }
        }
        path.pop();
    }
}
