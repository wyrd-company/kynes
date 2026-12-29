//! The signed message of an agent call and the OpenSSH formats that carry its proof, shared by the command line and the service.
//!
//! The rules are those of "Agent endpoints" and "Trust" in `docs/specifications/http-api.yml`. What a proof proves is only that whoever sent it held the private key. Whether the service trusts the key is decided in [`crate::server::auth::clients`].

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::Url;
use ssh_key::certificate::{CertType, Certificate};
use ssh_key::encoding::{Decode, Decoder, Encode};
use ssh_key::public::KeyData;
use ssh_key::{Algorithm, HashAlg, PrivateKey, PublicKey, Signature, SshSig};

/// The SSHSIG namespace, which keeps a signature made for anything else from being a proof.
pub const NAMESPACE: &str = "kynes-agent-v1";

/// When the call was signed, in Unix seconds.
pub const TIMESTAMP_HEADER: &str = "kynes-timestamp";
/// 16 random bytes in URL-safe base64 without padding.
pub const NONCE_HEADER: &str = "kynes-nonce";
/// The binary SSHSIG envelope in standard base64.
pub const SIGNATURE_HEADER: &str = "kynes-signature";

/// How many random bytes make a nonce.
pub const NONCE_BYTES: usize = 16;

/// How far a proof's time may be from the service's, in seconds, either way.
pub const CLOCK_WINDOW: i64 = 60;

/// The longest public key line that is read.
pub const MAX_PUBLIC_KEY_BYTES: usize = 16 * 1024;

/// What the type of a certificate's blob ends with.
const CERTIFICATE_SUFFIX: &str = "-cert-v01@openssh.com";

/// The key types that are accepted, as OpenSSH names them.
const KEY_TYPES: [&str; 5] = ["ssh-ed25519", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521", "ssh-rsa"];

/// The one call that a proof is for.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    pub method: &'a str,
    /// The origin of the service's public URL, without a trailing slash.
    pub origin: &'a str,
    /// The path and the query as they are sent, with any path the service is published under.
    pub target: &'a str,
    pub body: &'a [u8],
    pub timestamp: &'a str,
    pub nonce: &'a str,
}

impl Call<'_> {
    /// The seven lines that are signed. `public_key` is the public key field of the envelope, so a proof made with a certificate is none for its plain key.
    fn message(&self, public_key: &[u8]) -> String {
        [self.method, self.origin, self.target, &sha256_hex(self.body), self.timestamp, self.nonce, &sha256_hex(public_key)].join("\n")
    }
}

/// The path that the service is published under, without a trailing slash: empty when it has none.
pub fn path_prefix(service: &Url) -> &str {
    service.path().trim_end_matches('/')
}

/// A public key that a client signs with: a plain key or a certificate for one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientKey {
    Plain(KeyData),
    Certificate(Box<Certificate>),
}

impl ClientKey {
    /// Reads a key or a certificate in SSH wire format. `None` when its type is not accepted, or it is not written exactly as OpenSSH writes it.
    pub fn from_blob(blob: &[u8]) -> Option<ClientKey> {
        let name = blob_type(blob)?;
        if !KEY_TYPES.contains(&name.strip_suffix(CERTIFICATE_SUFFIX).unwrap_or(&name)) {
            return None;
        }
        let mut reader = Decoder::from_bytes(blob).ok()?;
        let key = KeyData::decode(&mut reader).ok()?;
        ClientKey::from_data(reader.finish(key).ok()?).filter(|key| key.blob() == blob)
    }

    fn from_data(key: KeyData) -> Option<ClientKey> {
        match key {
            KeyData::Certificate(certificate) => {
                // `rsa-sha2-256-cert-v01@openssh.com` and its like name signatures, and no key.
                let accepted = !matches!(certificate.algorithm(), Algorithm::Rsa { hash: Some(_) });
                (accepted && is_accepted(certificate.public_key()) && is_accepted(certificate.signature_key()))
                    .then_some(ClientKey::Certificate(certificate))
            }
            key => is_accepted(&key).then_some(ClientKey::Plain(key)),
        }
    }

    /// The key or the certificate in SSH wire format.
    pub fn blob(&self) -> Vec<u8> {
        self.data().encode_vec().unwrap_or_default()
    }

    fn data(&self) -> KeyData {
        match self {
            ClientKey::Plain(key) => key.clone(),
            ClientKey::Certificate(certificate) => KeyData::Certificate(certificate.clone()),
        }
    }

    /// The key that signs: a certificate's own, or the plain key itself.
    pub fn signing_key(&self) -> &KeyData {
        match self {
            ClientKey::Plain(key) => key,
            ClientKey::Certificate(certificate) => certificate.public_key(),
        }
    }

    /// The fingerprint of the key that signs, which a certificate shares with its plain key.
    pub fn fingerprint(&self) -> String {
        fingerprint(self.signing_key())
    }
}

/// The type that a blob in SSH wire format starts with.
pub fn blob_type(blob: &[u8]) -> Option<String> {
    String::decode(&mut Decoder::from_bytes(blob).ok()?).ok()
}

/// Whether a blob in SSH wire format is an OpenSSH certificate, of any key type.
pub fn is_certificate(blob: &[u8]) -> bool {
    blob_type(blob).is_some_and(|name| name.ends_with(CERTIFICATE_SUFFIX))
}

fn is_accepted(key: &KeyData) -> bool {
    matches!(key, KeyData::Ed25519(_) | KeyData::Ecdsa(_) | KeyData::Rsa(_))
}

/// Whether `signature` is of an algorithm accepted for keys of its type: the plain one, and for RSA only with SHA-2.
fn is_accepted_signature(signature: &Signature) -> bool {
    match signature.algorithm() {
        Algorithm::Ed25519 | Algorithm::Ecdsa { .. } => true,
        Algorithm::Rsa { hash } => hash.is_some(),
        _ => false,
    }
}

/// A plain key's fingerprint as OpenSSH writes it: `SHA256:` and unpadded base64.
pub fn fingerprint(key: &KeyData) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Whether `text` can name a client, as a certificate's principal or an approved key's label.
pub fn is_client_name(text: &str) -> bool {
    let is_part = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-');
    (1..=63).contains(&text.len()) && text.bytes().all(is_part) && !text.starts_with(['_', '-'])
}

/// What a client's name must be, in words.
pub const CLIENT_NAME_RULE: &str =
    "a client name is 1 to 63 lower-case letters, digits, underscores and hyphens, and starts with a letter or a digit";

/// A plain public key as it is stored and shown: the type and the base64 key, without a comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKeyLine {
    pub text: String,
    pub fingerprint: String,
}

impl PublicKeyLine {
    pub fn of(key: &KeyData) -> PublicKeyLine {
        let text = PublicKey::from(key.clone()).to_openssh().unwrap_or_default();
        PublicKeyLine { text, fingerprint: fingerprint(key) }
    }

    /// Reads one line of an OpenSSH public key file, and leaves its comment out. The error says what is wrong, and repeats none of it.
    pub fn parse(text: &str) -> Result<PublicKeyLine, &'static str> {
        if text.len() > MAX_PUBLIC_KEY_BYTES {
            return Err("an OpenSSH public key is at most 16384 bytes long");
        }
        let line = text.trim_ascii();
        if line.contains(['\n', '\r']) {
            return Err("give one OpenSSH public key, on one line");
        }
        let mut parts = line.split_ascii_whitespace();
        let (Some(name), Some(encoded)) = (parts.next(), parts.next()) else {
            return Err("this is not an OpenSSH public key: one is a key type, a space and the key in base64");
        };
        if !KEY_TYPES.contains(&name) {
            return Err(
                "this is not an OpenSSH public key of an accepted type: use ssh-ed25519, ecdsa-sha2-nistp256, ecdsa-sha2-nistp384, \
                 ecdsa-sha2-nistp521 or ssh-rsa, without options in front of it",
            );
        }
        match STANDARD
            .decode(encoded)
            .ok()
            .filter(|blob| blob_type(blob).as_deref() == Some(name))
            .and_then(|blob| ClientKey::from_blob(&blob))
        {
            Some(ClientKey::Plain(key)) => Ok(PublicKeyLine::of(&key)),
            _ => Err("the key's base64 does not hold a public key of the type in front of it"),
        }
    }
}

/// An SSHSIG envelope made for a call, whose signature has not been checked yet.
#[derive(Clone, Debug)]
pub struct Envelope {
    key: ClientKey,
    signature: Signature,
}

impl Envelope {
    /// Reads the envelope as the header `Kynes-Signature` holds it. `None` when it is not exactly one for Kynes, with an accepted key and algorithm.
    pub fn from_header(value: &str) -> Option<Envelope> {
        let bytes = STANDARD.decode(value).ok()?;
        let mut reader = Decoder::from_bytes(&bytes).ok()?;
        let read = SshSig::decode(&mut reader).ok()?;
        let read = reader.finish(read).ok()?;
        let for_kynes = read.version() == SshSig::VERSION
            && read.namespace() == NAMESPACE
            && read.reserved().is_empty()
            && read.hash_alg() == HashAlg::Sha512
            && is_accepted_signature(read.signature());
        // Written again it is the same, so there is one way to write a proof.
        if !for_kynes || read.encode_vec().ok()? != bytes {
            return None;
        }
        let key = ClientKey::from_blob(&read.public_key().encode_vec().ok()?)?;
        Some(Envelope { key, signature: read.signature().clone() })
    }

    /// The envelope as the header `Kynes-Signature` holds it.
    fn to_header(&self) -> Result<String, ssh_key::Error> {
        let envelope = SshSig::new(self.key.data(), NAMESPACE, HashAlg::Sha512, self.signature.clone())?;
        Ok(STANDARD.encode(envelope.encode_vec()?))
    }

    /// The key it names.
    pub fn key(&self) -> &ClientKey {
        &self.key
    }

    pub fn into_key(self) -> ClientKey {
        self.key
    }

    /// Whether the key it names signed `call`.
    pub fn proves(&self, call: &Call<'_>) -> bool {
        // A certificate names the key that signs and is no key itself.
        let key = self.key.signing_key().clone();
        let message = call.message(&self.key.blob());
        SshSig::new(key.clone(), NAMESPACE, HashAlg::Sha512, self.signature.clone())
            .is_ok_and(|envelope| PublicKey::from(key).verify(NAMESPACE, message.as_bytes(), &envelope).is_ok())
    }
}

/// The signature that `private`, which is the private key of `key`, makes for `call`.
pub fn sign(private: &PrivateKey, key: &ClientKey, call: &Call<'_>) -> Result<Signature, ssh_key::Error> {
    let envelope = private.sign(NAMESPACE, HashAlg::Sha512, call.message(&key.blob()).as_bytes())?;
    Ok(envelope.signature().clone())
}

/// The bytes that the private key of `key` signs for `call`, for a signer that holds it elsewhere.
pub fn to_sign(key: &ClientKey, call: &Call<'_>) -> Result<Vec<u8>, ssh_key::Error> {
    SshSig::signed_data(NAMESPACE, HashAlg::Sha512, call.message(&key.blob()).as_bytes())
}

/// The header `Kynes-Signature` for `call`, from the signature that the private key of `key` made for it. `None` when the service would refuse it.
pub fn signature_header(key: &ClientKey, call: &Call<'_>, signature: Signature) -> Option<String> {
    let envelope = Envelope { key: key.clone(), signature };
    let header = envelope.to_header().ok()?;
    Envelope::from_header(&header).filter(|read| read.proves(call)).map(|_| header)
}

/// Why a certificate is none that a client can call with, whoever signed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertificateFault {
    NotForUsers,
    /// It does not name exactly one principal that is a client name.
    Principal,
    /// It has a critical option, and Kynes knows none.
    CriticalOption,
    /// It is not valid yet or no longer, or its signature is not that of the key it names.
    Invalid,
}

/// Checks everything about a certificate that does not depend on which authorities are trusted, and returns the client's name. `now` is in Unix seconds.
pub fn check_certificate(certificate: &Certificate, now: i64) -> Result<&str, CertificateFault> {
    if certificate.cert_type() != CertType::User {
        return Err(CertificateFault::NotForUsers);
    }
    if !certificate.critical_options().is_empty() {
        return Err(CertificateFault::CriticalOption);
    }
    let [principal] = certificate.valid_principals() else { return Err(CertificateFault::Principal) };
    if !is_client_name(principal) {
        return Err(CertificateFault::Principal);
    }
    let now = u64::try_from(now).map_err(|_| CertificateFault::Invalid)?;
    let signer = certificate.signature_key().fingerprint(HashAlg::Sha256);
    if !is_accepted_signature(certificate.signature()) || certificate.validate_at(now, [&signer]).is_err() {
        return Err(CertificateFault::Invalid);
    }
    Ok(principal)
}

/// The SHA-256 of `bytes`, in lower-case hexadecimal.
fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys of `tests/fixtures/ssh`, which `ssh-keygen` made. Its README says how.
    macro_rules! fixture {
        ($name:literal) => {
            include_str!(concat!("../tests/fixtures/ssh/", $name))
        };
    }

    const CALL: Call<'static> = Call {
        method: "POST",
        origin: "https://kynes.example.com",
        target: "/kynes/api/agent/requests?a=%2F&a=1",
        body: b"{\"label\": \"x\"}",
        timestamp: "1797408000",
        nonce: "AAECAwQFBgcICQoLDA0ODw",
    };

    /// The base64 of an armored signature, on one line.
    fn header(armored: &str) -> String {
        armored.lines().filter(|line| !line.starts_with("-----")).collect()
    }

    /// The public key, the certificate, and what `ssh-keygen -Y sign` made of the message of [`CALL`] with each.
    const SIGNED: [(&str, &str, &str, &str); 5] = [
        (fixture!("ed25519.pub"), fixture!("ed25519-cert.pub"), fixture!("ed25519.sig"), fixture!("ed25519-cert.sig")),
        (fixture!("p256.pub"), fixture!("p256-cert.pub"), fixture!("p256.sig"), fixture!("p256-cert.sig")),
        (fixture!("p384.pub"), fixture!("p384-cert.pub"), fixture!("p384.sig"), fixture!("p384-cert.sig")),
        (fixture!("p521.pub"), fixture!("p521-cert.pub"), fixture!("p521.sig"), fixture!("p521-cert.sig")),
        (fixture!("rsa.pub"), fixture!("rsa-cert.pub"), fixture!("rsa.sig"), fixture!("rsa-cert.sig")),
    ];

    /// Each message that was signed, which the fixtures hold too, so that they can be made again.
    #[test]
    fn the_message_is_seven_lines_that_end_with_the_digest_of_the_key_that_is_sent() {
        let blob = |line: &str| STANDARD.decode(line.split(' ').nth(1).unwrap().trim()).unwrap();
        assert_eq!(CALL.message(&blob(fixture!("ed25519.pub"))), fixture!("ed25519.message"));
        assert_eq!(CALL.message(&blob(fixture!("ed25519-cert.pub"))), fixture!("ed25519-cert.message"));
    }

    #[test]
    fn signatures_that_openssh_made_with_every_kind_of_key_and_certificate_are_proofs_of_that_one_call() {
        for (public, certificate, plain_signature, certificate_signature) in SIGNED {
            let kind = public.split(' ').next().unwrap();
            for (line, armored) in [(public, plain_signature), (certificate, certificate_signature)] {
                let envelope = Envelope::from_header(&header(armored)).unwrap_or_else(|| panic!("{kind}: not read"));
                assert!(envelope.proves(&CALL), "{kind}");
                assert_eq!(STANDARD.encode(envelope.key().blob()), line.split(' ').nth(1).unwrap().trim(), "{kind}");
                assert_eq!(envelope.key().fingerprint(), PublicKeyLine::parse(public).unwrap().fingerprint, "{kind}");
                let others = [
                    Call { method: "GET", ..CALL },
                    Call { origin: "https://kynes.example.org", ..CALL },
                    Call { target: "/kynes/api/agent/requests?a=/&a=1", ..CALL },
                    Call { body: b"{\"label\":\"x\"}", ..CALL },
                    Call { timestamp: "1797408001", ..CALL },
                    Call { nonce: "BBECAwQFBgcICQoLDA0ODw", ..CALL },
                ];
                for other in others {
                    assert!(!envelope.proves(&other), "{kind}: {other:?}");
                }
            }
            // The certificate and its key make different proofs, although the same private key signs both.
            let plain = Envelope::from_header(&header(plain_signature)).unwrap();
            let swapped = Envelope { key: Envelope::from_header(&header(certificate_signature)).unwrap().key, ..plain };
            assert!(!swapped.proves(&CALL), "{kind}");
        }
    }

    #[test]
    fn an_envelope_that_is_not_exactly_one_for_kynes_is_none() {
        let good = header(fixture!("ed25519.sig"));
        let bytes = STANDARD.decode(&good).unwrap();
        assert!(Envelope::from_header(&good).is_some());
        let mut longer = bytes.clone();
        longer.push(0);
        let mut version = bytes.clone();
        version[9] = 0;
        let changed = |from: &[u8], to: &[u8]| {
            let at = bytes.windows(from.len()).position(|window| window == from).unwrap();
            [&bytes[..at], to, &bytes[at + from.len()..]].concat()
        };
        let cases = [
            STANDARD.encode(&longer),
            STANDARD.encode(&bytes[..bytes.len() - 1]),
            STANDARD.encode(&version),
            STANDARD.encode(changed(b"kynes-agent-v1", b"kynes-agent-v2")),
            STANDARD.encode(changed(b"\0\0\0\x06sha512", b"\0\0\0\x06sha256")),
            // The reserved field, which comes before the hash algorithm.
            STANDARD.encode(changed(b"\0\0\0\0\0\0\0\x06sha512", b"\0\0\0\x01x\0\0\0\x06sha512")),
            good.trim_end_matches('=').to_owned(),
            format!("{good} "),
            fixture!("ed25519.sig").to_owned(),
            String::new(),
        ];
        for (index, case) in cases.iter().enumerate() {
            assert!(Envelope::from_header(case).is_none(), "case {index}");
        }
        // The same signature by RSA with SHA-1 names an algorithm that is not accepted.
        let rsa = STANDARD.decode(header(fixture!("rsa.sig"))).unwrap();
        let at = rsa.windows(12).position(|window| window == b"rsa-sha2-512").unwrap();
        let signature_at = at - 8;
        let field = |bytes: &[u8]| [&u32::try_from(bytes.len()).unwrap().to_be_bytes()[..], bytes].concat();
        let old = [field(b"ssh-rsa"), rsa[at + 12..].to_vec()].concat();
        assert!(Envelope::from_header(&STANDARD.encode([&rsa[..signature_at], &field(&old)].concat())).is_none());
    }

    #[test]
    fn a_public_key_line_loses_its_comment_and_is_read_only_as_one_plain_key() {
        let line = fixture!("ed25519.pub");
        let key = PublicKeyLine::parse(line).unwrap();
        assert_eq!(key.text, line.split(' ').take(2).collect::<Vec<_>>().join(" "));
        assert_eq!(key.fingerprint, fixture!("ed25519.fingerprint").trim());
        assert_eq!(PublicKeyLine::parse(&key.text).unwrap(), key);
        let encoded = key.text.split(' ').nth(1).unwrap();
        let cases = [
            String::new(),
            "ssh-ed25519".to_owned(),
            encoded.to_owned(),
            format!("no-pty {}", key.text),
            format!("{}\n{}", key.text, key.text),
            format!("ssh-rsa {encoded}"),
            format!("ssh-ed25519 {}", &encoded[..encoded.len() - 4]),
            fixture!("ed25519-cert.pub").to_owned(),
            "ssh-dss AAAAB3NzaC1kc3M=".to_owned(),
            format!("{} {}", key.text, "x".repeat(MAX_PUBLIC_KEY_BYTES)),
        ];
        for case in cases {
            assert!(PublicKeyLine::parse(&case).is_err(), "{}", &case[..case.len().min(80)]);
        }
    }

    #[test]
    fn a_client_name_is_short_lower_case_ascii() {
        for good in ["a", "0", "tools", "build_box", "build-box", &"a".repeat(63)] {
            assert!(is_client_name(good), "{good}");
        }
        for bad in ["", "_a", "-a", "Build", "build box", "*", "a.b", "a\n", "é", &"a".repeat(64)] {
            assert!(!is_client_name(bad), "{bad:?}");
        }
    }
}
