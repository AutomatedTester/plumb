//! How long each tool command takes. With `PLUMB_TIMINGS` set (CI sets
//! it), every cargo, npm and Python command Plumb runs is logged to stderr
//! with its time, so a slow run says where the time went. With
//! `PLUMB_LOG_DIR` set, each command's output is also kept there, one file
//! per command, so CI can show what a test printed after the run.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use crate::Commands;

/// Runs `cmd` like [`Command::output`], among `commands` and with `input` on
/// its stdin, logging its time when `PLUMB_TIMINGS` is set.
pub(crate) fn output(
    commands: &Commands,
    tool: &str,
    cmd: &mut Command,
    input: Option<&[u8]>,
) -> io::Result<Output> {
    let start = Instant::now();
    let out = commands.output(cmd, input);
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
}
