use clap::Parser;
use kynes::cli::{Cli, Command};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    match Cli::parse().command {
        Command::Serve { listen } => kynes::server::serve(&listen).await,
        Command::Config { command } => std::process::exit(kynes::cli::config::run(command).into()),
    }
}
