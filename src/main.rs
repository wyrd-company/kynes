use clap::Parser;
use kynes::cli::{self, Cli, Command};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let code = match Cli::try_parse().unwrap_or_else(|error| cli::voucher::refuse(error)).command {
        Command::Serve(args) => cli::serve::run(args).await,
        Command::Health(args) => cli::health::run(args).await,
        Command::Config { command } => cli::config::run(command),
        Command::Verify(args) => cli::holder::verify(args).await,
        Command::Attenuate(args) => cli::holder::attenuate(args).await,
        Command::Request(args) => cli::request::run(args).await,
        Command::Collect(args) => cli::pickup::collect(args).await,
        Command::Templates(args) => cli::templates::run(args).await,
        Command::Whoami(args) => cli::whoami(&args),
        Command::Skill => cli::skill(),
    };
    std::process::exit(code.into())
}
