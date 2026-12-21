//! How long each tool command takes. With `PLUMB_TIMINGS` set (CI sets
//! it), every cargo, npm and Python command Plumb runs is logged to stderr
//! with its time, so a slow run says where the time went. With
//! `PLUMB_LOG_DIR` set, each command's output is also kept there, one file
//! per command, so CI can show what a test printed after the run. A caller
//! can also limit how long the commands run in one repository may take.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{mpsc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Runs `cmd` like [`Command::output`], logging its time when
/// `PLUMB_TIMINGS` is set.
pub(crate) fn output(tool: &str, cmd: &mut Command) -> io::Result<Output> {
    let start = Instant::now();
    let out = match limit_of(cmd) {
        Some(until) => output_until(cmd, until),
        None => cmd.output(),
    };
    if std::env::var_os("PLUMB_TIMINGS").is_some_and(|v| !v.is_empty()) {
        eprintln!("{}", line(tool, cmd.get_args(), start.elapsed()));
    }
    if let (Some(dir), Ok(out)) = (std::env::var_os("PLUMB_LOG_DIR"), &out) {
        if !dir.is_empty() {
            if let Err(e) = keep(Path::new(&dir), tool, cmd.get_args(), out) {
                eprintln!("plumb: cannot keep the {tool} log in {dir:?}: {e}");
            }
        }
    }
    out
}

/// The repositories whose commands have a limit, and when it is up.
static LIMITS: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());

/// Commands run in `root` or below are stopped once `limit` is up, for as
/// long as the result is kept.
pub(crate) fn limit(root: &Path, limit: Duration) -> Limited {
    let entry = (root.to_path_buf(), Instant::now() + limit);
    limits().push(entry.clone());
    Limited(entry)
}

pub(crate) struct Limited((PathBuf, Instant));

impl Drop for Limited {
    fn drop(&mut self) {
        limits().retain(|l| *l != self.0);
    }
}

fn limits() -> MutexGuard<'static, Vec<(PathBuf, Instant)>> {
    LIMITS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn limit_of(cmd: &Command) -> Option<Instant> {
    let dir = cmd.get_current_dir()?;
    limits()
        .iter()
        .filter(|(root, _)| dir.starts_with(root))
        .map(|(_, until)| *until)
        .min()
}

/// [`Command::output`], but at `until` the command and all it started are
/// killed, and that is an error.
fn output_until(cmd: &mut Command, until: Instant) -> io::Result<Output> {
    // A group of its own, so that what it starts can be killed with it.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (stdout, stderr) = (read(child.stdout.take()), read(child.stderr.take()));
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= until {
            #[cfg(unix)]
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .stderr(Stdio::null())
                .status();
            let _ = child.kill();
            child.wait()?;
            let why = "it took longer than it was given";
            return Err(io::Error::new(io::ErrorKind::TimedOut, why));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let all = |from: mpsc::Receiver<Vec<u8>>| from.recv().unwrap_or_default();
    Ok(Output {
        status,
        stdout: all(stdout),
        stderr: all(stderr),
    })
}

/// Reads `from` to its end on a thread of its own, so a full pipe never
/// holds the command up.
fn read(from: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut all = Vec::new();
        if let Some(mut from) = from {
            let _ = from.read_to_end(&mut all);
        }
        let _ = tx.send(all);
    });
    rx
}

/// The log line for one command: `plumb: <secs>s <tool> <args>`.
pub(crate) fn line<'a>(
    tool: &str,
    args: impl IntoIterator<Item = &'a OsStr>,
    took: Duration,
) -> String {
    let mut line = format!("plumb: {:>6.1}s {tool}", took.as_secs_f64());
    for a in args {
        line.push(' ');
        line.push_str(&a.to_string_lossy());
    }
    line
}

/// Writes `out` to a new file in `dir`, named after the command and
/// numbered so a rerun keeps its own: the command line, then its stdout,
/// then its stderr.
pub(crate) fn keep<'a>(
    dir: &Path,
    tool: &str,
    args: impl IntoIterator<Item = &'a OsStr>,
    out: &Output,
) -> io::Result<PathBuf> {
    let args: Vec<String> = args
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mut slug: String = std::iter::once(tool.to_string())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>()
        .join("-")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    slug.truncate(120);
    std::fs::create_dir_all(dir)?;
    let mut text = format!("$ {tool} {}\n", args.join(" ")).into_bytes();
    text.extend_from_slice(b"--- stdout\n");
    text.extend_from_slice(&out.stdout);
    text.extend_from_slice(b"\n--- stderr\n");
    text.extend_from_slice(&out.stderr);
    for n in 1.. {
        let path = dir.join(format!("{n:04}-{slug}.log"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(&text)?;
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("some number is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_log_holds_the_command_and_both_streams_under_a_new_name() {
        let dir = tempfile::tempdir().unwrap();
        let out = Output {
            status: Command::new("true").status().unwrap(),
            stdout: b"ok 1 - a test\n".to_vec(),
            stderr: b"plumb daemon listening\n".to_vec(),
        };
        let args = ["test", "--workspace=@plumb/e2e"].map(OsStr::new);
        let first = keep(dir.path(), "npm", args, &out).unwrap();
        let second = keep(dir.path(), "npm", args, &out).unwrap();
        assert_ne!(first, second, "a rerun keeps its own log");
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.ends_with("npm-test---workspace--plumb-e2e.log"),
            "{name}"
        );
        let text = std::fs::read_to_string(&first).unwrap();
        assert!(
            text.starts_with("$ npm test --workspace=@plumb/e2e\n"),
            "{text}"
        );
        assert!(text.contains("ok 1 - a test"), "{text}");
        assert!(text.contains("plumb daemon listening"), "{text}");
    }

    #[test]
    fn a_line_names_the_command_and_its_time_in_seconds() {
        let args = ["nextest", "run", "-p", "plumb-build"].map(OsStr::new);
        assert_eq!(
            line("cargo", args, Duration::from_millis(12_345)),
            "plumb:   12.3s cargo nextest run -p plumb-build"
        );
        assert_eq!(
            line("npm", [OsStr::new("test")], Duration::from_millis(400)),
            "plumb:    0.4s npm test"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_command_past_its_limit_is_killed_with_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let limited = limit(dir.path(), Duration::from_millis(300));
        let sh = |script: &str| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]).current_dir(dir.path());
            output("sh", &mut cmd)
        };
        // The one it started would write the file well after the limit.
        let err = sh("(sleep 1; touch late) & wait").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!dir.path().join("late").exists());
        drop(limited);
        assert_eq!(sh("printf ok").unwrap().stdout, b"ok");
        let _limited = limit(dir.path(), Duration::from_secs(60));
        assert_eq!(sh("printf ok").unwrap().stdout, b"ok");
    }
}
