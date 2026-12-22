//! The stdio transport and the MCP methods.
//!
//! Messages are JSON-RPC 2.0, one per line. Each request runs on its own
//! task, so a long `test_run` does not hold up a `tree_get`; replies go out
//! in the order they finish. `notifications/cancelled` stops a call, and
//! the end of the input stops every call still running.

use std::{
    collections::HashMap,
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::FutureExt;
use plumb_protocol::protocol::{Error, ErrorKind, Method};
use plumb_skills::Library;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt},
    sync::mpsc,
    task::{AbortHandle, JoinSet},
};

use crate::schema;

/// Where the URI of a handle's resource starts: `plumb://handle/<handle>`.
pub const HANDLE_URI: &str = "plumb://handle/";

/// MCP protocol versions this server speaks, newest first. A client asking
/// for another gets the newest.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The first version with tool titles, output schemas, structured content
/// and resource links. Versions are dates, so they compare as strings.
const STRUCTURED: &str = "2025-06-18";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
/// MCP's code for a resource that does not exist.
const RESOURCE_NOT_FOUND: i64 = -32002;

const INSTRUCTIONS: &str = "Each tool is one Plumb protocol method (spec/agents.md). \
Start with session_new, drive the app with app_open, tree_get and act_perform, check with \
assert_state, and end with session_end. A failed call returns Plumb's error: its kind, and the \
next calls that would work, each with why. A reply cut to fit max_bytes lists handles; read \
each as the resource plumb://handle/<handle>, or with handle_read. A divergence's frames are \
resources too, read as images. Each prompt is a skill: how to do one job with these tools.";

/// Answers protocol calls, normally by forwarding them to a daemon.
#[async_trait]
pub trait Backend: Send + Sync + 'static {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error>;
}

/// A JSON-RPC error of the MCP layer (not one of Plumb's protocol errors,
/// which are tool results).
struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }
}

type Running = Arc<Mutex<HashMap<String, AbortHandle>>>;

/// Serves MCP on `input` and `output` until `input` ends. Calls still
/// running then are stopped: nobody is left to read their replies.
pub async fn serve<R, W>(input: R, output: W, backend: Arc<dyn Backend>) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let (replies, mut outbox) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(mut line) = outbox.recv().await {
            line.push('\n');
            output.write_all(line.as_bytes()).await?;
            output.flush().await?;
        }
        Ok::<_, std::io::Error>(())
    });

    let running: Running = Arc::default();
    // The version initialize agreed; until then, the newest.
    let mut version: &'static str = VERSIONS[0];
    let mut calls = JoinSet::new();
    let mut lines = input.lines();
    let read = loop {
        let line = tokio::select! {
            line = lines.next_line() => line,
            Some(_) = calls.join_next(), if !calls.is_empty() => continue,
        };
        let line = match line {
            Ok(Some(line)) => line,
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        };
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let error = RpcError::new(PARSE_ERROR, format!("not JSON: {e}"));
                let _ = replies.send(error_reply(Value::Null, error));
                continue;
            }
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        match (method, id) {
            (Some(method), None) => notification(method, &message, &running),
            (Some(method), Some(id)) => {
                let key = id.to_string();
                if running
                    .lock()
                    .expect("running calls lock")
                    .contains_key(&key)
                {
                    let error =
                        RpcError::new(INVALID_REQUEST, format!("request {key} is still running"));
                    let _ = replies.send(error_reply(id, error));
                    continue;
                }
                let params = message.get("params").cloned().unwrap_or(json!({}));
                if method == "initialize" {
                    version = agreed(&params);
                }
                let structured = version >= STRUCTURED;
                let method = method.to_string();
                let backend = backend.clone();
                let replies = replies.clone();
                let done = running.clone();
                let done_key = key.clone();
                // Held until the call is listed, so a call that finishes at
                // once still finds itself there to remove.
                let mut listed = running.lock().expect("running calls lock");
                let handle = calls.spawn(async move {
                    let answer =
                        AssertUnwindSafe(request(&method, params, structured, backend.as_ref()))
                            .catch_unwind()
                            .await
                            .unwrap_or_else(|_| {
                                Err(RpcError::new(
                                    INTERNAL_ERROR,
                                    format!("plumb failed while answering {method}"),
                                ))
                            });
                    let reply = match answer {
                        Ok(result) => {
                            json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
                        }
                        Err(error) => error_reply(id, error),
                    };
                    // A call cancelled after it finished still answers once.
                    done.lock().expect("running calls lock").remove(&done_key);
                    let _ = replies.send(reply);
                });
                listed.insert(key, handle);
            }
            // A reply to a request this server never sends.
            (None, Some(_)) if message.get("method").is_none() => {}
            (_, id) => {
                let error = RpcError::new(INVALID_REQUEST, "not a JSON-RPC request");
                let _ = replies.send(error_reply(id.unwrap_or(Value::Null), error));
            }
        }
    };
    calls.shutdown().await;
    drop(replies);
    let written = writer.await.unwrap_or(Ok(()));
    read.and(written)
}

fn notification(method: &str, message: &Value, running: &Running) {
    if method == "notifications/cancelled" {
        if let Some(id) = message.pointer("/params/requestId") {
            if let Some(call) = running
                .lock()
                .expect("running calls lock")
                .remove(&id.to_string())
            {
                call.abort();
            }
        }
    }
    // Every other notification (initialized, progress, roots) needs nothing.
}

fn error_reply(id: Value, error: RpcError) -> String {
    let mut body = json!({"code": error.code, "message": error.message});
    if let Some(data) = error.data {
        body["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": body}).to_string()
}

/// Answers one request. `structured`: the agreed version has output
/// schemas, structured content and resource links.
async fn request(
    method: &str,
    params: Value,
    structured: bool,
    backend: &dyn Backend,
) -> Result<Value, RpcError> {
    match method {
        "initialize" => Ok(initialize(&params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools(structured)})),
        "tools/call" => tools_call(params, structured, backend).await,
        "prompts/list" => Ok(prompts_list()),
        "prompts/get" => prompts_get(&params),
        "resources/list" => Ok(json!({"resources": []})),
        "resources/templates/list" => Ok(json!({"resourceTemplates": [{
            "uriTemplate": format!("{HANDLE_URI}{{handle}}"),
            "name": "handle",
            "title": "A part a bounded reply cut",
            "description": "What a reply cut to fit max_bytes left out, by the handle it listed \
                            (read through handle.read), as JSON; or a divergence's frame, as \
                            an image. It lasts as long as its run; a tree's only while the \
                            tree keeps that version.",
        }]})),
        "resources/read" => resources_read(params, backend).await,
        other => Err(RpcError::new(
            METHOD_NOT_FOUND,
            format!("no MCP method named {other:?}"),
        )),
    }
}

/// The version a client's initialize asks for, if this server speaks it,
/// else the newest.
fn agreed(params: &Value) -> &'static str {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    VERSIONS
        .into_iter()
        .find(|v| Some(*v) == asked)
        .unwrap_or(VERSIONS[0])
}

fn initialize(params: &Value) -> Value {
    let version = agreed(params);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {"listChanged": false}, "resources": {}, "prompts": {"listChanged": false}},
        "serverInfo": {"name": "plumb", "title": "Plumb", "version": env!("CARGO_PKG_VERSION")},
        "instructions": INSTRUCTIONS,
    })
}

/// Every tool, without what versions before [`STRUCTURED`] lack.
fn tools(structured: bool) -> Vec<Value> {
    let mut tools = schema::tools();
    if !structured {
        for tool in &mut tools {
            if let Value::Object(tool) = tool {
                tool.remove("title");
                tool.remove("outputSchema");
            }
        }
    }
    tools
}

async fn tools_call(
    params: Value,
    structured: bool,
    backend: &dyn Backend,
) -> Result<Value, RpcError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "tools/call needs a tool name"))?;
    let method = Method::from_mcp_tool(name).ok_or_else(|| {
        RpcError::new(INVALID_PARAMS, format!("no tool named {name:?}")).with_data(json!({
            "tools": Method::ALL.iter().map(|m| m.mcp_tool()).collect::<Vec<_>>()
        }))
    })?;
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
    Ok(match backend.call(method, arguments).await {
        Ok(result) if structured => {
            let mut content = vec![json!({"type": "text", "text": result.to_string()})];
            content.extend(handle_links(&result));
            json!({"content": content, "structuredContent": result, "isError": false})
        }
        Ok(result) => {
            // No resource links before 2025-06-18: name each handle's
            // resource in text instead.
            let mut content = vec![json!({"type": "text", "text": result.to_string()})];
            content.extend(handle_links(&result).into_iter().map(|link| {
                json!({"type": "text", "text": format!(
                    "{} Read it as the resource {} ({}).",
                    link["description"].as_str().unwrap_or_default(),
                    link["uri"].as_str().unwrap_or_default(),
                    link["mimeType"].as_str().unwrap_or_default(),
                )})
            }));
            json!({"content": content, "isError": false})
        }
        Err(error) => {
            let text = serde_json::to_string(&error).expect("errors always serialize");
            json!({"content": [{"type": "text", "text": text}], "isError": true})
        }
    })
}

/// A resource link for each handle a cut reply lists, and for each frame
/// of a divergence that has one.
fn handle_links(result: &Value) -> Vec<Value> {
    let cut = result
        .get("handles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|handle| {
            json!({
                "type": "resource_link",
                "uri": format!("{HANDLE_URI}{handle}"),
                "name": handle,
                "description": "A part this reply cut to fit max_bytes.",
                "mimeType": "application/json",
            })
        });
    let frames = FRAMES.into_iter().filter_map(|(which, description)| {
        let handle = result["first"]["frames"][which]["handle"].as_str()?;
        Some(json!({
            "type": "resource_link",
            "uri": format!("{HANDLE_URI}{handle}"),
            "name": handle,
            "description": description,
            "mimeType": FRAME_MEDIA_TYPE,
        }))
    });
    cut.chain(frames).collect()
}

/// A divergence's frames (`DivergenceFrames`), each with what it shows.
const FRAMES: [(&str, &str); 4] = [
    ("before", "The page just before the first difference."),
    ("after", "The page just after the first difference."),
    (
        "baseline_before",
        "The baseline's page just before the first difference.",
    ),
    (
        "baseline_after",
        "The baseline's page just after the first difference.",
    ),
];

/// What a frame's handle reads, as `spec/agents.md` says.
const FRAME_MEDIA_TYPE: &str = "image/png";

/// Every skill Plumb ships, as a prompt (`spec/skills.md`).
fn prompts_list() -> Value {
    let prompts: Vec<Value> = Library::shipped()
        .skills
        .iter()
        .map(|skill| json!({"name": skill.name, "description": skill.description}))
        .collect();
    json!({ "prompts": prompts })
}

fn prompts_get(params: &Value) -> Result<Value, RpcError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "prompts/get needs a prompt name"))?;
    let skills = &Library::shipped().skills;
    let skill = skills.iter().find(|s| s.name == name).ok_or_else(|| {
        RpcError::new(INVALID_PARAMS, format!("no prompt named {name:?}")).with_data(json!({
            "prompts": skills.iter().map(|s| &s.name).collect::<Vec<_>>()
        }))
    })?;
    Ok(json!({
        "description": skill.description,
        "messages": [{"role": "user", "content": {"type": "text", "text": skill.prompt}}],
    }))
}

async fn resources_read(params: Value, backend: &dyn Backend) -> Result<Value, RpcError> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "resources/read needs a uri"))?;
    let handle = uri.strip_prefix(HANDLE_URI).ok_or_else(|| {
        RpcError::new(
            INVALID_PARAMS,
            format!("{uri:?} is not a Plumb resource; resources are {HANDLE_URI}<handle>"),
        )
    })?;
    let mut read = backend
        .call(Method::HandleRead, json!({"handle": handle}))
        .await;
    // Stored bytes, such as a frame's image, are never cut: when the
    // default budget has no room for them, the daemon names the same read
    // with room for the whole of it. A resource is read whole, so take it.
    if let Some(params) = read.as_ref().err().and_then(|e| room_for(e, handle)) {
        read = backend.call(Method::HandleRead, params).await;
    }
    match read {
        // Stored bytes come as base64 with their media type; anything
        // else is JSON.
        Ok(part) => Ok(
            json!({"contents": [match (part["media_type"].as_str(), part["value"].as_str()) {
                (Some(media_type), Some(base64)) => json!({
                    "uri": uri,
                    "mimeType": media_type,
                    "blob": base64,
                }),
                _ => json!({
                    "uri": uri,
                    "mimeType": "application/json",
                    "text": part.to_string(),
                }),
            }]}),
        ),
        Err(error) => Err(RpcError {
            code: match error.data.kind {
                ErrorKind::NotFound => RESOURCE_NOT_FOUND,
                _ => error.code,
            },
            message: error.message,
            data: Some(serde_json::to_value(&error.data).expect("errors always serialize")),
        }),
    }
}

/// The params of the read an `invalid_params` error names for the same
/// handle with a larger `max_bytes`, if it names one.
fn room_for(error: &Error, handle: &str) -> Option<Value> {
    if error.data.kind != ErrorKind::InvalidParams {
        return None;
    }
    error.data.next.iter().find_map(|next| {
        let params = next.params.as_ref()?;
        (next.method == Method::HandleRead
            && params["handle"] == handle
            && params["max_bytes"].is_u64())
        .then(|| params.clone())
    })
}

impl RpcError {
    fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}
