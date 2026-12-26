//! `kynes serve`: runs the service from the server configuration.

use std::path::PathBuf;

use clap::Args;

use super::config::{ServerModes, SettingFlags};
use super::output::say;
use crate::config::{Inputs, load_server};

#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Read this file in place of /etc/kynes/server.yml. Also `KYNES_CONFIG`.
    #[arg(long, short = 'c', value_name = "PATH")]
    pub config: Option<PathBuf>,
    #[command(flatten)]
    pub settings: SettingFlags<ServerModes>,
}

/// Runs `kynes serve` until it is interrupted or terminated. Exits 2 when the configuration is not valid, and 1 when the service cannot start or stops with an error.
pub async fn run(args: ServeArgs) -> u8 {
    let mut inputs = match Inputs::from_process() {
        Ok(inputs) => inputs,
        Err(error) => {
            say!("error: cannot read the working directory: {error}");
            return 2;
        }
    };
    inputs.config_path = args.config;
    inputs.flags = args.settings.given;
    let config = match load_server(&inputs) {
        Ok((config, _)) => config,
        Err(problems) => {
            for problem in &problems.0 {
                say!("error: {problem}");
            }
            say!("The server configuration is not valid; `kynes config show --mode server` prints it.");
            return 2;
        }
    };
    match crate::server::serve(&config).await {
        Ok(()) => 0,
        Err(error) => {
            say!("error: {error}");
            1
        }
    }
}
