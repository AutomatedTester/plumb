//! The commands a driver's adapters run: each in a process group of its
//! own, so that stopping the driver stops everything they started too.

use std::{
    collections::BTreeSet,
    io::{self, Write},
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// How long a stopped command has to end by itself: it may be a Plumb with
/// services and browsers of its own to stop.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// The commands running now. Clones are handles to the same ones.
#[derive(Debug, Clone, Default)]
pub struct Commands(Arc<Mutex<Running>>);

#[derive(Debug, Default)]
struct Running {
    /// Each one's process group.
    groups: BTreeSet<u32>,
    /// Set once they were told to stop: no more start.
    stopped: bool,
}

impl Commands {
    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `cmd` like [`Command::output`], with `input` on its stdin. An
    /// error once [`Commands::stop`] was called, however far it got: what a
    /// command that was cut off says is no result.
    pub(crate) fn output(&self, cmd: &mut Command, input: Option<&[u8]>) -> io::Result<Output> {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        });
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(cmd, 0);
        let mut child = {
            // Started under the lock, so that a stop sees it or it sees the
            // stop.
            let mut running = self.lock();
            if running.stopped {
                return Err(stopped());
            }
            let child = cmd.spawn()?;
            running.groups.insert(child.id());
            child
        };
        let group = child.id();
        let written = match (input, child.stdin.take()) {
            (Some(input), Some(mut stdin)) => stdin.write_all(input),
            _ => Ok(()),
        };
        let out = child.wait_with_output();
        let mut running = self.lock();
        running.groups.remove(&group);
        if running.stopped {
            return Err(stopped());
        }
        drop(running);
        written?;
        out
    }

    /// Stops the commands that run, with all they started, and lets no more
    /// start. Returns once they have gone.
    pub fn stop(&self) {
        let groups = {
            let mut running = self.lock();
            running.stopped = true;
            running.groups.clone()
        };
        let signal_all = |name: &str| {
            let reached = groups.iter().filter(|group| signal(**group, name));
            reached.count() > 0
        };
        for (name, grace) in [("TERM", STOP_GRACE), ("KILL", STOP_GRACE)] {
            if !signal_all(name) {
                return;
            }
            let deadline = Instant::now() + grace;
            while signal_all("0") && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Plumb is shutting down")
}

/// Sends a signal to a process group, on Unix, with the system's `kill`
/// (the workspace allows no `unsafe`). `0` sends none and only asks whether
/// the group has a process left. Whether it reached one.
fn signal(group: u32, name: &str) -> bool {
    cfg!(unix)
        && Command::new("kill")
            .args([&format!("-{name}"), "--", &format!("-{group}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[test]
    fn a_command_reads_its_input_and_leaves_nothing_registered() {
        let commands = Commands::default();
        let out = commands.output(&mut sh("cat; exit 3"), Some(b"hi"));
        let out = out.unwrap();
        assert_eq!((out.stdout, out.status.code()), (b"hi".to_vec(), Some(3)));
        assert!(commands.lock().groups.is_empty());
    }

    #[test]
    fn a_stop_ends_what_runs_and_lets_nothing_start() {
        let commands = Commands::default();
        let running = commands.clone();
        // The shell leaves a child that holds its output open.
        let run = std::thread::spawn(move || running.output(&mut sh("sleep 600 & wait"), None));
        while commands.lock().groups.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        commands.stop();
        let cut_off = run.join().unwrap().unwrap_err();
        assert_eq!(cut_off.to_string(), "Plumb is shutting down");
        assert!(commands.output(&mut sh("true"), None).is_err());
        // A second stop has nothing to wait for.
        commands.stop();
    }
}
