//! What a daemon may do, wherever it was started from: `plumb mcp`'s
//! `--capabilities` and `--record-tapes`, and what a daemon passes on to
//! the ones the scripts it runs start (spec/agents.md, "Capabilities").

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// `plumb`, started from no daemon's script.
fn plumb() -> Command {
    let mut plumb = Command::new(env!("CARGO_BIN_EXE_plumb"));
    plumb
        .env_remove("PLUMB_CAPABILITIES")
        .env_remove("PLUMB_RECORD_TAPES");
    plumb
}

/// A repository with one npm package, whose test script writes what it
/// finds in its environment to `app/env.json`, in a gated world on a
/// virtual clock: a session needs no capability, unless it records.
fn repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| std::fs::write(repo.path().join(path), text).unwrap();
    std::fs::create_dir(repo.path().join("app")).unwrap();
    write(
        "plumb.toml",
        "[world]\nseed = 0\nclock = { mode = \"virtual\", start = \"2026-01-01T09:00:00Z\" }\n",
    );
    write(
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["app"]}"#,
    );
    write(
        "app/package.json",
        r#"{"name":"@x/app","scripts":{"test":"node env.mjs"}}"#,
    );
    write(
        "app/env.mjs",
        r#"import { writeFileSync } from "node:fs";
const { PLUMB_URL: url, PLUMB_CAPABILITIES: capabilities, PLUMB_RECORD_TAPES: record } = process.env;
writeFileSync("env.json", JSON.stringify({ url, capabilities, record }));
"#,
    );
    repo
}

/// What the test script in `repo` found in its environment.
fn script_env(repo: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(repo.join("app/env.json")).unwrap()).unwrap()
}

/// A `plumb up`, killed when dropped.
struct Up {
    child: Child,
    url: String,
}

impl Drop for Up {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Up {
    fn start(repo: &Path, args: &[&str], env: &[(&str, &str)]) -> Up {
        let mut child = plumb()
            .args(["up", "--listen", "127.0.0.1:0"])
            .args(args)
            .envs(env.iter().copied())
            .current_dir(repo)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let url = line
            .trim()
            .strip_prefix("plumb daemon listening on ")
            .unwrap_or_else(|| panic!("got {line:?}"))
            .to_string();
        Up { child, url }
    }

    /// Calls a method and gives its result, or its error's data.
    fn call(&self, command: &[&str]) -> Value {
        let out = plumb()
            .args(command)
            .args(["--daemon", &self.url, "--json"])
            .output()
            .unwrap();
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!("{e}: {out:?}");
        });
        reply.get("data").cloned().unwrap_or(reply)
    }
}

/// The capabilities `error` says the call lacked.
fn lacked(error: &Value) -> Vec<&str> {
    assert_eq!(error["kind"], "capability_denied", "{error}");
    let choices = error["choices"].as_array().unwrap();
    choices
        .iter()
        .map(|c| c["value"].as_str().unwrap())
        .collect()
}

const FORK: [&str; 6] = ["session", "fork", "--run", "r-none", "--seq", "0"];

/// A `plumb mcp`, which ends when its stdin is dropped.
struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Mcp {
    fn start(repo: &Path, args: &[&str], env: &[(&str, &str)]) -> Mcp {
        let mut child = plumb()
            .arg("mcp")
            .args(args)
            .envs(env.iter().copied())
            .current_dir(repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut mcp = Mcp {
            child,
            stdin,
            stdout,
        };
        mcp.ask(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
        );
        mcp
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.stdin, "{request}").unwrap();
        let mut reply = String::new();
        self.stdout.read_line(&mut reply).unwrap();
        let reply: Value = serde_json::from_str(&reply).unwrap();
        reply["result"].clone()
    }

    /// Calls a tool and gives its result, or its error's data.
    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        let result = self.ask("tools/call", json!({"name": name, "arguments": arguments}));
        if result["isError"] == false {
            return result["structuredContent"].clone();
        }
        let error: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        error["data"].clone()
    }

    fn end(self) {
        let Mcp {
            mut child, stdin, ..
        } = self;
        drop(stdin);
        assert!(child.wait().unwrap().success());
    }
}

/// What `command` says as it exits 2. One that runs on is stopped.
fn refused(command: &mut Command) -> String {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("still running: {command:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stderr = std::io::read_to_string(child.stderr.take().unwrap()).unwrap();
    assert_eq!(status.code(), Some(2), "{stderr}");
    stderr
}

#[test]
fn mcp_grants_no_session_more_than_its_capabilities() {
    let repo = repo();
    let mut mcp = Mcp::start(repo.path(), &["--capabilities", "record,promote"], &[]);
    let error = mcp.tool("session_fork", json!({"run": "r-none", "seq": 0}));
    assert_eq!(lacked(&error), ["fork"]);
    mcp.end();
}

#[test]
fn mcp_records_tapes_when_told_to() {
    // A session of a recording daemon needs record, so without it the
    // refusal says the daemon records.
    let repo = repo();
    let args = ["--record-tapes", "--capabilities", "none"];
    let mut mcp = Mcp::start(repo.path(), &args, &[]);
    let error = mcp.tool("session_new", json!({}));
    assert_eq!(lacked(&error), ["record"]);
    mcp.end();
}

#[test]
fn mcp_takes_no_ceiling_for_a_daemon_it_does_not_start() {
    let daemon = ["mcp", "--daemon", "ws://127.0.0.1:1"];
    let why = refused(plumb().args(daemon).args(["--capabilities", "fork"]));
    assert!(why.contains("cannot be used with"), "{why}");
    let why = refused(plumb().args(daemon).arg("--record-tapes"));
    assert!(why.contains("cannot be used with"), "{why}");
}

#[test]
fn a_script_mcp_runs_finds_its_daemon_and_its_limits() {
    // A promoted test opens its session at PLUMB_URL, so it must be this
    // daemon, not one whose script started plumb mcp.
    let repo = repo();
    let args = ["--capabilities", "record,pass_through", "--record-tapes"];
    let elsewhere = ("PLUMB_URL", "ws://127.0.0.1:1");
    let mut mcp = Mcp::start(repo.path(), &args, &[elsewhere]);
    let run = mcp.tool("test_run", json!({"selection": "all"}));
    assert_eq!(run["outcome"], "pass", "{run}");
    let env = script_env(repo.path());
    assert_eq!(env["capabilities"], "record,pass_through");
    assert_eq!(env["record"], "1");
    let url = env["url"].as_str().unwrap();
    assert_ne!(url, elsewhere.1);
    let addr = url.strip_prefix("ws://").unwrap();
    std::net::TcpStream::connect(addr).expect("the daemon listens at PLUMB_URL");
    mcp.end();
}

#[test]
fn a_script_an_uncapped_daemon_runs_finds_no_limits() {
    let repo = repo();
    let up = Up::start(repo.path(), &[], &[]);
    up.call(&["test", "run", "--selection", "all"]);
    let env = script_env(repo.path());
    assert_eq!(env["url"], up.url.as_str());
    assert_eq!(env.get("capabilities"), None, "{env}");
    assert_eq!(env.get("record"), None, "{env}");
}

#[test]
fn a_daemon_grants_no_more_than_the_one_that_ran_its_script() {
    let repo = repo();
    let inherited = [("PLUMB_CAPABILITIES", "record, promote")];
    // With no ceiling of its own it has the inherited one.
    let up = Up::start(repo.path(), &[], &inherited);
    assert_eq!(lacked(&up.call(&FORK)), ["fork"]);
    // One of its own does not lift it, and what it runs gets what is left.
    let args = ["--capabilities", "fork,promote"];
    let up = Up::start(repo.path(), &args, &inherited);
    assert_eq!(lacked(&up.call(&FORK)), ["fork"]);
    up.call(&["test", "run", "--selection", "all"]);
    assert_eq!(script_env(repo.path())["capabilities"], "promote");
    // Nothing left is nothing granted, not everything.
    let args = ["--capabilities", "fork"];
    let up = Up::start(repo.path(), &args, &inherited);
    assert_eq!(lacked(&up.call(&FORK)), ["fork"]);
    up.call(&["test", "run", "--selection", "all"]);
    assert_eq!(script_env(repo.path())["capabilities"], "none");
}

#[test]
fn a_daemon_records_tapes_when_the_one_that_ran_its_script_does() {
    let repo = repo();
    let env = [("PLUMB_RECORD_TAPES", "1"), ("PLUMB_CAPABILITIES", "none")];
    let up = Up::start(repo.path(), &[], &env);
    assert_eq!(lacked(&up.call(&["session", "new"])), ["record"]);
}

#[test]
fn a_command_with_its_own_daemon_is_held_too() {
    let repo = repo();
    let out = plumb()
        .args(FORK)
        .arg("--json")
        .env("PLUMB_CAPABILITIES", "promote")
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(lacked(&error["data"]), ["fork"]);
}

#[test]
fn an_inherited_ceiling_that_cannot_be_read_starts_nothing() {
    let repo = repo();
    for command in [&["up", "--listen", "127.0.0.1:0"][..], &["mcp"], &["test"]] {
        let mut plumb = plumb();
        plumb
            .args(command)
            .current_dir(repo.path())
            .env("PLUMB_CAPABILITIES", "fork,everything");
        let why = refused(&mut plumb);
        assert!(why.contains("PLUMB_CAPABILITIES"), "{command:?}: {why}");
        assert!(why.contains("everything"), "{command:?}: {why}");
    }
}

/// Each subagent's file starts a server held to what spec/skills.md lets it
/// do, whatever its host allows: `(name, capabilities, records)`.
#[test]
fn every_subagents_server_is_held_to_its_capabilities() {
    let expected = [
        ("plumb-flake-investigator", "fork", false),
        ("plumb-gap-closer", "fork,promote", false),
        ("plumb-tape-refresher", "record,pass_through", true),
    ];
    let shipped = &plumb_skills::Library::shipped().subagents;
    let names: Vec<&str> = shipped.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, expected.map(|(name, ..)| name));

    for (subagent, (name, capabilities, records)) in shipped.iter().zip(expected) {
        let args = subagent
            .claude
            .lines()
            .find_map(|l| l.trim().strip_prefix("args: "))
            .unwrap();
        let args: Vec<String> = serde_json::from_str(args).unwrap();
        assert_eq!(args[0], "mcp");
        let args: Vec<&str> = args[1..].iter().map(String::as_str).collect();

        let repo = repo();
        let mut mcp = Mcp::start(repo.path(), &args, &[]);
        let run = mcp.tool("test_run", json!({"selection": "all"}));
        assert_eq!(run["outcome"], "pass", "{name}: {run}");
        let env = script_env(repo.path());
        assert_eq!(env["capabilities"], capabilities, "{name}");
        assert_eq!(env.get("record").is_some(), records, "{name}");
        if !capabilities.contains("fork") {
            let error = mcp.tool("session_fork", json!({"run": "r-none", "seq": 0}));
            assert_eq!(lacked(&error), ["fork"], "{name}");
        }
        mcp.end();
    }
}
