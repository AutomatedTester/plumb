use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

fn plumb() -> Command {
    Command::new(env!("CARGO_BIN_EXE_plumb"))
}

#[test]
fn version_prints_the_crate_version() {
    let out = plumb().arg("--version").output().unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        format!("plumb {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn mock_server_reports_the_address_it_listens_on() {
    let mut child = plumb()
        .args(["mock-server", "--listen", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(
        line.starts_with("plumb mock server listening on ws://127.0.0.1:"),
        "got {line:?}"
    );
}
