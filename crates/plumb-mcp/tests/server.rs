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
            Method::HandleRead if params["handle"] == "h:gone" => {
                Err(Error::new(ErrorKind::NotFound, "no handle h:gone"))
            }
            // Stored bytes are never cut: a read without room for them
            // names the read that has it.
            Method::HandleRead if params["handle"] == "h:f.1" => match params["max_bytes"].as_u64()
            {
                Some(n) if n >= 90 => Ok(
                    json!({"value": "iVBORw0K", "media_type": "image/png", "bytes": 90, "handles": []}),
                ),
                _ => Err(
                    Error::new(ErrorKind::InvalidParams, "max_bytes is too small").with_next(vec![
                        NextCall {
                            method: Method::HandleRead,
                            params: Some(json!({"handle": "h:f.1", "max_bytes": 90})),
                            why: Some("the same read with room for the whole of it".into()),
                        },
                    ]),
                ),
            },
            Method::HandleRead if params["handle"] == "h:f.odd" => Ok(
                json!({"value": {"not": "bytes"}, "media_type": "image/png", "bytes": 30, "handles": []}),
            ),
            Method::HandleRead => Ok(json!({"value": [], "bytes": 2, "handles": []})),
            Method::TimelineDiverge => Ok(json!({
                "outcome": "diverged",
                "first": {"frames": {
                    "before": {"run": "r0", "seq": 3, "blob": "sha256:aa", "handle": "h:f.0"},
                    "after": {"run": "r1", "seq": 4, "blob": "sha256:bb", "handle": "h:f.1"},
                }},
            })),
            Method::ClockNow => panic!("the backend failed"),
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
        // A bound on a hung server, so a missing reply fails the test
        // rather than stalling the suite.
        let line =
            tokio::time::timeout(std::time::Duration::from_secs(10), self.output.next_line())
                .await
                .expect("a reply within 10s")
                .unwrap()
                .expect("a reply");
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
async fn initialize_names_the_server_and_what_it_offers() {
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
    assert_eq!(
        result["capabilities"]["prompts"],
        json!({"listChanged": false})
    );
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
async fn a_frame_is_read_as_an_image() {
    let backend = Arc::new(Fake::default());
    let mut peer = Peer::start(backend.clone());
    let uri = format!("{HANDLE_URI}h:f.1");
    let read = peer.request(1, "resources/read", json!({"uri": uri})).await;
    assert_eq!(
        read["result"]["contents"],
        json!([{"uri": uri, "mimeType": "image/png", "blob": "iVBORw0K"}]),
        "{read}"
    );
    // The read the daemon named, with room for the whole image, once.
    assert_eq!(
        backend.calls.lock().unwrap().last().unwrap(),
        &(
            Method::HandleRead,
            json!({"handle": "h:f.1", "max_bytes": 90})
        )
    );
}

#[tokio::test]
async fn a_handle_with_a_media_type_but_no_bytes_reads_as_json() {
    let mut peer = Peer::start(Arc::default());
    let uri = format!("{HANDLE_URI}h:f.odd");
    let read = peer.request(1, "resources/read", json!({"uri": uri})).await;
    let content = &read["result"]["contents"][0];
    assert_eq!(content["mimeType"], "application/json", "{read}");
    assert!(content.get("blob").is_none(), "{read}");
}

#[tokio::test]
async fn an_older_client_is_told_a_frame_is_an_image_not_a_cut() {
    let mut peer = Peer::start(Arc::default());
    peer.request(
        1,
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}}),
    )
    .await;
    let reply = peer
        .request(
            2,
            "tools/call",
            json!({"name": "timeline_diverge", "arguments": {"run": "r1"}}),
        )
        .await;
    let content = reply["result"]["content"].as_array().unwrap();
    let frame = content
        .iter()
        .filter_map(|c| c["text"].as_str())
        .find(|t| t.contains(&format!("{HANDLE_URI}h:f.1")))
        .expect("the frame is named");
    assert!(!frame.contains("Cut to fit"), "{frame}");
    assert!(frame.contains("image/png"), "{frame}");
}

#[tokio::test]
async fn a_divergences_frames_are_linked_as_images() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer
        .request(
            1,
            "tools/call",
            json!({"name": "timeline_diverge", "arguments": {"run": "r1"}}),
        )
        .await;
    let links: Vec<&Value> = reply["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["type"] == "resource_link")
        .collect();
    let uris: Vec<&str> = links.iter().map(|l| l["uri"].as_str().unwrap()).collect();
    assert_eq!(
        uris,
        [format!("{HANDLE_URI}h:f.0"), format!("{HANDLE_URI}h:f.1")],
        "{reply}"
    );
    assert!(
        links.iter().all(|l| l["mimeType"] == "image/png"),
        "{reply}"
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
    let reply = peer.request(1, "sampling/createMessage", json!({})).await;
    assert_eq!(reply["error"]["code"], -32601);
}

/// A host that reads no skill files still gets every skill, as a prompt.
#[tokio::test]
async fn every_skill_is_a_prompt_written_for_mcp() {
    let backend = Arc::new(Fake::default());
    let mut peer = Peer::start(backend.clone());
    let reply = peer.request(1, "prompts/list", json!({})).await;
    let prompts = reply["result"]["prompts"].as_array().unwrap().clone();
    let skills = &plumb_skills::Library::shipped().skills;
    assert!(!skills.is_empty());
    assert_eq!(prompts.len(), skills.len());
    for (i, (prompt, skill)) in prompts.iter().zip(skills).enumerate() {
        assert_eq!(
            prompt,
            &json!({"name": skill.name, "description": skill.description})
        );
        let reply = peer
            .request(i as u64 + 2, "prompts/get", json!({"name": skill.name}))
            .await;
        assert_eq!(
            reply["result"],
            json!({
                "description": skill.description,
                "messages": [{"role": "user", "content": {"type": "text", "text": skill.prompt}}],
            })
        );
    }
    let run_tests = skills.iter().find(|s| s.name == "plumb-run-tests").unwrap();
    assert!(
        run_tests.prompt.contains("test_run"),
        "{}",
        run_tests.prompt
    );
    assert!(!run_tests.prompt.contains("plumb test run"));
    assert_eq!(*backend.calls.lock().unwrap(), vec![], "no daemon is asked");
}

#[tokio::test]
async fn an_unknown_prompt_is_invalid_params_and_lists_those_there_are() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer
        .request(1, "prompts/get", json!({"name": "plumb-no-such"}))
        .await;
    assert_eq!(reply["error"]["code"], -32602);
    let known = reply["error"]["data"]["prompts"].as_array().unwrap();
    assert!(known.contains(&json!("plumb-run-tests")), "{reply}");
    let reply = peer.request(2, "prompts/get", json!({})).await;
    assert_eq!(reply["error"]["code"], -32602);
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

#[tokio::test]
async fn an_older_protocol_version_gets_only_what_it_knows() {
    let mut peer = Peer::start(Arc::default());
    peer.request(
        1,
        "initialize",
        json!({"protocolVersion": "2024-11-05", "capabilities": {}}),
    )
    .await;
    let listed = peer.request(2, "tools/list", json!({})).await;
    let tool = &listed["result"]["tools"][0];
    assert!(tool.get("outputSchema").is_none(), "{tool}");
    assert!(tool.get("title").is_none(), "{tool}");

    let reply = peer
        .request(
            3,
            "tools/call",
            json!({"name": "test_run", "arguments": {"selection": "all"}}),
        )
        .await;
    let result = &reply["result"];
    assert!(result.get("structuredContent").is_none(), "{result}");
    let content = result["content"].as_array().unwrap();
    assert!(content.iter().all(|c| c["type"] == "text"), "{result}");
    let said: String = content
        .iter()
        .map(|c| c["text"].as_str().unwrap())
        .collect();
    assert!(
        said.contains(&format!("{HANDLE_URI}h:items.r2.1")),
        "{said}"
    );
}

#[tokio::test]
async fn an_unknown_handle_is_a_resource_not_found() {
    let mut peer = Peer::start(Arc::default());
    let uri = format!("{HANDLE_URI}h:gone");
    let reply = peer.request(1, "resources/read", json!({"uri": uri})).await;
    assert_eq!(reply["error"]["code"], -32002, "{reply}");
    assert_eq!(reply["error"]["data"]["kind"], "not_found");
}

#[tokio::test]
async fn a_backend_that_fails_still_answers_the_call() {
    let mut peer = Peer::start(Arc::default());
    let reply = peer
        .request(
            1,
            "tools/call",
            json!({"name": "clock_now", "arguments": {"session": "s1"}}),
        )
        .await;
    assert_eq!(reply["error"]["code"], -32603, "{reply}");
}

#[tokio::test]
async fn an_id_already_in_flight_is_refused_and_the_first_call_still_answers() {
    let hold = Arc::new(Notify::new());
    let backend = Arc::new(Fake {
        hold: Some(hold.clone()),
        ..Fake::default()
    });
    let mut peer = Peer::start(backend);
    let long = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "test_run", "arguments": {"selection": "all"}}});
    peer.send(long.clone()).await;
    peer.send(long).await;
    let refused = peer.reply().await;
    assert_eq!(refused["id"], 1);
    assert_eq!(refused["error"]["code"], -32600, "{refused}");
    hold.notify_one();
    let answered = peer.reply().await;
    assert_eq!(answered["result"]["isError"], false, "{answered}");
}

#[tokio::test]
async fn a_request_with_a_bad_method_is_answered_under_its_id() {
    let mut peer = Peer::start(Arc::default());
    peer.send(json!({"jsonrpc": "2.0", "id": 9, "method": 4}))
        .await;
    let reply = peer.reply().await;
    assert_eq!(reply["id"], 9);
    assert_eq!(reply["error"]["code"], -32600);
}
