//! The Postgres server a slice's databases live on (`spec/services.md`,
//! "The tables"): a fresh cluster in a temporary directory, on a free port
//! of the loopback, with each database built by applying its migrations in
//! name order. It is thrown away when it stops, so it trades durability
//! for speed. [`crate::Databases`] builds them once and copies the cluster.
//!
//! Postgres is found through `SPUL_POSTGRES_BIN` (its `bin` directory),
//! then `pg_config --bindir`, then `/usr/lib/postgresql/<version>/bin`,
//! the newest first. It refuses to run as root.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use spul_protocol::tool::{ToolError, ToolResult};
use tempfile::TempDir;
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Instant};

/// How long the server has to accept connections once started.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How often that is checked.
const START_EVERY: Duration = Duration::from_millis(5);
/// How long the server has to stop before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long it has when its data is kept, which it then writes out first.
const FINISH_GRACE: Duration = Duration::from_secs(30);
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
        let dir = directory()?;
        let mut initdb = Command::new(bin.join("initdb"));
        initdb.arg("--pgdata").arg(dir.path().join(DATA)).args([
            "--username=postgres",
            "--auth=trust",
            "--no-sync",
            "--encoding=UTF8",
            "--locale=C",
        ]);
        run(initdb, "initdb").await?;
        Postgres::on(bin, dir).await
    }

    /// Starts a server on the cluster in `dir`.
    async fn on(bin: PathBuf, dir: TempDir) -> ToolResult<Postgres> {
        let data = dir.path().join(DATA);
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

    /// Stops the server and keeps its cluster, for others to start from.
    pub(crate) async fn into_template(mut self) -> ToolResult<Template> {
        // Before anything is taken out of it, so that a server that is cut
        // off here still stops before its data goes.
        self.server.finish().await?;
        let Postgres { bin, dir, .. } = self;
        Ok(Template { bin, dir })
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
        let files = sql_files(migrations).map_err(|e| unreadable(database, migrations, &e))?;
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

/// Where a server's directory holds its cluster.
const DATA: &str = "data";

fn directory() -> ToolResult<TempDir> {
    tempfile::Builder::new()
        .prefix("spul-pg-")
        .tempdir()
        .map_err(|e| internal(format!("no directory for Postgres: {e}")))
}

/// The cluster of a server that has shut down, deleted when dropped.
#[derive(Debug)]
pub(crate) struct Template {
    bin: PathBuf,
    dir: TempDir,
}

impl Template {
    #[cfg(test)]
    pub(crate) fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Starts a server on a copy of the cluster, which is all its own.
    pub(crate) async fn serve(self: Arc<Self>) -> ToolResult<Postgres> {
        let bin = self.bin.clone();
        let copied = tokio::task::spawn_blocking(move || {
            let dir = directory()?;
            copy(&self.dir.path().join(DATA), &dir.path().join(DATA))
                .map_err(|e| internal(format!("cannot copy the databases: {e}")))?;
            Ok(dir)
        });
        let dir = copied
            .await
            .unwrap_or_else(|e| Err(internal(format!("copying the databases: {e}"))))?;
        Postgres::on(bin, dir).await
    }
}

/// Copies the directory `from` to `to`, with the permissions Postgres
/// insists on.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let to = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())
}

/// Starts the server on `port` and waits until it accepts connections.
async fn serve(bin: &Path, dir: &Path, data: &Path, port: u16) -> ToolResult<Server> {
    let path = dir.join("log");
    let log = std::fs::File::create(&path)
        .map_err(|e| internal(format!("cannot write {}: {e}", path.display())))?;
    #[cfg(windows)]
    {
        return serve_on_windows(bin, data, port, &path, log).await;
    }
    #[cfg(not(windows))]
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
    #[cfg(not(windows))]
    {
        let mut server = Server(server);
        let deadline = Instant::now() + START_TIMEOUT;
        let why = loop {
            if let Some(status) = server.0.try_wait().ok().flatten() {
                break format!("exited ({status}) before it accepted connections");
            }
            // What `pg_ctl` waits for too. It is in this server's own directory:
            // another one may have taken the port, and would answer there.
            let status = std::fs::read_to_string(data.join("postmaster.pid"));
            if status.is_ok_and(|s| s.lines().nth(7).is_some_and(|l| l.trim() == "ready")) {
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
}

/// Postgres refuses to run as an administrator, which `pg_ctl` gives up for
/// it. The server is then not our child: a `pg_ctl` that waits is no use, so
/// it is only told to stop.
#[cfg(windows)]
async fn serve_on_windows(
    bin: &Path,
    data: &Path,
    port: u16,
    path: &Path,
    log: std::fs::File,
) -> ToolResult<Server> {
    drop(log);
    let options = format!(
        "-p {port} -c listen_addresses=127.0.0.1 -c fsync=off -c synchronous_commit=off \
         -c full_page_writes=off"
    );
    let ran = Command::new(bin.join("pg_ctl"))
        .arg("--pgdata")
        .arg(data)
        .arg("--log")
        .arg(path)
        .args(["--options", &options, "--wait", "start"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .map_err(|e| internal(format!("cannot start Postgres: {e}")))?;
    if ran.success() {
        return Ok(Server(bin.to_path_buf(), data.to_path_buf()));
    }
    let log = std::fs::read_to_string(path).unwrap_or_default();
    Err(internal(format!("Postgres did not start; its log:\n{log}")))
}

#[cfg(windows)]
#[derive(Debug)]
struct Server(PathBuf, PathBuf);

#[cfg(windows)]
impl Server {
    fn stop(&self, mode: &str) -> bool {
        std::process::Command::new(self.0.join("pg_ctl"))
            .arg("--pgdata")
            .arg(&self.1)
            .args(["--mode", mode, "--wait", "stop"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    async fn finish(&mut self) -> ToolResult<()> {
        if self.stop("fast") {
            Ok(())
        } else {
            Err(internal("Postgres did not shut down".into()))
        }
    }

    async fn halt(&mut self) {
        self.stop("immediate");
    }
}

#[cfg(windows)]
impl Drop for Server {
    fn drop(&mut self) {
        if self.1.join("postmaster.pid").exists() {
            self.stop("immediate");
        }
    }
}

/// The server's process, stopped by SIGQUIT, Postgres's immediate shutdown:
/// it does not wait for clients, and unlike a kill it frees the server's
/// shared memory, which outlives the process.
#[cfg(not(windows))]
#[derive(Debug)]
struct Server(Child);

#[cfg(not(windows))]
impl Server {
    /// Shuts the server down cleanly, so that its data is whole on disk.
    async fn finish(&mut self) -> ToolResult<()> {
        self.signal("INT");
        match timeout(FINISH_GRACE, self.0.wait()).await {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(Ok(status)) => Err(internal(format!("Postgres did not shut down: {status}"))),
            Ok(Err(e)) => Err(internal(format!("Postgres did not shut down: {e}"))),
            Err(_) => Err(internal(format!(
                "Postgres did not shut down in {FINISH_GRACE:?}"
            ))),
        }
    }

    async fn halt(&mut self) {
        self.quit();
        if timeout(STOP_GRACE, self.0.wait()).await.is_err() {
            let _ = self.0.kill().await;
        }
    }

    fn quit(&self) {
        self.signal("QUIT");
    }

    fn signal(&self, signal: &str) {
        // No id once it has been waited for, so no other process is hit.
        if let Some(pid) = self.0.id() {
            let _ = std::process::Command::new("kill")
                .args([&format!("-{signal}"), &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[cfg(not(windows))]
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
    if let Some(given) = std::env::var_os("SPUL_POSTGRES_BIN").filter(|v| !v.is_empty()) {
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
        .find(|dir| {
            let has =
                |name: &str| dir.join(name).exists() || dir.join(format!("{name}.exe")).exists();
            has("initdb") && has("postgres")
        })
        .ok_or_else(|| {
            internal(
                "no Postgres found for the slice's databases: install it, or set \
                 SPUL_POSTGRES_BIN to its bin directory"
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

pub(crate) fn unreadable(database: &str, migrations: &Path, e: &std::io::Error) -> ToolError {
    internal(format!(
        "cannot read database {database}'s migrations in {}: {e}",
        migrations.display()
    ))
}

/// The `.sql` files of a directory, by name.
pub(crate) fn sql_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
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
