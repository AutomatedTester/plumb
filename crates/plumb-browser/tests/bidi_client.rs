//! The BiDi client against a scripted fake remote end.

use std::future::Future;

use futures_util::{SinkExt, StreamExt};
use plumb_browser::bidi::{BidiClient, BidiError, BidiEvent};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

/// The remote end of one connection, driven by a test script.
struct Peer(WebSocketStream<TcpStream>);

impl Peer {
    async fn recv(&mut self) -> Value {
        loop {
            match self.0.next().await.expect("client hung up").unwrap() {
                Message::Text(t) => return serde_json::from_str(&t).unwrap(),
                Message::Close(_) => panic!("client closed"),
                _ => continue,
            }
        }
    }
    async fn send(&mut self, v: Value) {
        self.0
            .send(Message::Text(v.to_string().into()))
            .await
            .unwrap();
    }
}

/// Starts a fake remote end that runs `script` on the first connection and
/// returns its URL.
async fn fake<F, Fut>(script: F) -> String
where
    F: FnOnce(Peer) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        script(Peer(ws)).await;
    });
    format!("ws://{addr}/session")
}

#[tokio::test]
async fn a_command_returns_its_result() {
    let url = fake(|mut p| async move {
        let cmd = p.recv().await;
        assert_eq!(cmd["method"], "browsingContext.getTree");
        assert_eq!(cmd["params"], json!({"maxDepth": 0}));
        p.send(json!({"type": "success", "id": cmd["id"], "result": {"contexts": []}}))
            .await;
        p.recv().await;
    })
    .await;
    let client = BidiClient::connect(&url).await.unwrap();
    let result = client
        .command("browsingContext.getTree", json!({"maxDepth": 0}))
        .await
        .unwrap();
    assert_eq!(result, json!({"contexts": []}));
}

#[tokio::test]
async fn replies_are_matched_to_commands_by_id_in_any_order() {
    let url = fake(|mut p| async move {
        let first = p.recv().await;
        let second = p.recv().await;
        assert_ne!(first["id"], second["id"]);
        for cmd in [second, first] {
            p.send(json!({"type": "success", "id": cmd["id"], "result": {"echo": cmd["method"]}}))
                .await;
        }
        p.recv().await;
    })
    .await;
    let client = BidiClient::connect(&url).await.unwrap();
    let (a, b) = tokio::join!(
        client.command("a.one", json!({})),
        client.command("b.two", json!({}))
    );
    assert_eq!(a.unwrap(), json!({"echo": "a.one"}));
    assert_eq!(b.unwrap(), json!({"echo": "b.two"}));
}

#[tokio::test]
async fn an_error_reply_names_the_command_and_the_bidi_error() {
    let url = fake(|mut p| async move {
        let cmd = p.recv().await;
        p.send(json!({
            "type": "error", "id": cmd["id"],
            "error": "no such frame", "message": "Context abc not found"
        }))
        .await;
        p.recv().await;
    })
    .await;
    let client = BidiClient::connect(&url).await.unwrap();
    let err = client
        .command("browsingContext.navigate", json!({"context": "abc"}))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        BidiError::Command {
            method: "browsingContext.navigate".into(),
            error: "no such frame".into(),
            message: "Context abc not found".into(),
        }
    );
}

#[tokio::test]
async fn events_reach_every_subscriber() {
    let url = fake(|mut p| async move {
        let cmd = p.recv().await;
        p.send(json!({"type": "event", "method": "log.entryAdded", "params": {"text": "hi"}}))
            .await;
        p.send(json!({"type": "success", "id": cmd["id"], "result": {}}))
            .await;
        p.recv().await;
    })
    .await;
    let client = BidiClient::connect(&url).await.unwrap();
    let mut one = client.events();
    let mut two = client.events();
    client
        .command("session.subscribe", json!({"events": ["log"]}))
        .await
        .unwrap();
    let expected = BidiEvent {
        method: "log.entryAdded".into(),
        params: json!({"text": "hi"}),
    };
    assert_eq!(one.recv().await.unwrap(), expected);
    assert_eq!(two.recv().await.unwrap(), expected);
}

#[tokio::test]
async fn a_pending_command_fails_when_the_connection_drops() {
    let url = fake(|mut p| async move {
        p.recv().await;
        drop(p);
    })
    .await;
    let client = BidiClient::connect(&url).await.unwrap();
    let err = client.command("session.status", json!({})).await;
    assert_eq!(err, Err(BidiError::Closed));
    let after = client.command("session.status", json!({})).await;
    assert_eq!(after, Err(BidiError::Closed));
}

#[tokio::test]
async fn connecting_to_nothing_is_a_transport_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let err = BidiClient::connect(&format!("ws://{addr}/session"))
        .await
        .unwrap_err();
    assert!(matches!(err, BidiError::Transport(_)), "{err:?}");
}

#[tokio::test]
async fn bidi_errors_become_tool_errors_not_verdicts() {
    let e: plumb_protocol::tool::ToolError = BidiError::Closed.into();
    assert_eq!(
        e,
        plumb_protocol::tool::ToolError::Internal("the BiDi connection closed".into())
    );
}
