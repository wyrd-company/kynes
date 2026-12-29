//! An SSH agent on a Unix socket, for the tests: it holds what a test gives it, writes down what it is asked, and can misbehave.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};

use kynes::agent_auth::blob_type;
use ssh_key::Signature;
use tempfile::TempDir;

use crate::ssh::Identity;

/// A call that the agent got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    List,
    /// The key or certificate that was to sign, and the flags.
    Sign {
        blob: Vec<u8>,
        flags: u32,
    },
}

/// What the agent does with a request to sign.
#[derive(Clone, Default)]
pub enum Signing {
    /// It signs with the key that was asked for.
    #[default]
    Good,
    /// As when a person does not confirm it.
    Refused,
    /// It signs with this key in its place.
    With(Box<Identity>),
    /// RSA with SHA-1's name on it, as an agent that does not know the flags answers.
    OldRsa,
    Garbage,
}

struct Held {
    blob: Vec<u8>,
    comment: Vec<u8>,
    identity: Option<Identity>,
}

pub struct MockAgent {
    dir: TempDir,
    asked: Arc<Mutex<Vec<Asked>>>,
    signing: Arc<Mutex<Signing>>,
    held: Arc<Mutex<Vec<Held>>>,
}

fn string(bytes: &[u8]) -> Vec<u8> {
    [&u32::try_from(bytes.len()).unwrap().to_be_bytes()[..], bytes].concat()
}

impl MockAgent {
    pub fn holding<const N: usize>(identities: [(Identity, &str); N]) -> MockAgent {
        let held = identities.map(|(identity, comment)| Held {
            blob: identity.key.blob(),
            comment: comment.as_bytes().to_vec(),
            identity: Some(identity),
        });
        let dir = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(dir.path().join("agent")).unwrap();
        let agent = MockAgent { dir, asked: Arc::default(), signing: Arc::default(), held: Arc::new(Mutex::new(Vec::from(held))) };
        let (asked, signing, held) = (agent.asked.clone(), agent.signing.clone(), agent.held.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                while let Some(request) = read(&mut stream) {
                    let answer = answer(&request, &asked, &signing, &held);
                    if stream.write_all(&string(&answer)).is_err() {
                        break;
                    }
                }
            }
        });
        agent
    }

    /// Adds something with this comment that the agent holds, without the means to sign with it.
    pub fn add_blob(&self, blob: Vec<u8>, comment: &[u8]) {
        self.held.lock().unwrap().push(Held { blob, comment: comment.to_vec(), identity: None });
    }

    pub fn signs(&self, signing: Signing) {
        *self.signing.lock().unwrap() = signing;
    }

    pub fn socket(&self) -> &str {
        // The directory's name is ASCII.
        Box::leak(self.dir.path().join("agent").to_str().unwrap().to_owned().into_boxed_str())
    }

    /// Every call so far.
    pub fn calls(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    /// The type and the bytes of every key that was asked to sign, and forgets the calls.
    pub fn signed_with(&self) -> Vec<(String, Vec<u8>)> {
        let calls = std::mem::take(&mut *self.asked.lock().unwrap());
        calls
            .into_iter()
            .filter_map(|call| match call {
                Asked::Sign { blob, .. } => Some((blob_type(&blob).unwrap(), blob)),
                Asked::List => None,
            })
            .collect()
    }
}

fn read(stream: &mut UnixStream) -> Option<Vec<u8>> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).ok()?;
    let mut message = vec![0; u32::from_be_bytes(length) as usize];
    stream.read_exact(&mut message).ok()?;
    Some(message)
}

fn take(bytes: &[u8]) -> (&[u8], &[u8]) {
    let (length, rest) = bytes.split_first_chunk::<4>().unwrap();
    rest.split_at(u32::from_be_bytes(*length) as usize)
}

const FAILURE: u8 = 5;

fn answer(request: &[u8], asked: &Mutex<Vec<Asked>>, signing: &Mutex<Signing>, held: &Mutex<Vec<Held>>) -> Vec<u8> {
    let held = held.lock().unwrap();
    match request[0] {
        11 => {
            asked.lock().unwrap().push(Asked::List);
            let mut answer = vec![12];
            answer.extend(u32::try_from(held.len()).unwrap().to_be_bytes());
            for held in held.iter() {
                answer.extend([string(&held.blob), string(&held.comment)].concat());
            }
            answer
        }
        13 => {
            let (blob, rest) = take(&request[1..]);
            let (payload, flags) = take(rest);
            let flags = u32::from_be_bytes(flags.try_into().unwrap());
            asked.lock().unwrap().push(Asked::Sign { blob: blob.to_vec(), flags });
            let is_rsa = blob_type(blob).unwrap().starts_with("ssh-rsa");
            assert_eq!(flags, if is_rsa { 4 } else { 0 }, "SSH_AGENT_RSA_SHA2_512 is for RSA alone");
            let own = held.iter().find(|held| held.blob == blob).and_then(|held| held.identity.clone());
            let signing = signing.lock().unwrap().clone();
            let signer = match (&signing, own) {
                (Signing::Refused, _) | (_, None) => return vec![FAILURE],
                (Signing::Garbage, _) => return [vec![14], string(b"garbage")].concat(),
                (Signing::With(other), _) => (**other).clone(),
                (_, Some(own)) => own,
            };
            let signature = sign(&signer.private, payload);
            let signature = if matches!(signing, Signing::OldRsa) {
                [string(b"ssh-rsa"), string(signature.as_bytes())].concat()
            } else {
                Vec::try_from(signature).unwrap()
            };
            [vec![14], string(&signature)].concat()
        }
        _ => vec![FAILURE],
    }
}

/// Signs as OpenSSH's agent does, RSA with SHA-512.
fn sign(key: &impl ssh_key::SigningKey, payload: &[u8]) -> Signature {
    key.sign(payload)
}
