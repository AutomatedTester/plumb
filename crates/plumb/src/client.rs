//! A minimal protocol client: one WebSocket, one call at a time.

use futures_util::{SinkExt, StreamExt};
use plumb_protocol::protocol::{Error, ErrorKind, Method, Response, JSONRPC};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::{tungstenite::Message, MaybeTlsStream, WebSocketStream};

/// Why a call produced no result.
#[derive(Debug)]
pub enum Failure {
    /// The daemon could not be reached or the connection broke.
    Transport(String),
    /// The daemon answered with an error.
    Rpc(Error),
}

impl Failure {
    /// The process exit code: 2 when the request itself was wrong, 3 when
    /// Plumb failed (a tool error, never a pass or a fail).
    pub fn exit_code(&self) -> u8 {
        match self {
            Failure::Transport(_) => 3,
            Failure::Rpc(e) => match e.data.kind {
                ErrorKind::ToolError | ErrorKind::NotImplemented | ErrorKind::NotIdle => 3,
                ErrorKind::ParseError
                | ErrorKind::InvalidRequest
                | ErrorKind::MethodNotFound
                | ErrorKind::InvalidParams
                | ErrorKind::NotFound
                | ErrorKind::Ambiguous
                | ErrorKind::NotActionable
                | ErrorKind::CapabilityDenied => 2,
            },
        }
    }

    /// What to print on stderr: the message, then each valid next call.
    pub fn report(&self) -> String {
        match self {
            Failure::Transport(e) => format!("plumb: {e}"),
            Failure::Rpc(e) => {
                let mut text = format!("plumb: {}", e.message);
                for next in &e.data.next {
                    text.push_str(&format!("\n  next: {}", next.method.as_str()));
                    if let Some(p) = &next.params {
                        text.push_str(&format!(" {p}"));
                    }
                }
                text
            }
        }
    }
}

pub struct Client {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
}

impl Client {
    pub async fn connect(url: &str) -> Result<Client, Failure> {
        let (socket, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|e| Failure::Transport(format!("cannot reach the daemon at {url}: {e}")))?;
        Ok(Client { socket, next_id: 1 })
    }

    pub async fn call(&mut self, method: Method, params: Value) -> Result<Value, Failure> {
        let id = self.next_id;
        self.next_id += 1;
        let request =
            json!({"jsonrpc": JSONRPC, "id": id, "method": method.as_str(), "params": params});
        let lost = |e: &dyn std::fmt::Display| Failure::Transport(format!("lost the daemon: {e}"));
        self.socket
            .send(Message::Text(request.to_string().into()))
            .await
            .map_err(|e| lost(&e))?;
        loop {
            let message = match self.socket.next().await {
                Some(Ok(m)) => m,
                Some(Err(e)) => return Err(lost(&e)),
                None => return Err(lost(&"connection closed")),
            };
            let Message::Text(text) = message else {
                continue;
            };
            let reply: Response = serde_json::from_str(&text)
                .map_err(|e| Failure::Transport(format!("daemon sent an unreadable reply: {e}")))?;
            return match reply {
                Response::Ok(ok) if ok.id == id => Ok(ok.result),
                Response::Err(err) if err.id.is_none() || err.id == Some(id) => {
                    Err(Failure::Rpc(err.error))
                }
                // A reply to some other call: not ours, keep reading.
                _ => continue,
            };
        }
    }
}
