//! `kynes config validate` and `kynes config show`, run as a user runs them.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

/// The binary with a clean environment, so the host's `BAO_ADDR` or
/// `KYNES_*` variables cannot change the result.
fn kynes(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kynes"));
    command.env_clear().env("HOME", dir).env("PATH", std::env::var_os("PATH").unwrap_or_default()).current_dir(dir);
    command
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn example(mode: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("docs/user/examples/{mode}.yml")).to_string_lossy().into_owned()
}

const SECRETS: &str = "
public-url: https://kynes.example.com
oidc:
  issuer-url: https://id.example.com
  client-id: kynes
  client-secret: { command: [sh, -c, 'touch helper-ran; echo x'] }
cookie-key: { value: hunter2-cookie-key }
vault:
  address: https://unreachable.invalid:8200
  auth: { mode: approle, role-id: secret-role-id, secret-id: { value: hunter2-secret-id } }
";

#[test]
fn validate_accepts_each_committed_example() {
    let dir = tempfile::tempdir().unwrap();
    for mode in ["client", "server"] {
        let output = kynes(dir.path()).args(["config", "validate", "--mode", mode, "--config", &example(mode)]).output().unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        assert!(text(&output.stdout).starts_with(&format!("The {mode} configuration is valid.\n")));

        let output = kynes(dir.path()).args(["config", "validate", "--mode", mode, "--config", &example(mode), "--json"]).output().unwrap();
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["valid"], true);
        assert_eq!(result["mode"], mode);
    }
}

#[test]
fn validate_exits_2_and_reports_every_problem() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("server.yml"), "public-url: not-a-url\nlisten_address: x\n").unwrap();
    let output = kynes(dir.path()).args(["config", "validate", "--mode", "server", "-c", "server.yml"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("error: public-url (from file "), "{stderr}");
    assert!(stderr.contains("server.yml: holds a setting that does not exist here"), "{stderr}");
    assert!(!stderr.contains("listen_address"), "{stderr}");
    assert!(stderr.ends_with("The server configuration is not valid.\n"), "{stderr}");

    let output = kynes(dir.path()).args(["config", "validate", "--mode", "server", "-c", "server.yml", "--json"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["valid"], false);
    assert_eq!(result["errors"].as_array().unwrap().len(), 2, "{result}");
    assert_eq!(result["errors"][0]["setting"], "public-url");
}

#[test]
fn validate_reports_a_missing_default_file_only_through_the_settings_it_lacks() {
    let dir = tempfile::tempdir().unwrap();
    let output = kynes(dir.path()).args(["config", "validate", "--mode", "client"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).contains("service-url: is required unless `offline` is true"), "{}", text(&output.stderr));
    let output = kynes(dir.path()).args(["config", "validate", "--mode", "client", "--offline"]).output().unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
}

#[test]
fn show_prints_each_value_s_source_and_never_a_secret() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("server.yml"), SECRETS).unwrap();
    let show = |json: bool| -> Output {
        let mut command = kynes(dir.path());
        command
            .args(["config", "show", "--mode", "server", "-c", "server.yml", "--listen-address", "127.0.0.1:9000"])
            .env("KYNES_STATE_DIR", "/srv/kynes");
        if json {
            command.arg("--json");
        }
        command.output().unwrap()
    };

    let output = show(false);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("listen-address: \"127.0.0.1:9000\"  # flag --listen-address\n"), "{stdout}");
    assert!(stdout.contains("state-dir: \"/srv/kynes\"  # environment variable KYNES_STATE_DIR\n"), "{stdout}");
    assert!(stdout.contains("claim: \"operator\"  # default\n"), "{stdout}");
    assert!(stdout.contains("value: \"<redacted>\""), "{stdout}");

    let output = show(true);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["configuration"]["cookie-key"]["value"], "<redacted>");
    assert_eq!(result["configuration"]["vault"]["auth"]["role-id"], "<redacted>");
    assert_eq!(result["sources"]["listen-address"], "flag --listen-address");

    for output in [show(false), show(true)] {
        let all = format!("{}{}", text(&output.stdout), text(&output.stderr));
        for secret in ["hunter2", "secret-role-id"] {
            assert!(!all.contains(secret), "{secret} was printed:\n{all}");
        }
    }
    assert!(!dir.path().join("helper-ran").exists(), "show ran a credential helper");
}

#[test]
fn inspecting_an_ssh_identity_opens_no_key_and_calls_no_agent() {
    let dir = tempfile::tempdir().unwrap();
    // The key file is not there, and the agent would hear a call.
    std::fs::write(dir.path().join("client.yml"), "service-url: https://kynes.example.com\nssh-identity: file:keys/kynes\n").unwrap();
    let agent = std::os::unix::net::UnixListener::bind(dir.path().join("agent")).unwrap();
    agent.set_nonblocking(true).unwrap();
    for identity in [&[][..], &["--ssh-identity", "comment:kynes-client"]] {
        for command in ["validate", "show"] {
            let run = kynes(dir.path())
                .args(["config", command, "--mode", "client", "-c", "client.yml"])
                .args(identity)
                .env("SSH_AUTH_SOCK", dir.path().join("agent"))
                .output()
                .unwrap();
            assert!(run.status.success(), "{}", text(&run.stderr));
            if command == "show" {
                let shown = match identity {
                    [] => format!("ssh-identity: \"file:{}\"  # file ", dir.path().join("keys/kynes").display()),
                    _ => "ssh-identity: \"comment:kynes-client\"  # flag --ssh-identity\n".to_owned(),
                };
                assert!(text(&run.stdout).contains(&shown), "{}", text(&run.stdout));
            }
        }
    }
    assert!(agent.accept().is_err(), "the agent was called");
}

#[test]
fn the_credentials_flag_of_0_2_0_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("own.yml"), "").unwrap();
    for args in [
        &["config", "validate", "--mode", "client"][..],
        &["config", "show", "--mode", "server"],
        &["request", "--label", "x"],
        &["templates"],
    ] {
        let output = kynes(dir.path()).args(args).args(["--credentials", "own.yml"]).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(text(&output.stderr).contains("unexpected argument '--credentials'"), "{args:?}: {}", text(&output.stderr));
    }
}

#[test]
fn a_literal_secret_is_never_a_flag_and_an_unknown_flag_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for flag in ["--cookie-key-value", "--cookie-key", "--listen"] {
        let output = kynes(dir.path()).args(["config", "validate", "--mode", "server", flag, "x"]).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{flag}");
        assert!(text(&output.stderr).contains("unexpected argument"), "{flag}: {}", text(&output.stderr));
    }
}

#[test]
fn the_short_help_stays_short_and_the_long_help_lists_every_setting() {
    let dir = tempfile::tempdir().unwrap();
    let short = text(&kynes(dir.path()).args(["config", "show", "-h"]).output().unwrap().stdout);
    assert!(!short.contains("--oidc-client-id"), "{short}");
    let long = text(&kynes(dir.path()).args(["config", "show", "--help"]).output().unwrap().stdout);
    for flag in ["--oidc-client-id", "--cookie-key-file", "--vault-auth-mode", "--service-url", "--offline", "--no-offline"] {
        assert!(long.contains(flag), "{flag} is not in:\n{long}");
    }
    assert!(long.contains("[server: KYNES_OIDC_CLIENT_ID]"), "{long}");
}
