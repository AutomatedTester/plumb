//! The live view over HTTP.

use std::path::PathBuf;

use tokio::net::TcpListener;

/// Serves the live view until the listener fails.
pub async fn serve(
    _listener: TcpListener,
    _timelines: PathBuf,
    _assets: PathBuf,
) -> std::io::Result<()> {
    Ok(())
}
