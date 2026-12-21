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

#[test]
fn tapes_check_with_no_tapes_says_so_and_passes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plumb.toml"), "").unwrap();
    let out = plumb()
        .args(["tapes", "check"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "no tapes to check\n"
    );
}

#[test]
fn tapes_check_reports_a_file_that_is_not_a_tape_as_a_tool_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plumb.toml"), "").unwrap();
    let tapes = dir.path().join("e2e/tapes");
    std::fs::create_dir_all(&tapes).unwrap();
    std::fs::write(tapes.join("t.json"), "{\"version\": 1}").unwrap();
    let out = plumb()
        .args(["tapes", "check"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("e2e/tapes/t.json"), "{err}");
}

#[test]
fn tapes_check_of_a_path_that_is_not_there_is_a_bad_request() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plumb.toml"), "").unwrap();
    let out = plumb()
        .args(["tapes", "check", "e2e/tapes/nope.json"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[test]
fn tapes_check_reports_every_bad_tape_not_just_the_first() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("plumb.toml"), "").unwrap();
    let tapes = dir.path().join("e2e/tapes");
    std::fs::create_dir_all(&tapes).unwrap();
    std::fs::write(tapes.join("a.json"), "{\"version\": 1}").unwrap();
    std::fs::write(tapes.join("b.json"), "not json").unwrap();
    let out = plumb()
        .args(["tapes", "check"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("a.json") && err.contains("b.json"), "{err}");
}

/// `plumb mcp` speaks MCP on stdin and stdout and forwards each tool call
/// to the daemon `--daemon` names, here the mock server.
#[test]
fn mcp_forwards_tool_calls_to_the_daemon() {
    use std::io::Write;

    /// Stops the child even when the test panics.
    struct Stop(std::process::Child);
    impl Drop for Stop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let mut server = Stop(
        plumb()
            .args(["mock-server", "--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let url = line.trim().rsplit(' ').next().unwrap().to_string();

    let mut mcp = plumb()
        .args(["mcp", "--daemon", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = mcp.stdin.take().unwrap();
    let mut stdout = BufReader::new(mcp.stdout.take().unwrap());
    let mut ask = |request: serde_json::Value| {
        writeln!(stdin, "{request}").unwrap();
        let mut reply = String::new();
        stdout.read_line(&mut reply).unwrap();
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()
    };

    let init = ask(
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}}}),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "plumb", "{init}");

    let created = ask(
        serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "session_new", "arguments": {}}}),
    );
    assert_eq!(created["result"]["isError"], false, "{created}");
    assert_eq!(
        created["result"]["structuredContent"]["session"],
        "mock-session-1"
    );

    // The daemon checks params; its error comes back whole.
    let refused = ask(
        serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "session_new", "arguments": {"bogus": 1}}}),
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let error: serde_json::Value =
        serde_json::from_str(refused["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(error["data"]["kind"], "invalid_params");

    drop(stdin);
    assert!(mcp.wait().unwrap().success());
}
