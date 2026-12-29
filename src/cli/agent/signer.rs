//! The one SSH identity that signs a command's calls: finding it, and having it sign, with a private key file or the agent on `SSH_AUTH_SOCK`.
//!
//! The rules are those of "SSH identity" in `docs/specifications/configuration.yml` and "Agent commands" in `docs/specifications/command-line.yml`. The agent is asked for a signature by no other key than the selected one, and nothing that it lists is shown or sent.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SecureRandom;
use ssh_key::public::KeyData;
use ssh_key::{Certificate, PrivateKey, Signature};
use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use crate::agent_auth::{self, Call, ClientKey, NONCE_BYTES};
use crate::config::ssh_identity::{IdentityKind, IdentityMatch, SshIdentity};

/// How long the SSH agent may take to list what it holds.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the SSH agent may take to sign, which may need a person to confirm it.
const SIGN_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest message of an SSH agent, as OpenSSH has it.
const MAX_AGENT_MESSAGE: usize = 256 * 1024;

// The messages and the flag of the SSH agent protocol that are used.
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;
const RSA_SHA2_512: u32 = 4;

/// The headers that prove who sent a call.
pub(super) struct Headers {
    pub timestamp: String,
    pub nonce: String,
    pub signature: String,
}

/// What makes the signatures.
enum By {
    File(Box<PrivateKey>),
    /// The agent on this socket.
    Agent(PathBuf),
}

/// The selected identity.
pub(super) struct Signer {
    key: ClientKey,
    by: By,
}

impl Signer {
    /// Finds the identity that `selector` names. `socket` is what `SSH_AUTH_SOCK` holds. The error says what is wrong, for the user.
    pub async fn find(selector: &SshIdentity, socket: Option<OsString>) -> Result<Signer, String> {
        match selector {
            SshIdentity::File(path) => {
                let (private, key) = read_private_key(path)?;
                Ok(Signer { key: ClientKey::Plain(key), by: By::File(Box::new(private)) })
            }
            SshIdentity::CertificateFile(path) => {
                let (private, key) = read_private_key(path)?;
                Ok(Signer { key: read_certificate(path, &key)?, by: By::File(Box::new(private)) })
            }
            SshIdentity::Agent { kind, by } => {
                let socket = socket.filter(|socket| !socket.is_empty()).map(PathBuf::from).ok_or(
                    "ssh-identity selects a key in an SSH agent, and SSH_AUTH_SOCK is not set: start an agent, or select a key file with \
                     file:<path>",
                )?;
                let held = identities(&socket).await?;
                Ok(Signer { key: select(held, *kind, by)?, by: By::Agent(socket) })
            }
        }
    }

    pub fn is_certificate(&self) -> bool {
        matches!(self.key, ClientKey::Certificate(_))
    }

    /// The fingerprint of the key that signs.
    pub fn fingerprint(&self) -> String {
        self.key.fingerprint()
    }

    /// Signs one call, with the time and a new nonce. The signature is checked here, so that what the service would refuse is not sent.
    pub async fn sign(&self, method: &str, origin: &str, target: &str, body: &[u8]) -> Result<Headers, String> {
        let mut nonce = [0u8; NONCE_BYTES];
        ring::rand::SystemRandom::new().fill(&mut nonce).map_err(|_| "the system's random number generator failed".to_owned())?;
        let nonce = URL_SAFE_NO_PAD.encode(nonce);
        let timestamp = OffsetDateTime::now_utc().unix_timestamp().to_string();
        let call = Call { method, origin, target, body, timestamp: &timestamp, nonce: &nonce };
        let failed = |error: ssh_key::Error| format!("the call cannot be signed with the selected SSH identity: {error}");
        let signature = match &self.by {
            By::File(private) => agent_auth::sign(private, &self.key, &call).map_err(failed)?,
            By::Agent(socket) => sign_with_agent(socket, &self.key, &agent_auth::to_sign(&self.key, &call).map_err(failed)?).await?,
        };
        let signature = agent_auth::signature_header(&self.key, &call, signature).ok_or(
            "the signature that was made with the selected SSH identity is not one of its key, or of an algorithm that is accepted",
        )?;
        Ok(Headers { timestamp, nonce, signature })
    }
}

// Key files.

/// Reads an unencrypted OpenSSH private key, with its public key.
fn read_private_key(path: &Path) -> Result<(PrivateKey, KeyData), String> {
    let shown = path.display();
    let text = std::fs::read(path).map_err(|error| format!("cannot read the SSH private key {shown}: {error}"))?;
    let private = PrivateKey::from_openssh(&text)
        .map_err(|error| format!("{shown} is not an OpenSSH private key ({error}): one starts with -----BEGIN OPENSSH PRIVATE KEY-----"))?;
    if private.is_encrypted() {
        return Err(format!(
            "the SSH private key {shown} has a passphrase: add it to an SSH agent, and select it there with comment: or fingerprint:"
        ));
    }
    let public = private.public_key().key_data().clone();
    match ClientKey::from_blob(&ClientKey::Plain(public).blob()) {
        Some(ClientKey::Plain(public)) => Ok((private, public)),
        _ => Err(format!("the SSH private key {shown} is of a type that Kynes does not take: use Ed25519, ECDSA or RSA")),
    }
}

/// Reads the certificate beside the private key file `path`, which has to be one for `key`.
fn read_certificate(path: &Path, key: &KeyData) -> Result<ClientKey, String> {
    let mut beside = path.as_os_str().to_owned();
    beside.push("-cert.pub");
    let beside = PathBuf::from(beside);
    let shown = beside.display();
    let text = std::fs::read_to_string(&beside).map_err(|error| format!("cannot read the SSH certificate {shown}: {error}"))?;
    let read = Certificate::from_openssh(&text).ok().and_then(|certificate| certificate.to_bytes().ok());
    let certificate =
        read.and_then(|blob| ClientKey::from_blob(&blob)).filter(|certificate| matches!(certificate, ClientKey::Certificate(_)));
    let certificate = certificate.ok_or_else(|| format!("{shown} is not an OpenSSH certificate that Kynes takes"))?;
    if certificate.signing_key() != key {
        return Err(format!("the SSH certificate {shown} is for another key than {}", path.display()));
    }
    Ok(certificate)
}

// The SSH agent.

/// What the agent says it holds: a public key or a certificate in SSH wire format, and its comment.
struct Held {
    blob: Vec<u8>,
    comment: Vec<u8>,
}

/// Chooses the one identity that matches, whatever else the agent holds.
fn select(held: Vec<Held>, kind: IdentityKind, by: &IdentityMatch) -> Result<ClientKey, String> {
    let is_wanted = |held: &Held| {
        let of_kind = match kind {
            IdentityKind::Any => true,
            IdentityKind::Certificate => agent_auth::is_certificate(&held.blob),
            IdentityKind::Plain => !agent_auth::is_certificate(&held.blob),
        };
        of_kind
            && match by {
                IdentityMatch::Comment(comment) => held.comment == comment.as_bytes(),
                IdentityMatch::Fingerprint(fingerprint) => {
                    ClientKey::from_blob(&held.blob).is_some_and(|key| key.fingerprint() == *fingerprint)
                }
            }
    };
    let matching: Vec<Held> = held.into_iter().filter(is_wanted).collect();
    let what = match by {
        IdentityMatch::Comment(_) => "comment",
        IdentityMatch::Fingerprint(_) => "fingerprint",
    };
    let kinds = match kind {
        IdentityKind::Any => "key or certificate",
        IdentityKind::Certificate => "certificate",
        IdentityKind::Plain => "plain key",
    };
    match matching.as_slice() {
        [] => Err(format!("the SSH agent holds no {kinds} with the {what} that ssh-identity selects")),
        [one] => ClientKey::from_blob(&one.blob).ok_or_else(|| {
            "the SSH identity that ssh-identity selects is of a type that Kynes does not take: use Ed25519, ECDSA or RSA".to_owned()
        }),
        several => {
            let certificates = several.iter().filter(|held| agent_auth::is_certificate(&held.blob)).count();
            let hint = if certificates == 1 || several.len() - certificates == 1 {
                "put cert: or plain: in front of the selector to choose one"
            } else {
                "select one by its fingerprint"
            };
            Err(format!("the SSH agent holds {} identities with the {what} that ssh-identity selects: {hint}", several.len()))
        }
    }
}

/// Everything the agent holds.
async fn identities(socket: &Path) -> Result<Vec<Held>, String> {
    let answer = ask(socket, vec![REQUEST_IDENTITIES], LIST_TIMEOUT).await?;
    let malformed = || agent_error(socket, "it did not list its identities as an SSH agent does");
    let rest = answer.strip_prefix(&[IDENTITIES_ANSWER]).ok_or_else(malformed)?;
    let (count, mut rest) = number(rest).ok_or_else(malformed)?;
    let mut held = Vec::new();
    for _ in 0..count {
        let (blob, after) = string(rest).ok_or_else(malformed)?;
        let (comment, after) = string(after).ok_or_else(malformed)?;
        held.push(Held { blob: blob.to_vec(), comment: comment.to_vec() });
        rest = after;
    }
    Ok(held)
}

/// Has the agent sign `payload` with `key`, and with nothing else when it will not.
async fn sign_with_agent(socket: &Path, key: &ClientKey, payload: &[u8]) -> Result<Signature, String> {
    let flags = if matches!(key.signing_key(), KeyData::Rsa(_)) { RSA_SHA2_512 } else { 0 };
    let mut request = vec![SIGN_REQUEST];
    for field in [&key.blob()[..], payload] {
        request.extend(length(field.len()));
        request.extend(field);
    }
    request.extend(flags.to_be_bytes());
    let answer = ask(socket, request, SIGN_TIMEOUT).await?;
    let refused = || agent_error(socket, "it refused to sign with the identity that ssh-identity selects");
    let rest = answer.strip_prefix(&[SIGN_RESPONSE]).ok_or_else(refused)?;
    let (signature, rest) = string(rest).ok_or_else(refused)?;
    match Signature::try_from(signature) {
        Ok(signature) if rest.is_empty() => Ok(signature),
        _ => Err(agent_error(socket, "its signature cannot be read")),
    }
}

fn agent_error(socket: &Path, what: impl std::fmt::Display) -> String {
    format!("the SSH agent on {} cannot be used: {what}", socket.display())
}

/// Sends one message to the agent and returns its answer, each without its length.
async fn ask(socket: &Path, message: Vec<u8>, within: Duration) -> Result<Vec<u8>, String> {
    let exchange = async {
        let mut stream = UnixStream::connect(socket).await?;
        stream.write_all(&[&length(message.len())[..], &message].concat()).await?;
        let size = stream.read_u32().await? as usize;
        if size > MAX_AGENT_MESSAGE {
            return Err(std::io::Error::other("its answer is too long"));
        }
        let mut answer = vec![0; size];
        stream.read_exact(&mut answer).await?;
        Ok(answer)
    };
    match tokio::time::timeout(within, exchange).await {
        Ok(answer) => answer.map_err(|error| agent_error(socket, error)),
        Err(_) => Err(agent_error(socket, format_args!("it did not answer within {} seconds", within.as_secs()))),
    }
}

fn length(length: usize) -> [u8; 4] {
    u32::try_from(length).unwrap_or(u32::MAX).to_be_bytes()
}

/// Reads a number, and returns it with what follows.
fn number(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (number, rest) = bytes.split_first_chunk::<4>()?;
    Some((u32::from_be_bytes(*number), rest))
}

/// Reads a length and that many bytes, and returns them with what follows.
fn string(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = number(bytes)?;
    rest.split_at_checked(length as usize)
}
