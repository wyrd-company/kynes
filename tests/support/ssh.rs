//! SSH keys, user certificates and signed agent calls for the tests.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use kynes::agent_auth::{self, Call, ClientKey, NONCE_HEADER, PublicKeyLine, SIGNATURE_HEADER, TIMESTAMP_HEADER};
use ssh_key::certificate::{Builder, CertType, Certificate};
use ssh_key::private::Ed25519Keypair;
use ssh_key::public::KeyData;
use ssh_key::{LineEnding, PrivateKey};

/// The file `name` of `tests/fixtures/ssh`.
pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ssh").join(name)
}

/// A nonce that no other call of the test has.
pub fn new_nonce() -> String {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let mut nonce = [0u8; 16];
    nonce[..8].copy_from_slice(&MADE.fetch_add(1, Ordering::SeqCst).to_be_bytes());
    URL_SAFE_NO_PAD.encode(nonce)
}

/// The Ed25519 key that `seed` makes.
pub fn private_key(seed: u8) -> PrivateKey {
    PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]))
}

/// What a certificate says. A test changes one thing about a good one.
pub struct Claims {
    pub kind: CertType,
    pub principals: Vec<&'static str>,
    pub after: u64,
    pub before: u64,
    pub critical: Vec<&'static str>,
    pub extensions: Vec<&'static str>,
}

impl Default for Claims {
    /// A user certificate for `tools` that never ends.
    fn default() -> Claims {
        Claims {
            kind: CertType::User,
            principals: vec!["tools"],
            after: 0,
            before: u64::MAX,
            critical: Vec::new(),
            extensions: vec!["permit-pty", "unknown@example.com"],
        }
    }
}

pub fn certificate(ca: &PrivateKey, key: &PrivateKey, claims: &Claims) -> Certificate {
    let mut builder = Builder::new([7; 16], key.public_key().key_data().clone(), claims.after, claims.before).unwrap();
    builder.cert_type(claims.kind).unwrap().key_id("a key id that names nobody").unwrap();
    if claims.principals.is_empty() {
        builder.all_principals_valid().unwrap();
    }
    for principal in &claims.principals {
        builder.valid_principal(*principal).unwrap();
    }
    for name in &claims.critical {
        builder.critical_option(*name, "value").unwrap();
    }
    for name in &claims.extensions {
        builder.extension(*name, "").unwrap();
    }
    builder.sign(ca).unwrap()
}

/// A private key, and the key or the certificate that it is used as.
#[derive(Clone)]
pub struct Identity {
    pub private: PrivateKey,
    pub key: ClientKey,
}

impl Identity {
    pub fn plain(seed: u8) -> Identity {
        Identity::of(private_key(seed))
    }

    /// A key that no other run has.
    pub fn random() -> Identity {
        use ring::rand::SecureRandom;
        let mut seed = [0u8; 32];
        ring::rand::SystemRandom::new().fill(&mut seed).unwrap();
        Identity::of(PrivateKey::from(Ed25519Keypair::from_seed(&seed)))
    }

    pub fn of(private: PrivateKey) -> Identity {
        let key = ClientKey::Plain(private.public_key().key_data().clone());
        Identity { private, key }
    }

    /// The key that `seed` makes with a certificate from `ca`.
    pub fn certified(seed: u8, ca: &PrivateKey, claims: &Claims) -> Identity {
        let private = private_key(seed);
        let certificate = certificate(ca, &private, claims);
        Identity { private, key: ClientKey::Certificate(Box::new(certificate)) }
    }

    /// The key `name` of the fixtures, and its certificate from their CA when `certified` says so.
    pub fn from_fixtures(name: &str, certified: bool) -> Identity {
        let private = PrivateKey::read_openssh_file(fixture(name)).unwrap();
        let plain = Identity::of(private);
        if !certified {
            return plain;
        }
        let certificate = Certificate::read_file(&fixture(&format!("{name}-cert.pub"))).unwrap();
        Identity { key: ClientKey::Certificate(Box::new(certificate)), ..plain }
    }

    pub fn fingerprint(&self) -> String {
        self.key.fingerprint()
    }

    /// The public key as Kynes shows it.
    pub fn line(&self) -> String {
        PublicKeyLine::of(self.key.signing_key()).text
    }

    /// The private key as OpenSSH writes it to a file.
    pub fn file(&self) -> String {
        self.private.to_openssh(LineEnding::LF).unwrap().to_string()
    }

    /// The header `Kynes-Signature` for `call`.
    pub fn signature(&self, call: &Call<'_>) -> String {
        let signature = agent_auth::sign(&self.private, &self.key, call).unwrap();
        agent_auth::signature_header(&self.key, call, signature).unwrap()
    }

    /// The three headers for a call at `at`, in Unix seconds, with a new nonce.
    pub fn headers(&self, method: &str, origin: &str, target: &str, body: &[u8], at: i64) -> [(&'static str, String); 3] {
        let (timestamp, nonce) = (at.to_string(), new_nonce());
        let signature = self.signature(&Call { method, origin, target, body, timestamp: &timestamp, nonce: &nonce });
        [(TIMESTAMP_HEADER, timestamp), (NONCE_HEADER, nonce), (SIGNATURE_HEADER, signature)]
    }
}

/// Approves the key of `identity` as the client `name` in the database at `path`, as if an operator had, unless it is there.
pub fn approve_in(path: &Path, identity: &Identity, name: &str) {
    let connection = rusqlite::Connection::open(path).unwrap();
    connection.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    connection
        .execute(
            "INSERT OR IGNORE INTO client_keys (id, public_key, fingerprint, status, label, created_at, approved_by, approved_at) \
             VALUES (?1, ?2, ?3, 'approved', ?4, 1, 'alice', 1)",
            [&format!("{:0>32}", name.len()), &identity.line(), &identity.fingerprint(), name],
        )
        .unwrap();
}

/// The line of a public key.
pub fn line_of(key: &KeyData) -> String {
    PublicKeyLine::of(key).text
}
