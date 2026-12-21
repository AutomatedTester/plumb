//! How long each tool command takes. With `PLUMB_TIMINGS` set (CI sets
//! it), every cargo and npm command Plumb runs is logged to stderr with
//! its time, so a slow run says where the time went.

use std::ffi::OsStr;
use std::io;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// Runs `cmd` like [`Command::output`], logging its time when
/// `PLUMB_TIMINGS` is set.
pub(crate) fn output(tool: &str, cmd: &mut Command) -> io::Result<Output> {
    let start = Instant::now();
    let out = cmd.output();
    if std::env::var_os("PLUMB_TIMINGS").is_some_and(|v| !v.is_empty()) {
        eprintln!("{}", line(tool, cmd.get_args(), start.elapsed()));
    }
    out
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

/// Writes `out` to a new file in `dir`, named after the command.
pub(crate) fn keep<'a>(
    _dir: &std::path::Path,
    _tool: &str,
    _args: impl IntoIterator<Item = &'a OsStr>,
    _out: &Output,
) -> io::Result<std::path::PathBuf> {
    Err(io::Error::other("not kept"))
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
        assert!(name.ends_with("npm-test---workspace--plumb-e2e.log"), "{name}");
        let text = std::fs::read_to_string(&first).unwrap();
        assert!(text.starts_with("$ npm test --workspace=@plumb/e2e\n"), "{text}");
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
}
