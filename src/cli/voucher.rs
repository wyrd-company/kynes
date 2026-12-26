//! A voucher on the command line: where it is read from, and keeping its text
//! out of everywhere else. [`find_voucher`] says what one is.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::PathBuf;

use clap::Args;
use serde_json::Value;

use super::holder::{Stop, usage};
use super::output::say;
use crate::config::secret::SecretString;
use crate::server::terms::{VOUCHER_PREFIX, VOUCHER_SECRET_LENGTH, find_voucher};

/// The environment variable that carries a voucher. A flag wins over it.
pub const VOUCHER_ENV: &str = "KYNES_VOUCHER";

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
    ///
    /// A pipe can stay open without a word, so whoever waits for this can stop
    /// waiting.
    pub(super) async fn read(&self) -> Result<Option<Voucher>, Stop> {
        let (source, text) = if let Some(path) = &self.voucher_file {
            let file = path.clone();
            let read = on_a_thread(move || std::fs::read_to_string(file)).await;
            ("--voucher-file", read.map_err(|error| usage(format_args!("cannot read the voucher file {}: {error}", path.display())))?)
        } else if self.voucher_stdin {
            let read = on_a_thread(|| {
                let mut text = String::new();
                io::stdin().read_to_string(&mut text).map(|_| text)
            });
            let read = read.await.map_err(|error| usage(format_args!("cannot read the voucher from standard input: {error}")))?;
            ("--voucher-stdin", read)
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
                "what {source} gives is not a voucher: one is `{VOUCHER_PREFIX}` and {VOUCHER_SECRET_LENGTH} characters after it"
            )));
        }
        Ok(Some(Voucher { text: SecretString::new(text.to_owned()), source }))
    }
}

/// Runs a read that may never end on a thread of its own, which ends with the
/// process.
async fn on_a_thread(read: impl FnOnce() -> io::Result<String> + Send + 'static) -> io::Result<String> {
    tokio::task::spawn_blocking(read).await.map_err(io::Error::other)?
}

/// The secret of a voucher, or `None` when `text` is not exactly one.
pub(super) fn secret_of(text: &str) -> Option<&str> {
    let whole = find_voucher(text)? == (0..text.len());
    text.strip_prefix(VOUCHER_PREFIX).filter(|secret| whole && secret.len() == VOUCHER_SECRET_LENGTH)
}

/// Whether `test` holds for any text in `value`, or for any name in it.
pub(super) fn any_text(value: &Value, test: &impl Fn(&str) -> bool) -> bool {
    match value {
        Value::String(text) => test(text),
        Value::Array(items) => items.iter().any(|item| any_text(item, test)),
        Value::Object(fields) => fields.iter().any(|(name, field)| test(name) || any_text(field, test)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Whether `value` holds the text of a voucher.
pub(super) fn is_in(value: &Value) -> bool {
    any_text(value, &|text| find_voucher(text).is_some())
}

/// Ends any command that is given a voucher as an argument, before anything
/// else looks at the arguments, with the exit code it returns. Other users and
/// the shell's history can see an argument, and a label or a path would be
/// sent, stored or printed.
pub fn refuse_arguments(arguments: impl IntoIterator<Item = OsString>) -> Option<u8> {
    arguments.into_iter().skip(1).find(|argument| find_voucher(&argument.to_string_lossy()).is_some())?;
    say!(
        "error: an argument holds the text of a voucher, which is never given as one: give it to `kynes request` in {VOUCHER_ENV}, or \
         with --voucher-file or --voucher-stdin"
    );
    Some(2)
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
}
