//! The commands a driver's adapters run: each in a process group of its
//! own, so that stopping the driver stops everything they started too.
//!
//! A command in a group of its own is in the background of the terminal
//! Spul runs in: it cannot ask anything there, and Ctrl-C reaches only
//! Spul. A caller can limit how long they may take.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{self, Read, Write},
    process::{Child, Command, ExitStatus, Output, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

use crate::lead::Lead;

/// How long a stopped command has to end by itself: it may be a Spul with
/// services and browsers of its own to stop.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long to wait for what was killed to be gone.
const KILL_GRACE: Duration = Duration::from_secs(1);
/// How often to look whether something has ended.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// How long a command past its limit, or what one left running, has to end
/// by itself: a test may have a database or files of its own to clear up.
#[cfg(not(windows))]
const LIMIT_GRACE: Duration = Duration::from_secs(1);
/// What is kept of each output of a command with a limit, half of it from
/// the start and half from the end: broken code can print without end.
const MOST_KEPT: usize = 16 << 20;

/// How long after a command with a limit ends what it wrote is waited for.
const DRAIN: Duration = Duration::from_secs(2);
/// How often to look for what a command with a limit has started.
const LOOK_FOR_STARTED: Duration = Duration::from_millis(100);

/// The commands running now. Clones are handles to the same ones.
#[derive(Debug, Clone, Default)]
pub struct Commands {
    running: Arc<Mutex<Running>>,
    limit: Arc<Mutex<Option<Limit>>>,
    /// Where each one is led, if they run in a copy.
    lead: Option<Arc<Lead>>,
}

#[derive(Debug, Default)]
struct Running {
    /// Each one's process group.
    groups: BTreeSet<u32>,
    /// Set once they were told to stop: no more start.
    stopped: bool,
    /// Each one with all it started, by its number, on Windows: it has no
    /// process groups to signal.
    #[cfg(windows)]
    families: BTreeMap<u32, Arc<spul_process::Family>>,
}

/// When commands have to be done.
#[derive(Debug, Clone)]
struct Limit {
    until: Instant,
    /// Whether a command was stopped for it.
    stopped: Arc<AtomicBool>,
}

/// The commands have a limit for as long as this is kept.
pub(crate) struct Limited {
    commands: Commands,
    stopped: Arc<AtomicBool>,
}

impl Limited {
    /// Whether a command was stopped because the limit was up.
    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
}

impl Drop for Limited {
    fn drop(&mut self) {
        *self.commands.limited() = None;
    }
}

impl Commands {
    fn lock(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn limited(&self) -> MutexGuard<'_, Option<Limit>> {
        self.limit.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The same commands to stop, with a limit of their own, and led
    /// to a copy.
    pub(crate) fn apart(&self, lead: Lead) -> Commands {
        Commands {
            running: self.running.clone(),
            limit: Arc::default(),
            lead: Some(Arc::new(lead)),
        }
    }

    /// See [`Lead::led`]; none if they are not led.
    pub(crate) fn led(&self) -> BTreeMap<String, String> {
        self.lead.as_ref().map(|l| l.led()).unwrap_or_default()
    }

    /// Commands started from now on are stopped once `limit` is up, for as
    /// long as the result is kept; there is one limit at a time. What one
    /// of them started does not outlive it either: a server a test leaves
    /// running would answer the next one. Only what leaves both its group
    /// and its parent within [`LOOK_FOR_STARTED`] gets away.
    pub(crate) fn limit(&self, limit: Duration) -> Limited {
        let stopped = Arc::<AtomicBool>::default();
        *self.limited() = Some(Limit {
            until: Instant::now() + limit,
            stopped: stopped.clone(),
        });
        Limited {
            commands: self.clone(),
            stopped,
        }
    }

    /// Runs `cmd` like [`Command::output`], with `input` on its stdin. An
    /// error once [`Commands::stop`] was called, however far it got: what a
    /// command that was cut off says is no result. The same once the limit
    /// is up.
    pub(crate) fn output(&self, cmd: &mut Command, input: Option<&[u8]>) -> io::Result<Output> {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(lead) = &self.lead {
            lead.apply(cmd);
        }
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
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut child = cmd.spawn()?;
            running.groups.insert(child.id());
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawHandle;
                match spul_process::Family::of(child.as_raw_handle()) {
                    Ok(family) => {
                        running.families.insert(child.id(), Arc::new(family));
                    }
                    // One that has ended cannot be held any more.
                    Err(e) if matches!(child.try_wait(), Ok(None)) => {
                        eprintln!("spul: what a command starts may run on after it: {e}");
                    }
                    Err(_) => {}
                }
            }
            child
        };
        let group = child.id();
        let limit = self.limited().clone();
        let out = self.finish(&mut child, input, limit.as_ref());
        let mut running = self.lock();
        running.groups.remove(&group);
        #[cfg(windows)]
        if let Some(family) = running.families.remove(&group) {
            // What a command with no limit leaves running goes on, as it
            // does on other systems, but here only until Spul ends.
            if limit.is_none() && !running.stopped {
                family.let_go();
            }
        }
        if running.stopped {
            return Err(stopped());
        }
        out
    }

    /// Reads all `child` says until it has ended and nothing else can write
    /// there. After a stop its end is enough: something it started that got
    /// away may hold its output open for ever.
    fn finish(
        &self,
        child: &mut Child,
        input: Option<&[u8]>,
        limit: Option<&Limit>,
    ) -> io::Result<Output> {
        let most = limit.map(|_| MOST_KEPT);
        let stdout = read(child.stdout.take(), most);
        let stderr = read(child.stderr.take(), most);
        // On a thread of its own, as one that never reads would hold it up.
        let written = child.stdin.take().zip(input).map(|(mut stdin, input)| {
            let input = input.to_vec();
            let (tell, done) = mpsc::channel();
            std::thread::spawn(move || tell.send(stdin.write_all(&input)));
            done
        });
        let status = match limit {
            Some(limit) => self.wait_until(child, limit)?,
            None => child.wait()?,
        };
        let ended = Instant::now();
        let all = |done: &mpsc::Receiver<io::Result<()>>| loop {
            match done.recv_timeout(LOOK_EVERY) {
                Ok(done) => return done,
                Err(mpsc::RecvTimeoutError::Timeout) if !self.lock().stopped => {
                    // What left the group can still hold the pipes open.
                    if limit.is_some() && ended.elapsed() >= DRAIN {
                        return Ok(());
                    }
                }
                Err(_) => return Err(stopped()),
            }
        };
        all(&stdout.done)?;
        all(&stderr.done)?;
        if let Some(written) = written {
            all(&written)?;
        }
        Ok(Output {
            status,
            stdout: stdout.so_far(),
            stderr: stderr.so_far(),
        })
    }

    /// Waits for `child` to end, and stops it when `limit` is up, which is an
    /// error. Either way what it started is stopped too.
    fn wait_until(&self, child: &mut Child, limit: &Limit) -> io::Result<ExitStatus> {
        let mut groups = BTreeSet::from([child.id()]);
        let mut looked = Instant::now();
        loop {
            if cfg!(not(windows)) && looked.elapsed() >= LOOK_FOR_STARTED {
                // While each still has its parent. Those that have gone are
                // forgotten: another process can get their number.
                groups = find_started(&mut groups);
                groups.insert(child.id());
                looked = Instant::now();
            }
            if let Some(status) = child.try_wait()? {
                self.end(child, &mut groups);
                return Ok(status);
            }
            if Instant::now() >= limit.until {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        limit.stopped.store(true, Ordering::SeqCst);
        self.end(child, &mut groups);
        let _ = child.kill();
        child.wait()?;
        let why = "it took longer than it was given";
        Err(io::Error::new(io::ErrorKind::TimedOut, why))
    }

    /// Ends `child` and all it started at once: Windows has no signal that
    /// asks.
    #[cfg(windows)]
    fn end(&self, child: &mut Child, _: &mut BTreeSet<u32>) {
        let family = self.lock().families.get(&child.id()).cloned();
        if let Some(family) = family {
            family.end(KILL_GRACE);
        }
    }

    /// Ends what runs in `groups`: asks, and kills what is left soon after.
    #[cfg(not(windows))]
    fn end(&self, child: &mut Child, groups: &mut BTreeSet<u32>) {
        let deadline = Instant::now() + LIMIT_GRACE;
        let own = child.id();
        let mut told = BTreeSet::new();
        loop {
            // Asked after, `child` is gone once it has ended.
            let _ = child.try_wait();
            let left = find_started(groups);
            // Those that have gone are forgotten here too.
            groups.clone_from(&left);
            {
                // A stop has to reach these as well.
                let mut running = self.lock();
                running.groups.retain(|g| *g == own || !told.contains(g));
                running.groups.extend(&left);
            }
            if left.is_empty() {
                return;
            }
            if Instant::now() >= deadline {
                signal(&left, "KILL");
                self.lock()
                    .groups
                    .retain(|g| *g == own || !left.contains(g));
                return;
            }
            let new: BTreeSet<u32> = left.difference(&told).copied().collect();
            if !new.is_empty() {
                signal(&new, "TERM");
                // One stopped at the terminal has to go on to hear it.
                signal(&new, "CONT");
                told.extend(new);
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }

    /// Stops the commands that run, with all they started, and lets no more
    /// start. Returns once they have gone, or have been killed, which on
    /// Windows is at once.
    pub fn stop(&self) {
        self.stop_within(STOP_GRACE);
    }

    #[cfg(windows)]
    fn stop_within(&self, _: Duration) {
        let families = {
            let mut running = self.lock();
            running.stopped = true;
            running.families.clone()
        };
        for family in families.values() {
            family.end(KILL_GRACE);
        }
    }

    #[cfg(not(windows))]
    fn stop_within(&self, grace: Duration) {
        let asked = {
            let mut running = self.lock();
            running.stopped = true;
            running.groups.clone()
        };
        if asked.is_empty() {
            return;
        }
        // What they started may be in groups of its own, and may outlive
        // whatever would have stopped it: a test runner, or a Spul. Look
        // before asking, while each process still has its parent.
        let mut groups = asked.clone();
        find_started(&mut groups);
        signal(&asked, "TERM");
        // One stopped at the terminal has to go on to hear it.
        signal(&asked, "CONT");
        let deadline = Instant::now() + grace;
        let mut told = asked.clone();
        loop {
            let left = find_started(&mut groups);
            if left.is_empty() {
                return;
            }
            if told.is_disjoint(&left) {
                // Whoever would have stopped these has gone.
                signal(&left, "TERM");
                told.extend(left);
            }
            if Instant::now() >= deadline {
                signal(&groups, "KILL");
                let deadline = Instant::now() + KILL_GRACE;
                while !find_started(&mut groups).is_empty() && Instant::now() < deadline {
                    std::thread::sleep(LOOK_EVERY);
                }
                return;
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "Spul is shutting down")
}

/// What a command says on one of its outputs.
struct Said {
    text: Arc<Mutex<Kept>>,
    /// Told once nothing can write there any more.
    done: mpsc::Receiver<io::Result<()>>,
}

impl Said {
    fn so_far(&self) -> Vec<u8> {
        let mut text = self.text.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = Kept {
            taken: true,
            ..Kept::default()
        };
        std::mem::replace(&mut *text, taken).all()
    }
}

/// The start of a text and its end, with what is between left out if it is
/// longer than `most`.
#[derive(Debug, Default)]
struct Kept {
    most: Option<usize>,
    start: Vec<u8>,
    end: VecDeque<u8>,
    left_out: usize,
    /// Nobody asks for more.
    taken: bool,
}

impl Kept {
    fn add(&mut self, part: &[u8]) {
        let Some(most) = self.most else {
            self.start.extend_from_slice(part);
            return;
        };
        let fits = part.len().min((most / 2).saturating_sub(self.start.len()));
        self.start.extend_from_slice(&part[..fits]);
        self.end.extend(&part[fits..]);
        let over = self.end.len().saturating_sub(most / 2);
        self.end.drain(..over);
        self.left_out += over;
    }

    fn all(self) -> Vec<u8> {
        let mut all = self.start;
        if self.left_out > 0 {
            let note = format!("\n[Spul left out {} bytes here]\n", self.left_out);
            all.extend(note.into_bytes());
        }
        all.extend(self.end);
        all
    }
}

/// Reads `from` to its end on a thread of its own, and keeps `most` of it.
fn read(from: Option<impl Read + Send + 'static>, most: Option<usize>) -> Said {
    let (tell, done) = mpsc::channel();
    let text = Arc::new(Mutex::new(Kept {
        most,
        ..Kept::default()
    }));
    let to = text.clone();
    std::thread::spawn(move || {
        let mut part = [0; 8192];
        let mut from = from;
        let read = loop {
            let Some(from) = from.as_mut() else {
                break Ok(());
            };
            match from.read(&mut part) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    let mut to = to.lock().unwrap_or_else(PoisonError::into_inner);
                    // What got away and still prints finds its pipe closed.
                    if to.taken {
                        break Ok(());
                    }
                    to.add(&part[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        let _ = tell.send(read);
    });
    Said { text, done }
}

/// Adds to `groups` those of every process that one in them started.
/// Gives those of them in which a process still runs; one that ended and
/// that its parent has not asked after does not.
fn find_started(groups: &mut BTreeSet<u32>) -> BTreeSet<u32> {
    let Some(running) = in_proc().or_else(in_ps) else {
        let reached = |g: &&u32| signal(&BTreeSet::from([**g]), "0");
        return groups.iter().filter(reached).copied().collect();
    };
    let group_of: BTreeMap<u32, u32> = running.iter().map(|(pid, _, g)| (*pid, *g)).collect();
    loop {
        let before = groups.len();
        for (_, parent, group) in &running {
            if group_of.get(parent).is_some_and(|g| groups.contains(g)) {
                groups.insert(*group);
            }
        }
        if groups.len() == before {
            break;
        }
    }
    let left = running.iter().map(|(_, _, group)| *group);
    left.filter(|group| groups.contains(group)).collect()
}

/// The number, parent and group of each process that runs, from Linux's
/// `/proc`: some containers have no `ps`.
fn in_proc() -> Option<Vec<(u32, u32, u32)>> {
    let mut running = Vec::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        // One that has ended since has none.
        let Ok(stat) = std::fs::read(entry.path().join("stat")) else {
            continue;
        };
        // After the name, which can hold anything, in brackets.
        let stat = String::from_utf8_lossy(&stat);
        let mut fields = stat.rsplit(')').next()?.split_whitespace();
        let ended = matches!(fields.next()?, "Z" | "X");
        let (parent, group) = (fields.next()?.parse().ok()?, fields.next()?.parse().ok()?);
        if !ended {
            running.push((pid, parent, group));
        }
    }
    (!running.is_empty()).then_some(running)
}

/// The same from `ps`.
fn in_ps() -> Option<Vec<(u32, u32, u32)>> {
    let ps = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,pgid=,stat="])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|ps| ps.status.success())?;
    let process = |line: &str| {
        let mut fields = line.split_whitespace();
        let mut number = || fields.next()?.parse::<u32>().ok();
        let process = (number()?, number()?, number()?);
        (!fields.next()?.starts_with('Z')).then_some(process)
    };
    let said = String::from_utf8_lossy(&ps.stdout);
    Some(said.lines().filter_map(process).collect())
}

/// Sends a signal to process groups with the shell's `kill` (the workspace
/// allows no `unsafe`, and some containers have no other `kill`). `0` sends
/// none and only asks. Whether it reached every one of them.
fn signal(groups: &BTreeSet<u32>, name: &str) -> bool {
    Command::new("sh")
        .args(["-c", r#"kill -s "$0" -- "$@""#, name])
        .args(groups.iter().map(|group| format!("-{group}")))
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
        assert_eq!(cut_off.to_string(), "Spul is shutting down");
        assert!(commands.output(&mut sh("true"), None).is_err());
        // A second stop has nothing to wait for.
        commands.stop();
    }

    #[test]
    fn a_command_past_its_limit_is_killed_with_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let run = |script: &str| commands.output(sh(script).current_dir(dir.path()), None);
        let start = Instant::now();
        let limited = commands.limit(Duration::from_millis(300));
        // Those it started would write the files well after the limit; the
        // second has a group of its own.
        let err = run(&format!(
            "(sleep 2; touch late) & {} & wait",
            alone("sleep 2; touch later")
        ))
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(2200));
        assert!(!dir.path().join("late").exists());
        assert!(!dir.path().join("later").exists());
        assert!(limited.stopped());
        drop(limited);
        assert_eq!(run("printf ok").unwrap().stdout, b"ok");
        let limited = commands.limit(Duration::from_secs(60));
        // What it leaves running is stopped too, and is not waited for.
        let start = Instant::now();
        let out = run("(sleep 2; touch left) & printf ok").unwrap();
        assert_eq!(out.stdout, b"ok");
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(2200));
        assert!(!dir.path().join("left").exists());
        assert!(!limited.stopped());
    }

    #[test]
    fn a_command_past_its_limit_can_clear_up_but_not_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let run = |script: &str| commands.output(sh(script).current_dir(dir.path()), None);
        let short = commands.limit(Duration::from_secs(1));
        run("trap 'touch cleared; exit' TERM; while :; do sleep 0.05; done").unwrap_err();
        assert!(dir.path().join("cleared").exists());
        let start = Instant::now();
        run("trap '' TERM; while :; do sleep 0.05; done").unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5));
        drop(short);
        let _limited = commands.limit(Duration::from_secs(60));
        // Nor does what it leaves running, which can clear up too.
        run("sh -c 'trap \"touch left; exit\" TERM; touch up; while :; do sleep 0.05; done' & while [ ! -e up ]; do sleep 0.01; done").unwrap();
        assert!(dir.path().join("left").exists());
    }

    #[test]
    fn a_command_with_a_limit_that_prints_without_end_is_kept_in_part() {
        let commands = Commands::default();
        let limited = commands.limit(Duration::from_secs(60));
        let out = commands
            .output(
                &mut sh("echo first; yes | head -c 50000000; echo last"),
                None,
            )
            .unwrap()
            .stdout;
        assert!(out.len() < MOST_KEPT + 100, "{}", out.len());
        assert!(out.starts_with(b"first\n") && out.ends_with(b"last\n"));
        assert!(String::from_utf8_lossy(&out).contains("[Spul left out"));
        drop(limited);
        // One without a limit is to be read whole.
        let out = commands.output(&mut sh("yes | head -c 50000000"), None);
        assert_eq!(out.unwrap().stdout.len(), 50_000_000);
    }

    #[test]
    fn what_got_away_cannot_print_for_ever() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("pid");
        let commands = Commands::default();
        let _limited = commands.limit(Duration::from_secs(60));
        let yes = alone(&format!("echo $$ > {}; exec yes", at.display()));
        // It leaves its group and its parent at once.
        let script = format!(
            "({yes} &); while [ ! -s {} ]; do sleep 0.01; done",
            at.display()
        );
        commands.output(&mut sh(&script), None).unwrap();
        let start = Instant::now();
        while runs(&at) {
            assert!(start.elapsed() < Duration::from_secs(5), "it still prints");
            std::thread::sleep(LOOK_EVERY);
        }
    }

    #[test]
    fn a_stop_reaches_what_a_command_with_a_limit_left_running() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("pid");
        let commands = Commands::default();
        let limited = commands.limit(Duration::from_secs(60));
        let running = commands.clone();
        let stubborn = alone(&format!(
            "trap \"\" TERM; echo $$ > {}; while :; do sleep 0.05; done",
            at.display()
        ));
        // Seen while its parent runs, which then ends.
        let script = format!("{stubborn} & sleep 1");
        let run = std::thread::spawn(move || running.output(&mut sh(&script), None));
        while commands.lock().groups.len() < 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
        commands.stop_within(Duration::from_millis(100));
        assert!(!runs(&at));
        assert!(run.join().unwrap().is_err());
        assert!(commands.lock().groups.is_empty());
        drop(limited);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn processes_are_found_with_and_without_ps() {
        let mut child = sh("sleep 20").spawn().unwrap();
        for all in [in_proc(), in_ps()] {
            let mut all = all.unwrap().into_iter();
            let (_, parent, _) = all.find(|(pid, ..)| *pid == child.id()).unwrap();
            assert_eq!(parent, std::process::id());
        }
        child.kill().unwrap();
        // Ended, though nobody has asked after it.
        while in_proc()
            .unwrap()
            .iter()
            .any(|(pid, ..)| *pid == child.id())
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        child.wait().unwrap();
    }

    /// A command that runs `script` in a group of its own.
    fn alone(script: &str) -> String {
        let python = "import os, sys; os.setpgid(0, 0); os.execvp('sh', ['sh', '-c', sys.argv[1]])";
        format!("python3 -c \"{python}\" '{script}'")
    }

    #[test]
    fn what_left_the_group_of_a_command_with_a_limit_is_killed_as_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let _limited = commands.limit(Duration::from_secs(60));
        let script = format!("{} & sleep 1; printf ok", alone("sleep 3; touch left"));
        let out = commands.output(sh(&script).current_dir(dir.path()), None);
        assert_eq!(out.unwrap().stdout, b"ok");
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!dir.path().join("left").exists());
    }

    #[test]
    fn what_a_command_with_a_limit_said_is_kept_though_something_holds_its_output() {
        let commands = Commands::default();
        let _limited = commands.limit(Duration::from_secs(60));
        // Gone from its group and its parent at once, so nothing finds it.
        let script = format!("({} &); echo said; sleep 0.05; exit 3", alone("sleep 4"));
        let out = commands.output(&mut sh(&script), None).unwrap();
        assert_eq!((&*out.stdout, out.status.code()), (&b"said\n"[..], Some(3)));
    }

    #[test]
    fn a_limit_holds_for_a_command_that_never_reads_its_input() {
        let commands = Commands::default();
        let limited = commands.limit(Duration::from_millis(300));
        let start = Instant::now();
        let input = vec![b'x'; 1 << 20];
        let err = commands.output(&mut sh("sleep 4"), Some(&input));
        assert_eq!(err.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(limited.stopped() && start.elapsed() < Duration::from_secs(3));
    }

    /// Whether the process a script named in the file `at` still runs.
    fn runs(at: &std::path::Path) -> bool {
        let pid = std::fs::read_to_string(at).unwrap();
        let ps = Command::new("ps")
            .args(["-o", "stat=", "-p", pid.trim()])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    #[test]
    fn a_stop_reaches_what_a_command_started_in_another_group() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("pid");
        let commands = Commands::default();
        let running = commands.clone();
        // Under `set -m` a background job has a group of its own. This one
        // ignores being asked, and holds the output open.
        let script = format!(
            "set -m; sh -c 'trap \"\" TERM; echo $$ > {0}.new; mv {0}.new {0}; while :; do sleep 1; done' & wait",
            at.display()
        );
        let run = std::thread::spawn(move || running.output(&mut sh(&script), None));
        while !at.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(runs(&at));
        commands.stop_within(Duration::from_millis(200));
        assert!(!runs(&at));
        assert!(run.join().unwrap().is_err());
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::path::Path;

    /// Writes `run.bat`, which does `script`, and `child.bat`, which makes
    /// the file `late` two seconds after it starts. The command that runs
    /// the first.
    fn bat(dir: &Path, script: &str) -> Command {
        let child = "@ping -n 3 127.0.0.1 >nul\r\n@echo x> \"%~dp0late\"\r\n";
        std::fs::write(dir.join("child.bat"), child).unwrap();
        let script = format!("@echo off\r\n{}\r\n", script.replace('\n', "\r\n"));
        std::fs::write(dir.join("run.bat"), script).unwrap();
        let mut cmd = Command::new(dir.join("run.bat"));
        cmd.current_dir(dir);
        cmd
    }

    const START: &str = "start /b cmd /c \"%~dp0child.bat\"";
    const LATE: Duration = Duration::from_secs(4);

    #[test]
    fn a_command_past_its_limit_ends_with_all_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let limited = commands.limit(Duration::from_secs(1));
        let script = format!("{START}\nping -n 60 127.0.0.1 >nul");
        let start = Instant::now();
        let err = commands
            .output(&mut bat(dir.path(), &script), None)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(20));
        assert!(limited.stopped());
        std::thread::sleep(LATE);
        assert!(!dir.path().join("late").exists());
    }

    #[test]
    fn what_a_command_leaves_running_ends_with_it_only_if_it_had_a_limit() {
        let commands = Commands::default();
        // PowerShell starts one that does not hold its output open.
        let script = "powershell -NoProfile -Command \"Start-Process -WindowStyle Hidden \
                      -FilePath '%~dp0child.bat'\"\necho ok";
        for limit in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let limited = limit.then(|| commands.limit(Duration::from_secs(60)));
            let out = commands.output(&mut bat(dir.path(), script), None).unwrap();
            assert_eq!(out.stdout, b"ok\r\n");
            drop(limited);
            std::thread::sleep(LATE);
            assert_eq!(dir.path().join("late").exists(), !limit);
        }
    }

    #[test]
    fn a_stop_ends_what_runs_with_all_it_started_and_lets_nothing_start() {
        let dir = tempfile::tempdir().unwrap();
        let commands = Commands::default();
        let running = commands.clone();
        let script = format!("{START}\necho x> up\nping -n 60 127.0.0.1 >nul");
        let mut cmd = bat(dir.path(), &script);
        let run = std::thread::spawn(move || running.output(&mut cmd, None));
        while !dir.path().join("up").exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        commands.stop();
        let cut_off = run.join().unwrap().unwrap_err();
        assert_eq!(cut_off.to_string(), "Spul is shutting down");
        assert!(commands.output(&mut bat(dir.path(), ""), None).is_err());
        std::thread::sleep(LATE);
        assert!(!dir.path().join("late").exists());
    }
}
