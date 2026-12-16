//! The `kynes` binary, run as a user runs it.

use std::process::Command;

fn kynes() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kynes"))
}

#[test]
fn prints_the_package_version() {
    let output = kynes().arg("--version").output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("kynes {}\n", env!("CARGO_PKG_VERSION")));
}
