//! `plumb mcp`: the MCP server on stdin and stdout, in front of a daemon.

use std::sync::Arc;

use async_trait::async_trait;
use plumb_protocol::protocol::{Error, ErrorKind, Method};
use serde_json::Value;

use crate::client::{Client, Failure};

/// Forwards each call to the daemon at `url`, on a connection of its own,
/// so calls run side by side as the MCP server sends them.
struct Daemon {
    url: String,
}

#[async_trait]
impl plumb_mcp::Backend for Daemon {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        let result = match Client::connect(&self.url).await {
            Ok(mut client) => client.call(method, params).await,
            Err(e) => Err(e),
        };
        result.map_err(|failure| match failure {
            Failure::Rpc(error) => error,
            Failure::Transport(why) => Error::new(ErrorKind::ToolError, why),
        })
    }
}

/// Serves until stdin ends. Exit code 0, or 3 if stdin or stdout failed.
pub async fn serve(url: String) -> u8 {
    let input = tokio::io::BufReader::new(tokio::io::stdin());
    match plumb_mcp::serve(input, tokio::io::stdout(), Arc::new(Daemon { url })).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("plumb: mcp stopped: {e}");
            3
        }
    }
}
