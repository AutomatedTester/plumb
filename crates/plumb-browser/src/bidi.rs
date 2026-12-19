//! A WebDriver BiDi client over WebSocket.
//!
//! [`BidiClient`] sends commands, matches each reply to its command by id
//! (replies may arrive in any order), and fans events out to every
//! subscriber. It knows nothing about Chromium: any BiDi remote end works.

use plumb_protocol::tool::ToolError;
use serde_json::Value;
use tokio::sync::broadcast;

/// An event the remote end sent, such as `log.entryAdded`.
#[derive(Debug, Clone, PartialEq)]
pub struct BidiEvent {
    pub method: String,
    pub params: Value,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BidiError {
    /// The socket could not be opened, or failed while in use.
    #[error("BiDi transport failed: {0}")]
    Transport(String),
    /// The remote end answered the command with an error.
    #[error("BiDi command {method} failed with {error}: {message}")]
    Command {
        method: String,
        error: String,
        message: String,
    },
    /// The connection closed before the reply arrived.
    #[error("the BiDi connection closed")]
    Closed,
    /// The remote end sent something that is not BiDi.
    #[error("unexpected BiDi message: {0}")]
    Protocol(String),
}

impl From<BidiError> for ToolError {
    fn from(e: BidiError) -> Self {
        ToolError::Internal(e.to_string())
    }
}

/// One BiDi connection.
#[derive(Debug)]
pub struct BidiClient {
    _private: (),
}

impl BidiClient {
    /// Opens a WebSocket to a BiDi remote end, such as
    /// `ws://127.0.0.1:9515/session`.
    pub async fn connect(_url: &str) -> Result<Self, BidiError> {
        Err(BidiError::Transport("not implemented".into()))
    }

    /// Sends a command and waits for its reply's `result`.
    pub async fn command(&self, _method: &str, _params: Value) -> Result<Value, BidiError> {
        Err(BidiError::Closed)
    }

    /// Every event sent after this call.
    pub fn events(&self) -> broadcast::Receiver<BidiEvent> {
        broadcast::channel(1).1
    }
}
