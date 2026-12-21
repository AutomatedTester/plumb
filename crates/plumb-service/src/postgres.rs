//! The Postgres server a slice's databases live on (`spec/services.md`,
//! "The tables"): a fresh cluster in a temporary directory, on a free port
//! of the loopback, with each database built by applying its migrations in
//! name order. It is thrown away when it stops, so it trades durability
//! for speed.
//!
//! Postgres is found through `PLUMB_POSTGRES_BIN` (its `bin` directory),
//! then `pg_config --bindir`, then `/usr/lib/postgresql/<version>/bin`,
//! the newest first. It refuses to run as root.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use plumb_protocol::tool::{ToolError, ToolResult};
use tempfile::TempDir;
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Instant};

/// How long the server has to accept connections once started.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How often that is checked.
const START_EVERY: Duration = Duration::from_millis(20);
/// How long the server has to stop before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How often a start is tried again on another port, when something else
/// took the free one first.
const PORT_TRIES: usize = 3;

/// How long dropping a server waits for it to stop before it is killed.
const DROP_GRACE: Duration = Duration::from_secs(1);

/// A running server. Dropping it stops the server and deletes its data;
/// [`Postgres::stop`] does so without blocking the thread.
#[derive(Debug)]
pub struct Postgres {
    // Before `dir`, so a dropped server has stopped before its data goes.
    server: Server,
    bin: PathBuf,
    port: u16,
    dir: TempDir,
}

fn internal(message: String) -> ToolError {
    ToolError::Internal(message)
}

impl Postgres {
    /// Starts a fresh server, with no databases yet. A machine without
    /// Postgres, or one it cannot run on, is a tool error that says so.
    pub async fn start() -> ToolResult<Postgres> {
        let bin = find().await?;
        let dir = tempfile::Builder::new()
            .prefix("plumb-pg-")
            .tempdir()
            .map_err(|e| internal(format!("no directory for Postgres: {e}")))?;
        let data = dir.path().join("data");
        let mut initdb = Command::new(bin.join("initdb"));
        initdb.arg("--pgdata").arg(&data).args([
            "--username=postgres",
            "--auth=trust",
            "--no-sync",
            "--encoding=UTF8",
            "--locale=C",
        ]);
        run(initdb, "initdb").await?;
        let mut last = None;
        for _ in 0..PORT_TRIES {
            let port = free_port()?;
            match serve(&bin, dir.path(), &data, port).await {
                Ok(server) => {
                    return Ok(Postgres {
                        server,
                        bin,
                        port,
                        dir,
                    })
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.expect("at least one try"))
    }

    /// The URL of `database` on this server, for `DATABASE_URL`.
    pub fn url(&self, database: &str) -> String {
        format!("postgres://postgres@127.0.0.1:{}/{database}", self.port)
    }

    /// The port it listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The directory that holds its data, deleted when it stops.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Creates `database` afresh, replacing one of that name, and applies
    /// each `.sql` file of `migrations` in name order, each in one
    /// transaction. A migration that fails is a tool error naming it.
    pub async fn create(&self, database: &str, migrations: &Path) -> ToolResult<()> {
        let files = sql_files(migrations).map_err(|e| {
            internal(format!(
                "cannot read database {database}'s migrations in {}: {e}",
                migrations.display()
            ))
        })?;
        let name = database.replace('"', "\"\"");
        self.query(
            "postgres",
            &format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"),
        )
        .await?;
        self.query("postgres", &format!("CREATE DATABASE \"{name}\""))
            .await?;
        for file in files {
            let mut psql = self.psql(database);
            psql.arg("--single-transaction").arg("--file").arg(&file);
            run(
                psql,
                &format!("database {database}: migration {}", file.display()),
            )
            .await?;
        }
        Ok(())
    }

    /// Runs one statement in `database` and returns what it answered,
    /// unaligned and without headers, one row to a line.
    pub async fn query(&self, database: &str, sql: &str) -> ToolResult<String> {
        let mut psql = self.psql(database);
        psql.args(["--tuples-only", "--no-align", "--command", sql]);
        let out = run(psql, &format!("database {database}: {sql}")).await?;
        Ok(out.trim_end().to_owned())
    }

    fn psql(&self, database: &str) -> Command {
        let mut psql = Command::new(self.bin.join("psql"));
        psql.args(["--no-psqlrc", "--quiet", "--set=ON_ERROR_STOP=1"])
            .arg("--dbname")
            .arg(self.url(database));
        psql
    }

    /// Stops the server, closing every connection at once, and deletes its
    /// data.
    pub async fn stop(mut self) -> ToolResult<()> {
        self.server.halt().await;
        let path = self.dir.path().to_path_buf();
        self.dir
            .close()
            .map_err(|e| internal(format!("cannot delete {}: {e}", path.display())))
    }
}

/// Starts the server on `port` and waits until it accepts connections.
async fn serve(bin: &Path, dir: &Path, data: &Path, port: u16) -> ToolResult<Server> {
    let path = dir.join("log");
    let log = std::fs::File::create(&path)
        .map_err(|e| internal(format!("cannot write {}: {e}", path.display())))?;
    let server = Command::new(bin.join("postgres"))
        .arg("-D")
        .arg(data)
        .arg("-k")
        .arg(dir)
        .args(["-p", &port.to_string()])
        .args(["-c", "listen_addresses=127.0.0.1"])
        .args(["-c", "fsync=off"])
        .args(["-c", "synchronous_commit=off"])
        .args(["-c", "full_page_writes=off"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| internal(format!("cannot start Postgres: {e}")))?;
    let mut server = Server(server);
    let deadline = Instant::now() + START_TIMEOUT;
    let why = loop {
        if let Some(status) = server.0.try_wait().ok().flatten() {
            break format!("exited ({status}) before it accepted connections");
        }
        // Through the socket in its own directory: another server may have
        // taken the port, and would answer there.
        let ready = Command::new(bin.join("pg_isready"))
            .args(["--quiet", "--username=postgres", "--host"])
            .arg(dir)
            .args(["--port", &port.to_string()])
            .status()
            .await;
        if ready.is_ok_and(|s| s.success()) {
            return Ok(server);
        }
        if Instant::now() >= deadline {
            server.halt().await;
            break format!("did not accept connections in {START_TIMEOUT:?}");
        }
        sleep(START_EVERY).await;
    };
    let log = std::fs::read_to_string(&path).unwrap_or_default();
    Err(internal(format!(
        "Postgres {why}; its log:\n{}",
        log.trim_end()
    )))
}

/// The server's process, stopped by SIGQUIT, Postgres's immediate shutdown:
/// it does not wait for clients, and unlike a kill it frees the server's
/// shared memory, which outlives the process.
#[derive(Debug)]
struct Server(Child);

impl Server {
    async fn halt(&mut self) {
        self.quit();
        if timeout(STOP_GRACE, self.0.wait()).await.is_err() {
            let _ = self.0.kill().await;
        }
    }

    fn quit(&self) {
        // No id once it has been waited for, so no other process is hit.
        if let Some(pid) = self.0.id() {
            let _ = std::process::Command::new("kill")
                .args(["-QUIT", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.quit();
        let deadline = std::time::Instant::now() + DROP_GRACE;
        while matches!(self.0.try_wait(), Ok(None)) {
            if std::time::Instant::now() >= deadline {
                let _ = self.0.start_kill();
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Postgres's `bin` directory.
async fn find() -> ToolResult<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(given) = std::env::var_os("PLUMB_POSTGRES_BIN").filter(|v| !v.is_empty()) {
        candidates.push(given.into());
    }
    if let Ok(out) = Command::new("pg_config").arg("--bindir").output().await {
        if out.status.success() {
            candidates.push(String::from_utf8_lossy(&out.stdout).trim().into());
        }
    }
    let lib = Path::new("/usr/lib/postgresql");
    let mut versions: Vec<u32> = std::fs::read_dir(lib)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    versions.sort_unstable_by(|a, b| b.cmp(a));
    candidates.extend(versions.iter().map(|v| lib.join(v.to_string()).join("bin")));
    candidates
        .into_iter()
        .find(|dir| dir.join("initdb").exists() && dir.join("postgres").exists())
        .ok_or_else(|| {
            internal(
                "no Postgres found for the slice's databases: install it, or set \
                 PLUMB_POSTGRES_BIN to its bin directory"
                    .into(),
            )
        })
}

/// A port of the loopback nothing listens on right now.
fn free_port() -> ToolResult<u16> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| internal(format!("no free port for Postgres: {e}")))
}

/// The `.sql` files of a directory, by name.
fn sql_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "sql") {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Runs a command to its end and returns its stdout; a failure is a tool
/// error saying `what` failed, with its stderr.
async fn run(mut command: Command, what: &str) -> ToolResult<String> {
    let out = command
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| internal(format!("{what}: {e}")))?;
    if !out.status.success() {
        return Err(internal(format!(
            "{what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim_end()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
