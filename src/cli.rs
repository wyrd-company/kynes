//! The command line: parsing arguments and rendering results as text or JSON.
//!
//! `docs/specifications/command-line.yml` is the contract, and
//! `docs/specifications/command-line.cli.json` is its raw definition, which
//! [`spec::spec`] derives from the definitions here.

use clap::{Args, Parser, Subcommand};

pub mod agent;
mod answers;
pub mod config;
pub mod enroll;
pub mod health;
pub mod holder;
mod output;
pub mod pickup;
mod render;
pub mod request;
pub mod request_template;
pub mod request_voucher;
pub mod serve;
pub mod spec;
pub mod templates;
pub mod voucher;

use output::{say, show, show_text};

/// Kynes: a delegated security system.
///
/// An operator signs a token that grants authority to an agent thread or a
/// workflow. `kynes verify` checks a token and says who granted what to whom;
/// `kynes attenuate` passes part of it on.
#[derive(Debug, Parser)]
#[command(name = "kynes", version, about, disable_help_subcommand = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Check a token and print who granted what to whom, what it holds and what binds its holder.
    #[command(after_long_help = help_tail(&["verify"]))]
    Verify(holder::VerifyArgs),
    /// Pass a token on: append a delegation to a recipient and print the new token alone.
    #[command(after_long_help = help_tail(&["attenuate"]))]
    Attenuate(holder::AttenuateArgs),
    /// Submit this machine's SSH public key for an operator to approve, so that it can sign requests. A certificate from a CA that an operator trusts needs none of this.
    #[command(after_long_help = help_tail(&["enroll"]))]
    Enroll(enroll::EnrollArgs),
    /// Submit a token request to the Kynes service for an operator to review, and with --wait collect the token. With a voucher it is approved at once, and the token is collected.
    #[command(after_long_help = help_tail(&["request"]))]
    Request(request::RequestArgs),
    /// Propose a new template or a revision of a team template for an operator to review.
    #[command(after_long_help = help_tail(&["request-template"]))]
    RequestTemplate(request_template::RequestTemplateArgs),
    /// Propose a voucher for an operator to review, and with --wait collect it on the approved terms.
    #[command(after_long_help = help_tail(&["request-voucher"]))]
    RequestVoucher(request_voucher::RequestVoucherArgs),
    /// Collect the result of a request submitted from this machine, as often as needed while it is available.
    #[command(after_long_help = help_tail(&["collect"]))]
    Collect(pickup::CollectArgs),
    /// List the team's templates, or show one by name.
    #[command(after_long_help = help_tail(&["templates"]))]
    Templates(templates::TemplatesArgs),
    /// Print the holder identities detected from the environment, one per line.
    #[command(after_long_help = help_tail(&["whoami"]))]
    Whoami(WhoamiArgs),
    /// Print the agent skill that ships with this version of Kynes.
    #[command(after_long_help = help_tail(&["skill"]))]
    Skill,
    /// Run the service from the server configuration.
    #[command(after_long_help = help_tail(&["serve"]))]
    Serve(serve::ServeArgs),
    /// Probe the service's /healthz endpoint and exit 0 when healthy.
    #[command(after_long_help = help_tail(&["health"]))]
    Health(health::HealthArgs),
    /// Check or print the client's or the service's configuration.
    Config {
        #[command(subcommand)]
        command: config::ConfigCommand,
    },
}

#[derive(Debug, Args)]
pub struct WhoamiArgs {
    /// Print the identities as one JSON object.
    #[arg(long)]
    pub json: bool,
}

/// A command's path from `kynes`, such as `["config", "show"]`.
pub type CommandPath = &'static [&'static str];

/// An exit code and what it means.
pub type ExitCode = (u8, &'static str);

/// The exit codes each command documents, by its path from `kynes`. The help
/// of each command lists them, and `command-line.cli.json` holds the same.
pub const EXIT_CODES: &[(CommandPath, &[ExitCode])] = &[
    (
        &["verify"],
        &[
            (0, "The token is valid and every grant asked about is held."),
            (1, "The token is invalid; the reason is named on standard error and in the result."),
            (2, "The command line or the configuration is wrong."),
            (
                3,
                "The check could not be made: the service could not be reached, or --offline was given and the operator's key is not pinned.",
            ),
            (4, "The token is valid, and one or more grants asked about are not held; each is named on standard error and in the result."),
        ],
    ),
    (
        &["attenuate"],
        &[
            (0, "The delegation was appended; the new token is on standard output."),
            (1, "The delegation was refused, or the token is invalid; the reason is named on standard error."),
            (2, "The command line or the configuration is wrong, or no holder identity was detected or given."),
            (
                3,
                "The check could not be made: the service could not be reached, or --offline was given and the operator's key is not pinned.",
            ),
        ],
    ),
    (
        &["enroll"],
        &[
            (0, "The key is approved, or it is pending and --wait was not given."),
            (1, "An operator rejected or revoked the key, too many keys are waiting for a decision, or the service refused the input."),
            (
                2,
                "The command line or the configuration is wrong, offline mode is in effect, or the SSH identity is missing, is a certificate, cannot sign or was refused.",
            ),
            (
                3,
                "The service could not be reached or did not give a usable answer, also when --timeout ended the command before any answer.",
            ),
            (5, "With --wait: --timeout ended the command while the key was pending; run the command again to go on."),
        ],
    ),
    (
        &["request"],
        &[
            (0, "The request is stored; with --wait or a voucher, the token was collected and its file is named in the output."),
            (
                1,
                "The service refused the request or its voucher, an operator denied the request or cancelled the voucher, or the service stopped while it was signing the token; with --wait or a voucher also when the token has already expired or been revoked, or the service no longer knows the request. Standard error says which.",
            ),
            (
                2,
                "The command line or the configuration is wrong, offline mode is in effect, no unambiguous subject identity was detected or given, the voucher cannot be read or is given with a flag it rules out, the state directory cannot be used, or the SSH identity is missing, cannot sign or was refused. When it was refused, kynes collect resumes.",
            ),
            (
                3,
                "The service could not be reached, or it answered with a server error, a redirect or something that cannot be shown. Once the request id is printed, kynes collect resumes.",
            ),
            (5, "With --wait: --timeout ended the command before the token was collected; kynes collect resumes."),
        ],
    ),
    (
        &["request-template"],
        &[
            (0, "The proposal is stored; with --wait, the approval result was collected."),
            (1, "The service refused the proposal, an operator denied it, or the service no longer knows the request."),
            (2, "The command line, template file, requester identity, SSH identity, configuration or state directory cannot be used."),
            (3, "The service could not be reached or its answer could not be used. Once the request id is printed, kynes collect resumes."),
            (5, "With --wait: --timeout ended the command before the approval result was collected; kynes collect resumes."),
        ],
    ),
    (
        &["request-voucher"],
        &[
            (0, "The request is stored; with --wait, the voucher was collected and its file, terms and limits are in the output."),
            (
                1,
                "The service refused the request, an operator denied it, the voucher expired or was cancelled, or the service no longer knows the request. Standard error says which.",
            ),
            (
                2,
                "The command line, requester identity, SSH identity, configuration or state directory could not be used, or offline mode is in effect.",
            ),
            (3, "The service could not be reached or did not give a usable answer. Once the request id is printed, kynes collect resumes."),
            (5, "With --wait: --timeout ended the command before the voucher was collected; kynes collect resumes."),
        ],
    ),
    (
        &["templates"],
        &[
            (0, "The team's templates, or the one named, are on standard output."),
            (1, "No team template has that name."),
            (
                2,
                "The command line or configuration is wrong, offline mode is in effect, or the SSH identity is missing, cannot sign or was refused.",
            ),
            (3, "The service could not be reached, or it answered with a server error, a redirect or something that cannot be shown."),
        ],
    ),
    (
        &["collect"],
        &[
            (0, "The result was collected; for a token or voucher its file is named in the output."),
            (
                1,
                "There is no result to collect: an operator denied the request or cancelled its voucher, the service stopped while it was signing the token, the token has expired or been revoked, the voucher has expired, or the service refused or does not know the request. Standard error says which.",
            ),
            (
                2,
                "The command line or the configuration is wrong, offline mode is in effect, the state directory does not hold the request or cannot be used, or the SSH identity is missing, cannot sign or was refused.",
            ),
            (
                3,
                "The service could not be reached, or it answered with a server error, a redirect or something that cannot be shown; run the command again.",
            ),
            (5, "The request is not decided yet, or --timeout ended the command before the result was collected; run the command again."),
        ],
    ),
    (&["whoami"], &[(0, "The identities were printed; there may be none."), (2, "The command line is wrong.")]),
    (&["skill"], &[(0, "The skill was printed."), (2, "The command line is wrong.")]),
    (
        &["serve"],
        &[
            (0, "The service stopped cleanly on an interrupt or terminate signal."),
            (
                1,
                "The service could not start, because the state directory, the cookie key or OpenBao is not usable or the address cannot be bound, or it failed; the reason is on standard error.",
            ),
            (2, "The command line or the configuration is wrong."),
        ],
    ),
    (
        &["health"],
        &[
            (0, "The service answered healthy."),
            (1, "The service could not be reached or answered unhealthy; the reason is on standard error."),
            (2, "The command line or health URL is wrong."),
        ],
    ),
    (&["config", "validate"], &[(0, "The configuration is valid."), (2, "The command line or the configuration is wrong.")]),
    (&["config", "show"], &[(0, "The configuration was printed."), (2, "The command line or the configuration is wrong.")]),
];

/// An example of each command, by its path from `kynes`. The help of each
/// command shows them, and `command-line.cli.json` holds the same.
pub const EXAMPLES: &[(CommandPath, &[&str])] = &[
    (
        &["verify"],
        &[
            "KYNES_TOKEN=\"$token\" kynes verify --grant merge=wyrd-company/kynes",
            "kynes verify --token-file token.txt --as t3-thread:4f1c --json",
        ],
    ),
    (&["attenuate"], &["new_token=$(KYNES_TOKEN=\"$token\" kynes attenuate --to t3-thread:9a2e --keep merge=wyrd-company/kynes --ttl 2h)"]),
    (
        &["request"],
        &[
            "kynes request --template release --grant merge=wyrd-company/kynes --wait",
            "kynes request --label \"Kynes 0.2.0 release\" --operator-choice-delegable --delegable-grant merge=wyrd-company/kynes --ttl 24h",
            "kynes request --label \"Review PR\" --as t3-thread:4f1c --grant merge=wyrd-company/kynes --json",
            "kynes request --label \"Review PR\" --grant merge=wyrd-company/kynes --ttl 2h --wait --timeout 10m",
            "KYNES_VOUCHER=\"$voucher\" kynes request",
            "kynes request --voucher-file voucher.txt --as t3-thread:4f1c --grant merge=wyrd-company/kynes --ttl 2h",
        ],
    ),
    (&["enroll"], &["kynes enroll --label build-box --wait", "kynes enroll --ssh-identity file:~/.ssh/kynes --json"]),
    (&["templates"], &["kynes templates", "kynes templates release --json"]),
    (&["request-template"], &["kynes templates release --json > release.json", "kynes request-template --file release.json --wait"]),
    (
        &["request-voucher"],
        &["kynes request-voucher --template release --grant merge=wyrd-company/kynes --max-tokens 5 --valid-for 8h --wait"],
    ),
    (
        &["collect"],
        &["kynes collect 0123456789abcdef0123456789abcdef --wait --timeout 10m", "kynes collect 0123456789abcdef0123456789abcdef --json"],
    ),
    (&["whoami"], &["kynes whoami"]),
    (&["skill"], &["kynes skill > SKILL.md"]),
    (&["serve"], &["kynes serve", "kynes serve --config server.yml --listen-address 0.0.0.0:8080"]),
    (&["health"], &["kynes health", "kynes health --url http://127.0.0.1:8080/healthz"]),
    (&["config", "validate"], &["kynes config validate --mode client"]),
    (&["config", "show"], &["kynes config show --mode server --json"]),
];

/// The examples of the command at `path`.
pub fn examples(path: &[&str]) -> &'static [&'static str] {
    EXAMPLES.iter().find(|(at, _)| *at == path).map(|(_, examples)| *examples).unwrap_or(&[])
}

/// The exit codes of the command at `path`.
pub fn exit_codes(path: &[&str]) -> &'static [ExitCode] {
    EXIT_CODES.iter().find(|(at, _)| *at == path).map(|(_, codes)| *codes).unwrap_or(&[])
}

/// The end of a command's long help: its examples and exit codes.
pub(crate) fn help_tail(path: &[&str]) -> String {
    let mut text = String::from("Examples:");
    for example in examples(path) {
        text.push_str(&format!("\n  {example}"));
    }
    text.push_str("\n\nExit codes:");
    for (code, meaning) in exit_codes(path) {
        text.push_str(&format!("\n  {code}  {meaning}"));
    }
    text
}

/// `kynes whoami`.
pub fn whoami(args: &WhoamiArgs) -> u8 {
    let identities = crate::identity::detect(&holder::environment());
    if args.json {
        let identities: Vec<String> = identities.iter().map(ToString::to_string).collect();
        show!("{}", serde_json::json!({ "identities": identities }));
    } else {
        for identity in &identities {
            show!("{}", render::plain(&identity.to_string()));
        }
    }
    if identities.is_empty() {
        say!(
            "No holder identity was detected: T3CODE_THREAD_ID is not set, and DAG_NAME and DAG_RUN_ID are not both set. \
             Pass --as <kind>:<id> to kynes verify or kynes attenuate to say who you are."
        );
    }
    0
}

/// The agent skill, compiled into the binary so the two cannot drift apart.
pub const SKILL: &str = include_str!("../skills/kynes/SKILL.md");

/// `kynes skill`.
pub fn skill() -> u8 {
    show_text!("{SKILL}");
    0
}
