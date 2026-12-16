use clap::Parser;
use kynes::cli::{self, Cli, Command};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let code = match Cli::parse().command {
        Command::Serve { listen } => return kynes::server::serve(&listen).await,
        Command::Config { command } => cli::config::run(command),
        Command::Verify(args) => cli::holder::verify(args).await,
        Command::Attenuate(args) => cli::holder::attenuate(args).await,
        Command::Whoami(args) => cli::whoami(&args),
        Command::Skill => cli::skill(),
    };
    std::process::exit(code.into())
}
