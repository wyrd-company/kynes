//! The command line: parsing arguments and rendering results as text or JSON.

use clap::{Parser, Subcommand};

/// Kynes: a delegated security system.
#[derive(Debug, Parser)]
#[command(name = "kynes", version, about)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the service. For now it serves only the embedded web interface.
    Serve {
        /// The address to listen on.
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: String,
    },
}
