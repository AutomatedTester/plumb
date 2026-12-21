//! An agent's MCP session against the wired engine: the MCP server in front
//! of the daemon, in front of real Chrome over WebDriver BiDi. The agent runs
//! the affected tests, drives a test twice across a commit that breaks it,
//! reads the failure's first divergence and drills into it by handle, all
//! through MCP tools and resources, never the protocol directly.
//!
//! Needs chromedriver and a Chrome of the same major version, as in
//! `sessions.rs`. Without them it says so and passes, unless
//! `PLUMB_REQUIRE_BROWSER` is set, as in CI.

use std::{path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use plumb_browser::browser::LaunchOptions;
use plumb_build::{BuildAdapter, Target, TargetKind};
use plumb_daemon::{Daemon, Dispatch};
use plumb_engine::Wired;
use plumb_protocol::{
    protocol::{Error, ItemOutcome, Method, RunItem},
    tool::ToolResult,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};

/// A page whose button shows `word` a little later, on the page's own timer.
fn page(word: &str) -> String {
    let html = format!(
        r#"<button onclick="setTimeout(() => {{
  const p = document.createElement('p');
  p.textContent = '{word}';
  document.body.append(p);
}}, 50)">Check out</button>"#
    );
    let mut out = String::from("data:text/html;charset=utf-8,");
    for b in html.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn browser() -> Option<LaunchOptions> {
    let options = LaunchOptions::from_env();
    if options.is_none() {
        assert!(
            std::env::var_os("PLUMB_REQUIRE_BROWSER").is_none(),
            "PLUMB_REQUIRE_BROWSER is set but no chromedriver was found"
        );
        eprintln!("skipped: no chromedriver (set PLUMB_CHROMEDRIVER)");
    }
    options
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// One library and its tests, which pass.
struct Graph;

impl BuildAdapter for Graph {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        Ok(vec![
            Target {
                id: "fake:lib".into(),
                kind: TargetKind::Library,
                inputs: vec![],
                deps: vec![],
                stamps: vec![],
            },
            Target {
                id: "fake:lib-tests".into(),
                kind: TargetKind::Test,
                inputs: vec![],
                deps: vec!["fake:lib".into()],
                stamps: vec![],
            },
        ])
    }
    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(self.passed(targets))
    }
    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        Ok(self.passed(targets))
    }
}

impl Graph {
    fn passed(&self, targets: &[String]) -> Vec<RunItem> {
        targets
            .iter()
            .map(|t| RunItem {
                name: t.clone(),
                outcome: ItemOutcome::Pass,
                reason: None,
            })
            .collect()
    }
}

/// The MCP server's backend: the daemon, in this process.
struct InProcess(Daemon);

#[async_trait]
impl plumb_mcp::Backend for InProcess {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        self.0.call(method, params).await
    }
}

/// The agent's end of the MCP pipe.
struct Agent {
    input: DuplexStream,
    output: Lines<BufReader<DuplexStream>>,
    id: u64,
}

impl Agent {
    async fn start(daemon: Daemon) -> Agent {
        let (input, server_in) = tokio::io::duplex(1 << 20);
        let (server_out, output) = tokio::io::duplex(1 << 20);
        tokio::spawn(plumb_mcp::serve(
            BufReader::new(server_in),
            server_out,
            Arc::new(InProcess(daemon)),
        ));
        let mut agent = Agent {
            input,
            output: BufReader::new(output).lines(),
            id: 0,
        };
        let init = agent
            .request(
                "initialize",
                json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "agent", "version": "0"}}),
            )
            .await;
        assert_eq!(init["serverInfo"]["name"], "plumb", "{init}");
        agent.notify("notifications/initialized").await;
        agent
    }

    async fn send(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.input.write_all(line.as_bytes()).await.unwrap();
    }

    async fn notify(&mut self, method: &str) {
        self.send(json!({"jsonrpc": "2.0", "method": method})).await;
    }

    /// One request's result; a JSON-RPC error fails the test.
    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        let line = tokio::time::timeout(Duration::from_secs(90), self.output.next_line())
            .await
            .expect("a reply within 90s")
            .unwrap()
            .expect("a reply");
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id, "{reply}");
        assert!(reply.get("error").is_none(), "{method} {params}: {reply}");
        reply["result"].clone()
    }

    /// A tool call's typed result; a tool error fails the test.
    async fn tool(&mut self, name: &str, arguments: Value) -> Value {
        let result = self
            .request("tools/call", json!({"name": name, "arguments": arguments}))
            .await;
        assert_eq!(result["isError"], false, "{name} {arguments}: {result}");
        result["structuredContent"].clone()
    }

    /// Drives one test of the checkout button through a session named
    /// `test`, on a page that shows `shows`, and checks for "Paid".
    async fn checkout_test(&mut self, test: &str, shows: &str) -> (String, Value) {
        let new = self.tool("session_new", json!({"test": test})).await;
        let session = new["session"].as_str().unwrap().to_string();
        let run = new["run"].as_str().unwrap().to_string();
        self.tool("app_open", json!({"session": session, "url": page(shows)}))
            .await;
        let tapped = self
            .tool(
                "act_perform",
                json!({"session": session, "intent": "tap", "locator": {"role": "button", "name": "Check out"}}),
            )
            .await;
        assert_eq!(tapped["outcome"], "pass", "{tapped}");
        let seen = self
            .tool(
                "assert_state",
                json!({"session": session, "locator": {"role": "text", "name": "Paid"}, "expect": {"visible": true}}),
            )
            .await;
        self.tool("session_end", json!({"session": session})).await;
        (run, seen)
    }
}

#[tokio::test]
async fn an_agent_runs_the_affected_tests_and_drills_into_a_failures_first_divergence() {
    let Some(options) = browser() else { return };
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::write(d.join(".gitignore"), "timelines/\n").unwrap();
    std::fs::write(d.join("checkout.txt"), "Paid").unwrap();
    git(d, &["init", "-q"]);
    git(d, &["add", "."]);
    git(d, &["commit", "-q", "-m", "pays"]);

    let driver = plumb_build::driver::Driver::new(d).with_adapter(Graph);
    let engine = Wired::new(driver, d.join("timelines"))
        .unwrap()
        .with_browser(Some(options));
    let mut agent = Agent::start(Daemon::new(engine)).await;

    // Every protocol method the agent needs is a tool.
    let tools = agent.request("tools/list", json!({})).await;
    let names: Vec<&str> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for want in ["test_run", "session_new", "timeline_diverge", "handle_read"] {
        assert!(names.contains(&want), "no {want} in {names:?}");
    }

    // The affected tests run, and pass.
    let tested = agent
        .tool("test_run", json!({"selection": "affected"}))
        .await;
    assert_eq!(tested["outcome"], "pass", "{tested}");
    let items = tested["items"].to_string();
    assert!(items.contains("fake:lib-tests"), "{tested}");

    // The test passes at the first commit: that run is the baseline.
    let (passed, seen) = agent.checkout_test("checkout pays", "Paid").await;
    assert_eq!(seen["outcome"], "pass", "{seen}");

    // A commit breaks the checkout, and the same test fails.
    std::fs::write(d.join("checkout.txt"), "Declined").unwrap();
    git(d, &["commit", "-q", "-am", "declines"]);
    let (failed, seen) = agent.checkout_test("checkout pays", "Declined").await;
    assert_eq!(seen["outcome"], "fail", "{seen}");

    // The first divergence is found against the passing run on its own.
    let diverged = agent.tool("timeline_diverge", json!({"run": failed})).await;
    assert_eq!(diverged["outcome"], "diverged", "{diverged}");
    assert_eq!(diverged["baseline"], passed.as_str(), "{diverged}");
    let first = &diverged["first"];
    assert_eq!(first["event"]["run"], failed.as_str(), "{diverged}");
    assert!(
        first["line"].as_str().is_some_and(|l| !l.is_empty()),
        "{diverged}"
    );
    let after = first["frames"]["after"]["seq"]
        .as_u64()
        .expect("a frame after it");

    // The agent drills in from the divergence: the failing run's events up
    // to the frame after it, in a reply cut small, and then each part the
    // reply left out, read as an MCP resource behind its handle.
    let from = first["event"]["seq"].as_u64().unwrap();
    let events = agent
        .tool(
            "timeline_query",
            json!({"run": failed, "from_seq": from, "to_seq": after, "max_bytes": 1024}),
        )
        .await;
    assert!(events["bytes"].as_u64().unwrap() <= 1024, "{events}");
    let handles = events["handles"].as_array().cloned().unwrap_or_default();
    assert!(
        !handles.is_empty(),
        "a 1024-byte reply cut nothing: {events}"
    );
    let mut seqs: Vec<u64> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect();
    let mut pending: Vec<String> = handles.iter().map(|h| h.as_str().unwrap().into()).collect();
    while let Some(h) = pending.pop() {
        let read = agent
            .request(
                "resources/read",
                json!({"uri": format!("{}{h}", plumb_mcp::HANDLE_URI)}),
            )
            .await;
        let text = read["contents"][0]["text"]
            .as_str()
            .expect("a text resource");
        let part: Value = serde_json::from_str(text).unwrap();
        for e in part["value"].as_array().unwrap() {
            seqs.push(e["seq"].as_u64().unwrap());
        }
        for h in part["handles"].as_array().unwrap() {
            pending.push(h.as_str().unwrap().into());
        }
    }
    // Together the parts are every event from the divergence to its frame.
    seqs.sort_unstable();
    seqs.dedup();
    assert_eq!(seqs, (from..=after).collect::<Vec<_>>());
}
