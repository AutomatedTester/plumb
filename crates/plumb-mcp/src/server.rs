//! The stdio transport and the MCP methods.

use std::sync::Arc;

use async_trait::async_trait;
use plumb_protocol::protocol::{Error, Method};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncWrite};

/// Where the URI of a handle's resource starts: `plumb://handle/<handle>`.
pub const HANDLE_URI: &str = "plumb://handle/";

/// Answers protocol calls, normally by forwarding them to a daemon.
#[async_trait]
pub trait Backend: Send + Sync + 'static {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error>;
}

/// Serves MCP on `input` and `output` until `input` ends.
pub async fn serve<R, W>(_input: R, _output: W, _backend: Arc<dyn Backend>) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    Ok(())
}
