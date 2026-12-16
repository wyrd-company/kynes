//! The `kynes` binary, run as a user runs it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

fn kynes() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kynes"))
}

/// A running `kynes serve`, stopped when dropped.
struct Service(Child);

impl Drop for Service {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[test]
fn prints_the_package_version() {
    let output = kynes().arg("--version").output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("kynes {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn the_service_serves_the_index_page_embedded_in_the_binary() {
    let mut child = kynes().args(["serve", "--listen", "127.0.0.1:0"]).stderr(Stdio::piped()).spawn().unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let service = Service(child);

    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    let address = line.trim().strip_prefix("listening on http://").unwrap_or_else(|| panic!("unexpected start-up line: {line:?}"));

    let mut stream = TcpStream::connect(address).unwrap();
    write!(stream, "GET / HTTP/1.0\r\nHost: {address}\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    drop(service);

    assert!(response.starts_with("HTTP/1.0 200"), "{response}");
    assert!(response.contains(r#"<div id="root">"#), "{response}");
}
