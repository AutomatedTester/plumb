//! Starting a service and waiting until it is ready, then stopping it. A
//! service is ready when its `ready` path answers `GET` with 2xx or,
//! without one, when its port accepts connections (`spec/services.md`). Its
//! output is kept, so a service that fails to start says why.

use std::collections::{BTreeMap, VecDeque};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use plumb_protocol::tool::{ToolError, ToolResult};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Instant};

use crate::plan::Planned;

/// How long a service has to become ready.
pub const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// How many of its last output lines a service keeps.
const KEEP_LINES: usize = 100;
/// How often readiness is checked while a service starts.
const READY_EVERY: Duration = Duration::from_millis(25);

/// A started service.
#[derive(Debug)]
pub struct Running {
    pub name: String,
    pub port: u16,
    child: Child,
    output: Arc<Mutex<VecDeque<String>>>,
}

impl Running {
    /// The process id, while it runs.
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// The last lines it wrote, stdout and stderr together.
    pub fn output(&self) -> Vec<String> {
        self.output
            .lock()
            .expect("output lock")
            .iter()
            .cloned()
            .collect()
    }

    /// Stops the service and waits for it to exit.
    pub async fn stop(mut self) -> ToolResult<()> {
        if self.child.try_wait().ok().flatten().is_some() {
            return Ok(());
        }
        self.child
            .kill()
            .await
            .map_err(|e| ToolError::Internal(format!("cannot stop service {}: {e}", self.name)))
    }
}

/// Starts `planned` with `vars` added to Plumb's own environment, and waits
/// up to `limit` for it to be ready. A service that exits first, or is not
/// ready in time, is stopped and is a tool error that quotes its output.
pub async fn start(
    planned: &Planned,
    vars: &BTreeMap<String, String>,
    limit: Duration,
) -> ToolResult<Running> {
    let service = &planned.service;
    let (program, args) = service.start.split_first().ok_or_else(|| {
        ToolError::Internal(format!("service {} has no start command", planned.name))
    })?;
    let mut child = Command::new(program)
        .args(args)
        .current_dir(&planned.dir)
        .envs(vars)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            ToolError::Internal(format!(
                "cannot start service {} ({program} in {}): {e}",
                planned.name,
                planned.dir.display()
            ))
        })?;
    let output = Arc::new(Mutex::new(VecDeque::new()));
    if let Some(out) = child.stdout.take() {
        keep(out, output.clone());
    }
    if let Some(err) = child.stderr.take() {
        keep(err, output.clone());
    }
    let mut running = Running {
        name: planned.name.clone(),
        port: service.port,
        child,
        output,
    };
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = running.child.try_wait().ok().flatten() {
            return Err(failed(
                &running,
                &format!("exited ({status}) before it was ready"),
            ));
        }
        if is_ready(service.port, service.ready.as_deref()).await {
            return Ok(running);
        }
        if Instant::now() >= deadline {
            let e = failed(
                &running,
                &format!("was not ready within {} s", limit.as_secs_f32()),
            );
            let _ = running.child.kill().await;
            return Err(e);
        }
        sleep(READY_EVERY).await;
    }
}

fn failed(running: &Running, what: &str) -> ToolError {
    let lines = running.output();
    let tail = if lines.is_empty() {
        "(no output)".to_string()
    } else {
        lines.join("\n")
    };
    ToolError::Internal(format!(
        "service {} {what}; its output:\n{tail}",
        running.name
    ))
}

fn keep(stream: impl AsyncRead + Unpin + Send + 'static, output: Arc<Mutex<VecDeque<String>>>) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut kept = output.lock().expect("output lock");
            if kept.len() == KEEP_LINES {
                kept.pop_front();
            }
            kept.push_back(line);
        }
    });
}

/// Whether the service on `port` is ready: its `ready` path answers 2xx,
/// or, without one, its port accepts a connection.
async fn is_ready(port: u16, ready: Option<&str>) -> bool {
    let Ok(Ok(mut stream)) = timeout(
        Duration::from_secs(1),
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    else {
        return false;
    };
    let Some(path) = ready else { return true };
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut head = [0u8; 12];
    match timeout(Duration::from_secs(5), stream.read_exact(&mut head)).await {
        Ok(Ok(_)) => {
            let status = String::from_utf8_lossy(&head);
            status.starts_with("HTTP/1.") && status.as_bytes().get(9) == Some(&b'2')
        }
        _ => false,
    }
}
