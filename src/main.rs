use clap::Parser;
use kynes::cli::{self, Cli, Command};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    if let Some(code) = cli::voucher::refuse_arguments(std::env::args_os()) {
        std::process::exit(code.into());
    }
    let code = match Cli::parse().command {
        Command::Serve(args) => cli::serve::run(args).await,
        Command::Health(args) => cli::health::run(args).await,
        Command::Config { command } => cli::config::run(command),
        Command::Verify(args) => cli::holder::verify(args).await,
        Command::Attenuate(args) => cli::holder::attenuate(args).await,
        Command::Enroll(args) => cli::enroll::run(args).await,
        Command::Request(args) => cli::request::run(args).await,
        Command::RequestTemplate(args) => cli::request_template::run(args).await,
        Command::RequestVoucher(args) => cli::request_voucher::run(args).await,
        Command::Collect(args) => cli::pickup::collect(args).await,
        Command::Templates(args) => cli::templates::run(args).await,
        Command::Whoami(args) => cli::whoami(&args),
        Command::Skill => cli::skill(),
    };
    std::process::exit(code.into())
}
