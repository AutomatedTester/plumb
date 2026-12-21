//! The MCP server over a pipe: it forwards each tool call as one protocol
//! call and never shapes, cuts or enforces anything itself.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use plumb_mcp::{serve, Backend, HANDLE_URI};
use plumb_protocol::protocol::{Error, ErrorKind, Method, NextCall};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines},
    sync::Notify,
};

/// Records each call and answers from a script.
#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<(Method, Value)>>,
    /// While set, test.run waits for it.
    hold: Option<Arc<Notify>>,
}

#[async_trait]
impl Backend for Fake {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        self.calls.lock().unwrap().push((method, params.clone()));
        match method {
            Method::SessionNew => Ok(json!({"session": "s1", "run": "r1"})),
            Method::TestRun => {
                if let Some(hold) = &self.hold {
                    hold.notified().await;
                }
                Ok(
                    json!({"outcome": "pass", "run": "r2", "items": [], "bytes": 40, "handles": ["h:items.r2.1"]}),
                )
            }
            Method::HandleRead => Ok(json!({"value": [], "bytes": 2, "handles": []})),
            Method::SessionFork => Err(Error::new(
                ErrorKind::CapabilityDenied,
                "session s1 was not granted fork",
            )
            .with_next(vec![NextCall {
                method: Method::SessionNew,
                params: Some(json!({"capabilities": ["fork"]})),
                why: Some("start a session that may fork".into()),
            }])),
            _ => Err(Error::new(ErrorKind::NotImplemented, "not in this fake")),
        }
    }
}

struct Peer {
    input: DuplexStream,
    output: Lines<BufReader<DuplexStream>>,
}

impl Peer {
    fn start(backend: Arc<Fake>) -> Peer {
        let (input, server_in) = tokio::io::duplex(1 << 16);
        let (server_out, output) = tokio::io::duplex(1 << 16);
        tokio::spawn(serve(BufReader::new(server_in), server_out, backend));
        Peer {
            input,
            output: BufReader::new(output).lines(),
        }
    }

    async fn send(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.input.write_all(line.as_bytes()).await.unwrap();
    }

    async fn reply(&mut self) -> Value {
        let line = self.output.next_line().await.unwrap().expect("a reply");
        serde_json::from_str(&line).unwrap()
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        let reply = self.reply().await;
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }
}

#[tokio::test]
async fn initialize_names_the_server_and_offers_tools_and_resources() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer
        .request(
            1,
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}),
        )
        .await;
    let result = &reply["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "plumb");
    assert!(result["capabilities"]["tools"].is_object());
    assert!(result["capabilities"]["resources"].is_object());
}

#[tokio::test]
async fn an_unknown_protocol_version_gets_the_latest_one() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer
        .request(
            1,
            "initialize",
            json!({"protocolVersion": "1999-01-01", "capabilities": {}}),
        )
        .await;
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
}

#[tokio::test]
async fn notifications_get_no_reply_and_ping_gets_an_empty_one() {
    let mut peer = Peer::start(Arc::default());
    peer.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .await;
    let reply = peer.request(2, "ping", json!({})).await;
    assert_eq!(reply["result"], json!({}));
}

#[tokio::test]
async fn tools_list_has_a_tool_for_every_method() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer.request(1, "tools/list", json!({})).await;
    let tools = reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), Method::ALL.len());
    assert!(tools.iter().any(|t| t["name"] == "session_new"));
}

#[tokio::test]
async fn a_tool_call_is_one_protocol_call_and_its_result_comes_back_as_is() {
    let backend = Arc::new(Fake::default());
    let mut peer = Peer::start(backend.clone());
    let reply = peer
        .request(
            3,
            "tools/call",
            json!({"name": "session_new", "arguments": {"capabilities": ["record"]}}),
        )
        .await;
    let result = &reply["result"];
    assert_eq!(result["isError"], false);
    assert_eq!(
        result["structuredContent"],
        json!({"session": "s1", "run": "r1"})
    );
    let text = result["content"][0]["text"].as_str().unwrap();
    assert_eq!(result["content"][0]["type"], "text");
    assert_eq!(
        serde_json::from_str::<Value>(text).unwrap(),
        json!({"session": "s1", "run": "r1"})
    );
    assert_eq!(
        *backend.calls.lock().unwrap(),
        vec![(Method::SessionNew, json!({"capabilities": ["record"]}))]
    );
}

#[tokio::test]
async fn a_call_with_no_arguments_sends_an_empty_object() {
    let backend = Arc::new(Fake::default());
    let mut peer = Peer::start(backend.clone());
    peer.request(1, "tools/call", json!({"name": "session_new"}))
        .await;
    assert_eq!(
        *backend.calls.lock().unwrap(),
        vec![(Method::SessionNew, json!({}))]
    );
}

#[tokio::test]
async fn a_protocol_error_is_a_tool_error_carrying_the_whole_error() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer
        .request(
            4,
            "tools/call",
            json!({"name": "session_fork", "arguments": {"run": "r1", "seq": 3}}),
        )
        .await;
    let result = &reply["result"];
    assert_eq!(result["isError"], true);
    assert!(result.get("structuredContent").is_none(), "{result}");
    let error: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(error["data"]["kind"], "capability_denied");
    assert_eq!(
        error["data"]["next"][0]["why"],
        "start a session that may fork"
    );
}

#[tokio::test]
async fn an_unknown_tool_is_a_protocol_error() {
    let backend = Arc::new(Fake::default());
    let mut peer = Peer::start(backend.clone());
    let reply = peer
        .request(
            5,
            "tools/call",
            json!({"name": "session_open", "arguments": {}}),
        )
        .await;
    assert_eq!(reply["error"]["code"], -32602);
    assert!(backend.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn what_a_reply_cut_is_linked_as_a_resource_and_read_through_handle_read() {
    let backend = Arc::new(Fake::default());
    let mut peer = Peer::start(backend.clone());
    let reply = peer
        .request(
            6,
            "tools/call",
            json!({"name": "test_run", "arguments": {"selection": "all"}}),
        )
        .await;
    let uri = format!("{HANDLE_URI}h:items.r2.1");
    let link = reply["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == "resource_link")
        .expect("a resource link");
    assert_eq!(link["uri"], uri);

    let read = peer.request(7, "resources/read", json!({"uri": uri})).await;
    let content = &read["result"]["contents"][0];
    assert_eq!(content["uri"], uri);
    assert_eq!(content["mimeType"], "application/json");
    assert_eq!(
        serde_json::from_str::<Value>(content["text"].as_str().unwrap()).unwrap(),
        json!({"value": [], "bytes": 2, "handles": []})
    );
    assert_eq!(
        backend.calls.lock().unwrap()[1],
        (Method::HandleRead, json!({"handle": "h:items.r2.1"}))
    );
}

#[tokio::test]
async fn handles_are_offered_as_a_resource_template() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer.request(1, "resources/templates/list", json!({})).await;
    assert_eq!(
        reply["result"]["resourceTemplates"][0]["uriTemplate"],
        format!("{HANDLE_URI}{{handle}}")
    );
    let reply = peer.request(2, "resources/list", json!({})).await;
    assert_eq!(reply["result"]["resources"], json!([]));
}

#[tokio::test]
async fn a_resource_that_is_not_a_handle_is_an_error() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer
        .request(1, "resources/read", json!({"uri": "file:///etc/passwd"}))
        .await;
    assert_eq!(reply["error"]["code"], -32602);
}

#[tokio::test]
async fn an_unknown_method_is_method_not_found() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer.request(1, "prompts/list", json!({})).await;
    assert_eq!(reply["error"]["code"], -32601);
}

#[tokio::test]
async fn a_long_call_does_not_hold_up_the_next() {
    let hold = Arc::new(Notify::new());
    let backend = Arc::new(Fake {
        hold: Some(hold.clone()),
        ..Fake::default()
    });
    let mut peer = Peer::start(backend);
    peer.send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": "test_run", "arguments": {"selection": "all"}}}))
        .await;
    let quick = peer.request(2, "ping", json!({})).await;
    assert_eq!(quick["result"], json!({}));
    hold.notify_one();
    assert_eq!(peer.reply().await["id"], 1);
}

#[tokio::test]
async fn a_cancelled_call_gets_no_reply() {
    let hold = Arc::new(Notify::new());
    let backend = Arc::new(Fake {
        hold: Some(hold.clone()),
        ..Fake::default()
    });
    let mut peer = Peer::start(backend);
    peer.send(
        json!({"jsonrpc": "2.0", "id": "long", "method": "tools/call",
                     "params": {"name": "test_run", "arguments": {"selection": "all"}}}),
    )
    .await;
    peer.send(
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                     "params": {"requestId": "long"}}),
    )
    .await;
    // The ping is read after the cancellation, so its reply is the next line
    // only if the cancelled call never answers.
    let _ = peer.request(2, "ping", json!({})).await;
    hold.notify_one();
    let _ = peer.request(3, "ping", json!({})).await;
}

#[tokio::test]
async fn a_line_that_is_not_json_is_a_parse_error() {
    let mut peer = Peer::start(Arc::default());
    peer.input.write_all(b"not json\n").await.unwrap();
    let reply = peer.reply().await;
    assert_eq!(reply["error"]["code"], -32700);
    assert_eq!(reply["id"], Value::Null);
}
