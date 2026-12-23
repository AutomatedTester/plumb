//! The `spul` being measured: its daemon, driven over the protocol as any
//! client drives it, and what it noted in its timings file.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use spul_protocol::protocol::{Method, Response, JSONRPC};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
};
use tokio_tungstenite::{tungstenite::Message, MaybeTlsStream, WebSocketStream};

/// How long a daemon gets to close its browsers when it is stopped.
const STOPPING: Duration = Duration::from_secs(20);

/// The binary to measure, and the browser it is to drive.
#[derive(Debug, Clone)]
pub struct Spul {
    pub binary: PathBuf,
    /// Chrome or Firefox, by the name SPUL_BROWSER takes; none for a
    /// measurement that opens no app.
    pub browser: Option<String>,
}

impl Spul {
    /// `spul` with `args` in `repo`, held to nothing by a daemon above it.
    pub fn command(&self, repo: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .current_dir(repo)
            .env("SPUL_BIN", &self.binary)
            .kill_on_drop(true);
        for name in [
            "SPUL_URL",
            "SPUL_DAEMON",
            "SPUL_CAPABILITIES",
            "SPUL_RECORD_TAPES",
            "SPUL_DEP_HASH",
            "SPUL_TIMINGS",
            "SPUL_TIMINGS_FILE",
            "NODE_TEST_CONTEXT",
        ] {
            command.env_remove(name);
        }
        if let Some(browser) = &self.browser {
            command.env("SPUL_BROWSER", browser);
        }
        command
    }

    /// Starts a daemon in `repo` and connects to it.
    pub async fn up(&self, repo: &Path) -> Result<Daemon, String> {
        let notes = tempfile::NamedTempFile::new()
            .map_err(|e| format!("cannot make a timings file: {e}"))?;
        let mut process = self
            .command(repo, &["up", "--listen", "127.0.0.1:0"])
            .env("SPUL_TIMINGS_FILE", notes.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.binary.display()))?;
        let mut lines = BufReader::new(process.stdout.take().expect("stdout is piped")).lines();
        let url = loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    if let Some((_, url)) = line.split_once("listening on ") {
                        break url.trim().to_owned();
                    }
                }
                _ => return Err("spul up ended before it listened".to_owned()),
            }
        };
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        let (socket, _) = tokio_tungstenite::connect_async(&url)
            .await
            .map_err(|e| format!("cannot reach the daemon at {url}: {e}"))?;
        Ok(Daemon {
            process,
            socket,
            notes,
            next_id: 1,
        })
    }
}

/// A running `spul up`.
pub struct Daemon {
    process: Child,
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    notes: tempfile::NamedTempFile,
    next_id: u64,
}

impl Daemon {
    pub async fn call(&mut self, method: Method, params: Value) -> Result<Value, String> {
        let name = method.as_str();
        let lost = |e: &dyn std::fmt::Display| format!("{name}: lost the daemon: {e}");
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc": JSONRPC, "id": id, "method": name, "params": params});
        self.socket
            .send(Message::Text(request.to_string().into()))
            .await
            .map_err(|e| lost(&e))?;
        loop {
            let text = match self.socket.next().await {
                Some(Ok(Message::Text(text))) => text,
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(lost(&e)),
                None => return Err(lost(&"the connection closed")),
            };
            match serde_json::from_str(&text).map_err(|e| lost(&e))? {
                Response::Ok(ok) if ok.id == id => return Ok(ok.result),
                Response::Err(err) if err.id.is_none() || err.id == Some(id) => {
                    return Err(format!("{name}: {}", err.error.message))
                }
                _ => continue,
            }
        }
    }

    /// The round trips to the browser that the last answered `method` made.
    /// A call is noted before it is answered, so its line is there.
    pub fn round_trips(&self, method: Method) -> Result<u64, String> {
        let notes = std::fs::read_to_string(self.notes.path())
            .map_err(|e| format!("cannot read the timings file: {e}"))?;
        round_trips(&notes, method)
    }
}

/// Stops the daemon as Ctrl-C does, so that it closes its browsers and ends
/// the commands it runs, however the measuring ended. Killed outright, it
/// would leave them behind, to slow what is measured next.
impl Drop for Daemon {
    fn drop(&mut self) {
        let Some(pid) = self.process.id() else { return };
        // Without unsafe code, only a command can send a signal.
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        let asked = Instant::now();
        while asked.elapsed() < STOPPING {
            if !matches!(self.process.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!("spul-bench: a daemon did not stop, so it is killed");
    }
}

fn round_trips(notes: &str, method: Method) -> Result<u64, String> {
    let noted: Value = notes
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|line| line["call"] == method.as_str())
        .ok_or_else(|| format!("this spul noted no {}", method.as_str()))?;
    let at = |i: usize| noted["round_trips"][i].as_u64();
    match (at(0), at(1)) {
        (Some(before), Some(after)) => Ok(after - before),
        _ => Err(format!(
            "this spul noted no round trips for {}",
            method.as_str()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_are_those_of_the_last_call_of_the_method() {
        let notes = "{\"call\":\"act.perform\",\"round_trips\":[3,12]}\n\
                     {\"call\":\"act.perform\",\"round_trips\":[12,20]}\n\
                     {\"command\":\"npm test\"}\n\
                     {\"call\":\"tree.get\",\"round_trips\":[20,21]}\n";
        assert_eq!(round_trips(notes, Method::ActPerform), Ok(8));
        assert!(round_trips(notes, Method::SessionNew).is_err());
    }
}
