//! A voucher on the command line: where it is read from, and keeping its text
//! out of what is printed.

use std::io::Read;
use std::path::PathBuf;

use clap::Args;

use super::holder::{Stop, usage};
use crate::config::secret::{REDACTED, SecretString};
use crate::server::terms::VOUCHER_PREFIX;

/// The environment variable that carries a voucher. A flag wins over it.
pub const VOUCHER_ENV: &str = "KYNES_VOUCHER";

/// How long the secret after [`VOUCHER_PREFIX`] is: 32 bytes in base64
/// without padding.
const SECRET_LENGTH: usize = 43;

/// Where the voucher is read from. It is never a command-line argument.
#[derive(Debug, Args)]
pub struct VoucherSource {
    /// Present the voucher in this file, which approves the request at once. Without this flag or --voucher-stdin, the one in KYNES_VOUCHER is presented, if any.
    #[arg(long, value_name = "PATH", conflicts_with = "voucher_stdin")]
    pub voucher_file: Option<PathBuf>,
    /// Present the voucher on standard input, which approves the request at once. Without this flag or --voucher-file, the one in KYNES_VOUCHER is presented, if any.
    #[arg(long)]
    pub voucher_stdin: bool,
}

/// A voucher that a request presents.
pub(super) struct Voucher {
    pub text: SecretString,
    /// The flag or the variable that gave it.
    pub source: &'static str,
}

impl VoucherSource {
    /// Reads the voucher from the flag that names its source, or from
    /// `KYNES_VOUCHER`, and returns `None` when neither gives one. Surrounding
    /// whitespace is trimmed. Anything else than a voucher stops the command,
    /// so that no other text is sent in its place and no request goes to an
    /// operator that a voucher was meant to approve.
    pub(super) fn read(&self) -> Result<Option<Voucher>, Stop> {
        let (source, text) = if let Some(path) = &self.voucher_file {
            let read = std::fs::read_to_string(path);
            ("--voucher-file", read.map_err(|error| usage(format_args!("cannot read the voucher file {}: {error}", path.display())))?)
        } else if self.voucher_stdin {
            let mut text = String::new();
            let read = std::io::stdin().read_to_string(&mut text);
            read.map_err(|error| usage(format_args!("cannot read the voucher from standard input: {error}")))?;
            ("--voucher-stdin", text)
        } else {
            match std::env::var_os(VOUCHER_ENV).map(|text| text.into_string()) {
                None => return Ok(None),
                Some(Ok(text)) if text.trim().is_empty() => return Ok(None),
                Some(Ok(text)) => (VOUCHER_ENV, text),
                Some(Err(_)) => (VOUCHER_ENV, String::new()),
            }
        };
        let text = text.trim();
        if secret_of(text).is_none() {
            return Err(usage(format_args!(
                "what {source} gives is not a voucher: one is `{VOUCHER_PREFIX}` and {SECRET_LENGTH} characters after it"
            )));
        }
        Ok(Some(Voucher { text: SecretString::new(text.to_owned()), source }))
    }
}

/// Whether `character` can be in the secret of a voucher.
fn in_a_secret(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
}

/// The secret of a voucher, or `None` when `text` is not one.
pub(super) fn secret_of(text: &str) -> Option<&str> {
    text.strip_prefix(VOUCHER_PREFIX).filter(|secret| secret.len() == SECRET_LENGTH && secret.chars().all(in_a_secret))
}

/// `text` without the secret of any voucher in it, for a message that may
/// repeat what was given in the wrong place.
pub(super) fn redacted(text: &str) -> String {
    let mut parts = text.split(VOUCHER_PREFIX);
    let mut shown = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(in_a_secret);
        shown.push_str(VOUCHER_PREFIX);
        shown.push_str(if rest.len() < part.len() { REDACTED } else { "" });
        shown.push_str(rest);
    }
    shown
}

/// Ends the process as clap does for a command line it cannot parse, and does
/// not repeat a voucher that was given as an argument.
pub fn refuse(error: clap::Error) -> ! {
    let said = error.render().to_string();
    let shown = redacted(&said);
    if shown == said {
        error.exit();
    }
    eprint!("{shown}");
    std::process::exit(error.exit_code())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_whole_text_of_a_voucher_is_one() {
        let secret = "Ab3-_".repeat(9)[..43].to_owned();
        assert_eq!(secret_of(&format!("kynes-voucher.{secret}")), Some(secret.as_str()));
        for other in [
            String::new(),
            secret.clone(),
            format!("kynes.alice.{secret}"),
            format!("Kynes-voucher.{secret}"),
            format!("kynes-voucher.{}", &secret[1..]),
            format!("kynes-voucher.{secret}x"),
            format!("kynes-voucher.{}+", &secret[1..]),
            format!("kynes-voucher.{} ", &secret[1..]),
        ] {
            assert_eq!(secret_of(&other), None, "{other:?}");
        }
    }

    #[test]
    fn a_message_keeps_everything_but_the_secret() {
        for (said, shown) in [
            ("no voucher here", "no voucher here"),
            ("'kynes-voucher.Ab3-_' is not it", "'kynes-voucher.<redacted>' is not it"),
            ("kynes-voucher.a, kynes-voucher.b", "kynes-voucher.<redacted>, kynes-voucher.<redacted>"),
            ("one is `kynes-voucher.` and more", "one is `kynes-voucher.` and more"),
        ] {
            assert_eq!(redacted(said), shown);
        }
    }
}
