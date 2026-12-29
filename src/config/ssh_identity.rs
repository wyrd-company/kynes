//! The setting `ssh-identity`, which selects the SSH key or certificate that signs the calls of the agent commands. It names a key and never holds one.

use std::path::PathBuf;

/// The one identity that the client signs with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshIdentity {
    /// The one that the SSH agent holds which matches both.
    Agent { kind: IdentityKind, by: IdentityMatch },
    /// An unencrypted OpenSSH private key file.
    File(PathBuf),
    /// The same, with its certificate at `<path>-cert.pub`.
    CertificateFile(PathBuf),
}

/// Which of the agent's identities are looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityKind {
    Any,
    Certificate,
    Plain,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentityMatch {
    /// The exact comment.
    Comment(String),
    /// The fingerprint of the key, `SHA256:` included, which a certificate shares with its plain key.
    Fingerprint(String),
}

/// The forms that hold a path.
const PATH_FORMS: [&str; 2] = ["file:", "cert-file:"];

/// Splits an identity that names a file into its form and the path.
pub(super) fn split_path(text: &str) -> Option<(&'static str, &str)> {
    PATH_FORMS.into_iter().find_map(|form| Some((form, text.strip_prefix(form)?)))
}

impl SshIdentity {
    /// Reads the setting, whose form the schema has checked.
    pub fn parse(text: &str) -> Option<SshIdentity> {
        if let Some((form, path)) = split_path(text) {
            let path = PathBuf::from(path);
            return Some(if form == "file:" { SshIdentity::File(path) } else { SshIdentity::CertificateFile(path) });
        }
        let (kind, by) = match text.split_once(':')? {
            ("cert", by) => (IdentityKind::Certificate, by),
            ("plain", by) => (IdentityKind::Plain, by),
            _ => (IdentityKind::Any, text),
        };
        let by = match by.split_once(':')? {
            ("comment", comment) => IdentityMatch::Comment(comment.to_owned()),
            ("fingerprint", fingerprint) => IdentityMatch::Fingerprint(fingerprint.to_owned()),
            _ => return None,
        };
        Some(SshIdentity::Agent { kind, by })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_form_names_one_identity() {
        let agent = |kind, by| Some(SshIdentity::Agent { kind, by });
        let comment = |text: &str| IdentityMatch::Comment(text.to_owned());
        assert_eq!(SshIdentity::parse("comment:kynes-client"), agent(IdentityKind::Any, comment("kynes-client")));
        assert_eq!(SshIdentity::parse("cert:comment:a:b c"), agent(IdentityKind::Certificate, comment("a:b c")));
        assert_eq!(SshIdentity::parse("comment:cert:x"), agent(IdentityKind::Any, comment("cert:x")));
        let fingerprint = IdentityMatch::Fingerprint("SHA256:abc".to_owned());
        assert_eq!(SshIdentity::parse("plain:fingerprint:SHA256:abc"), agent(IdentityKind::Plain, fingerprint));
        assert_eq!(SshIdentity::parse("file:/a:b"), Some(SshIdentity::File("/a:b".into())));
        assert_eq!(SshIdentity::parse("cert-file:/a"), Some(SshIdentity::CertificateFile("/a".into())));
        for none in ["", "kynes-client", "key:x", "cert:x", "cert:file:/a"] {
            assert_eq!(SshIdentity::parse(none), None, "{none}");
        }
    }
}
