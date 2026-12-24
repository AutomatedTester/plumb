//! The server on Windows, started and stopped by `pg_ctl`: the server
//! itself refuses to run for an administrator, whose rights `pg_ctl` gives
//! up for it, and Windows has no signals to stop it with. So it is not
//! Spul's child, and its `postmaster.pid` says whether it runs.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use spul_protocol::tool::ToolResult;

use super::internal;

/// How many seconds the server has to accept connections once started.
const START_TIMEOUT: u32 = 30;
/// How many it has to stop before it is killed.
const STOP_GRACE: u32 = 5;
/// How many it has when its data is kept, which it then writes out first.
const FINISH_GRACE: u32 = 30;
/// How many dropping a server waits for it to stop before it is killed.
const DROP_GRACE: u32 = 1;
/// How long a server whose start was given up has to say that it runs.
const APPEARS_WITHIN: Duration = Duration::from_secs(1);

/// Starts the server on `port` and waits until it accepts connections.
pub(super) async fn serve(bin: &Path, dir: &Path, data: &Path, port: u16) -> ToolResult<Server> {
    let log = dir.join("log");
    // Added to by `pg_ctl`, so an earlier try's goes first.
    let _ = std::fs::remove_file(&log);
    let options = format!(
        "-p {port} -c listen_addresses=127.0.0.1 -c fsync=off -c synchronous_commit=off \
         -c full_page_writes=off"
    );
    let mut server = Server {
        bin: bin.to_path_buf(),
        data: data.to_path_buf(),
        starting: true,
    };
    let mut start = server.pg_ctl("start", START_TIMEOUT);
    start.arg("--log").arg(&log).arg("--options").arg(options);
    let started = tokio::process::Command::from(start).status().await;
    server.starting = false;
    let status = started.map_err(|e| internal(format!("cannot start Postgres: {e}")))?;
    if status.success() {
        return Ok(server);
    }
    let log = std::fs::read(&log).unwrap_or_default();
    Err(internal(format!(
        "Postgres did not accept connections ({status}); its log:\n{}",
        String::from_utf8_lossy(&log).trim_end()
    )))
}

/// The server that runs on `data`, if one does.
#[derive(Debug)]
pub(super) struct Server {
    bin: PathBuf,
    data: PathBuf,
    /// Whether `pg_ctl` has not said yet that the server runs, or does not.
    starting: bool,
}

impl Server {
    /// Shuts the server down cleanly, so that its data is whole on disk.
    pub(super) async fn finish(&mut self) -> ToolResult<()> {
        match self.stop("fast", FINISH_GRACE).await {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(internal(format!("Postgres did not shut down: {status}"))),
            Err(e) => Err(internal(format!("Postgres did not shut down: {e}"))),
        }
    }

    pub(super) async fn halt(&mut self) {
        let _ = self.stop("immediate", STOP_GRACE).await;
        self.kill();
    }

    async fn stop(&self, mode: &str, seconds: u32) -> std::io::Result<ExitStatus> {
        let mut stop = self.pg_ctl("stop", seconds);
        stop.args(["--mode", mode]);
        tokio::process::Command::from(stop).status().await
    }

    /// `pg_ctl` doing `what`, for up to `seconds`. It shares none of Spul's
    /// output: a server keeps what it is given open for as long as it runs.
    fn pg_ctl(&self, what: &str, seconds: u32) -> std::process::Command {
        let mut command = std::process::Command::new(self.bin.join("pg_ctl.exe"));
        command
            .args([what, "--wait", "--timeout", &seconds.to_string()])
            .arg("--pgdata")
            .arg(&self.data)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// The server's process id, until it has stopped.
    fn pid(&self) -> Option<u32> {
        let lock = std::fs::read_to_string(self.data.join("postmaster.pid")).ok()?;
        lock.lines().next()?.trim().parse().ok()
    }

    /// Ends the server and its processes, if it has not stopped. One that
    /// crashed leaves its id behind, which may be another program's by now.
    fn kill(&self) {
        if let Some(pid) = self.pid() {
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .args(["/FI", "IMAGENAME eq postgres.exe"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // `pg_ctl` goes on when Spul no longer waits for it.
        let deadline = Instant::now() + APPEARS_WITHIN;
        while self.starting && self.pid().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if self.pid().is_some() {
            let mut stop = self.pg_ctl("stop", DROP_GRACE);
            let _ = stop.args(["--mode", "immediate"]).status();
            self.kill();
        }
    }
}
