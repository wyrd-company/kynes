//! Kynes: a delegated security system.
//!
//! The library holds everything the `kynes` binary does. Each module owns one
//! thing, as the module map of `docs/technical-designs/architecture.yml` says.

pub mod agent_auth;
pub mod cli;
pub mod config;
pub mod identity;
pub mod keys;
pub mod server;
pub mod token;
