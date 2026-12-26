//! Secrets: where each one is read from, and reading it. Loading the
//! configuration never reads a secret; the code that needs one calls
//! [`Secret::resolve`] each time, so a rotated secret is picked up.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use super::vault::VaultConnection;

/// A secret's text. Its `Debug` and `Display` print `<redacted>`.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

/// The shortest secret of a client that is accepted, in characters.
pub const MIN_CLIENT_SECRET: usize = 32;

/// What is printed in place of a secret.
pub const REDACTED: &str = "<redacted>";

impl SecretString {
    pub fn new(text: String) -> SecretString {
        SecretString(text)
    }

    /// The secret itself, for the one place that needs it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

/// A configured secret: its source, and the directory a helper command runs
/// in (the directory of the file that declared it, or the working directory).
#[derive(Clone, Debug)]
pub struct Secret {
    pub source: SecretSource,
    pub dir: PathBuf,
}

#[derive(Clone, Debug)]
pub enum SecretSource {
    Value(SecretString),
    File(PathBuf),
    Command { argv: Vec<String>, timeout: Duration },
    Vault(Box<VaultRead>),
}

/// A secret read from a KV version 2 store.
#[derive(Clone, Debug)]
pub struct VaultRead {
    pub connection: VaultConnection,
    pub mount: String,
    pub path: String,
    pub key: String,
}

#[derive(Debug)]
pub struct SecretError(pub String);

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SecretError {}

impl Secret {
    /// Reads the secret from its source.
    pub async fn resolve(&self) -> Result<SecretString, SecretError> {
        let text = match &self.source {
            SecretSource::Value(value) => value.expose().to_owned(),
            SecretSource::File(path) => {
                // Read on a blocking thread, so a slow file system does not stall the runtime.
                let read = path.clone();
                let text = tokio::task::spawn_blocking(move || std::fs::read_to_string(read))
                    .await
                    .map_err(|error| SecretError(format!("cannot read the secret file {}: {error}", path.display())))?
                    .map_err(|error| SecretError(format!("cannot read the secret file {}: {error}", path.display())))?;
                let text = text.strip_suffix('\n').unwrap_or(&text);
                text.strip_suffix('\r').unwrap_or(text).to_owned()
            }
            SecretSource::Command { argv, timeout } => run(argv, *timeout, &self.dir).await?,
            SecretSource::Vault(read) => read.connection.client()?.read_kv(&read.mount, &read.path, &read.key).await?.expose().to_owned(),
        };
        if text.is_empty() {
            return Err(SecretError(format!("the secret from {} is empty", self.describe())));
        }
        Ok(SecretString(text))
    }

    /// Reads a client's secret, which the service and the client each hold. One that is too short is an error.
    pub async fn resolve_client_secret(&self) -> Result<SecretString, SecretError> {
        let secret = self.resolve().await?;
        let length = secret.expose().chars().count();
        if length < MIN_CLIENT_SECRET {
            return Err(SecretError(format!(
                "the secret from {} is {length} characters long, and at least {MIN_CLIENT_SECRET} are needed",
                self.describe()
            )));
        }
        Ok(secret)
    }

    /// Where the secret comes from, in words, without the secret.
    pub fn describe(&self) -> String {
        match &self.source {
            SecretSource::Value(_) => "a value in the configuration".to_owned(),
            SecretSource::File(path) => format!("the file {}", path.display()),
            SecretSource::Command { argv, .. } => format!("the command {}", argv[0]),
            SecretSource::Vault(read) => {
                format!("{}/{} key `{}` in OpenBao at {}", read.mount, read.path, read.key, read.connection.address)
            }
        }
    }
}

/// Runs a credential helper without a shell, in `dir`, and returns its
/// trimmed standard output. Its standard error reaches the terminal.
async fn run(argv: &[String], timeout: Duration, dir: &Path) -> Result<String, SecretError> {
    let program = find_program(&argv[0])?;
    let child = tokio::process::Command::new(&program)
        .args(&argv[1..])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| SecretError(format!("cannot run the credential helper {}: {error}", argv[0])))?;
    let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(output) => output.map_err(|error| SecretError(format!("the credential helper {} failed: {error}", argv[0])))?,
        Err(_) => return Err(SecretError(format!("the credential helper {} did not finish within {timeout:?}", argv[0]))),
    };
    if !output.status.success() {
        return Err(SecretError(format!("the credential helper {} failed: {}", argv[0], output.status)));
    }
    let stdout = String::from_utf8(output.stdout)
        .map_err(|_| SecretError(format!("the credential helper {} printed something other than UTF-8", argv[0])))?;
    Ok(stdout.trim().to_owned())
}

/// A program named with a separator was made absolute when the
/// configuration was loaded. A bare name is looked up on `PATH` alone, never
/// in the working directory.
fn find_program(program: &str) -> Result<PathBuf, SecretError> {
    if program.contains('/') {
        return Ok(PathBuf::from(program));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
        .ok_or_else(|| SecretError(format!("the credential helper {program} is not on PATH")))
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// Parses a duration such as `10s`: a number and `ms`, `s`, `m` or `h`.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let split = text.find(|character: char| !character.is_ascii_digit())?;
    let (number, unit) = text.split_at(split);
    let number: u64 = number.parse().ok()?;
    match unit {
        "ms" => Some(Duration::from_millis(number)),
        "s" => Some(Duration::from_secs(number)),
        "m" => Some(Duration::from_secs(number.checked_mul(60)?)),
        "h" => Some(Duration::from_secs(number.checked_mul(3600)?)),
        _ => None,
    }
}
