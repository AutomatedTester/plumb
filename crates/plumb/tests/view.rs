//! `plumb view` and `plumb up --view`: the live view of the repo's runs,
//! served by Plumb itself.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::Path,
    process::{Child, Command, Stdio},
};

/// `plumb`, held to nothing by a daemon that runs these tests.
fn plumb() -> Command {
    let mut plumb = Command::new(env!("CARGO_BIN_EXE_plumb"));
    plumb
        .env_remove("PLUMB_CAPABILITIES")
        .env_remove("PLUMB_RECORD_TAPES");
    plumb
}

/// Stops a child process even when the test fails first. Keeps reading its
/// output, so it never writes to a closed pipe.
struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An empty repo with one recorded run (a build with nothing to build).
fn repo_with_a_run() -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let out = plumb()
        .current_dir(repo.path())
        .arg("build")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let run = stdout
        .split_whitespace()
        .find(|w| w.starts_with("r-"))
        .unwrap_or_else(|| panic!("no run id in {stdout:?}"))
        .trim_end_matches(':')
        .to_string();
    (repo, run)
}

/// Starts `plumb <args>` in `dir` and returns it with the URL printed on
/// the first stdout line that has `prefix`.
fn start(dir: &Path, args: &[&str], prefix: &str) -> (KillOnDrop, String) {
    let mut child = KillOnDrop(
        plumb()
            .current_dir(dir)
            // No built live view, so the page says how to build one.
            .env("PLUMB_LIVEVIEW_DIR", dir.join("no-liveview"))
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut lines = BufReader::new(child.0.stdout.take().unwrap()).lines();
    let url = loop {
        let line = lines.next().expect("plumb exited").unwrap();
        if let Some(url) = line.strip_prefix(prefix) {
            break url.trim().to_string();
        }
    };
    std::thread::spawn(move || lines.for_each(drop));
    (child, url)
}

fn get(url: &str, path: &str) -> (u16, String) {
    let host = url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    let mut tcp = TcpStream::connect(&host).unwrap();
    write!(
        tcp,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reply = String::new();
    tcp.read_to_string(&mut reply).unwrap();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body.to_string())
}

#[test]
fn view_serves_the_runs_of_the_repo_it_is_run_in() {
    let (repo, run) = repo_with_a_run();
    let (_view, url) = start(
        repo.path(),
        &["view", "--listen", "127.0.0.1:0"],
        "plumb live view on ",
    );
    let (status, body) = get(&url, "/timelines/index.json");
    assert_eq!(status, 200);
    assert!(body.contains(&run), "{run} not in {body}");
    let (status, body) = get(&url, &format!("/timelines/{run}/run.json"));
    assert_eq!(status, 200);
    assert!(body.contains("tool_error"), "{body}");
    // There is no built live view: the page says how to get one.
    let (status, body) = get(&url, "/");
    assert_eq!(status, 503);
    assert!(body.contains("npm run build -w liveview"), "{body}");
}

#[test]
fn up_can_serve_the_live_view_beside_the_protocol() {
    let repo = tempfile::tempdir().unwrap();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let (_up, url) = start(
        repo.path(),
        &["up", "--listen", "127.0.0.1:0", "--view", "127.0.0.1:0"],
        "plumb live view on ",
    );
    let (status, body) = get(&url, "/timelines/index.json");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body, r#"{"runs":[]}"#);
}
