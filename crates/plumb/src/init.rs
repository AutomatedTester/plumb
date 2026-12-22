//! `plumb init`: writes Plumb's skills, subagents and AGENTS.md block into
//! a repository. `spec/skills.md` says what it may touch.
//!
//! Everything is worked out before anything is written, so an error leaves
//! the repository as it was.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use clap::ValueEnum;
use plumb_protocol::skills::BLOCK_MARKERS;
use plumb_skills::{is_ours, Library};

use crate::{BAD_REQUEST, FAIL, TOOL_ERROR};

/// Whose files `plumb init` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Agents {
    /// Skills in .agents/skills, which most agents read.
    Agents,
    /// Skills and subagents in .claude, and a pointer in CLAUDE.md.
    Claude,
}

#[derive(Debug, PartialEq)]
enum Change {
    /// A new file.
    Write(Vec<u8>),
    /// New contents for a file that is there.
    Update(Vec<u8>),
    Remove,
}

/// What a run would do, each path from the root with `/` between its parts.
#[derive(Default)]
struct Plan {
    changes: Vec<(String, Change)>,
    /// Files a person wrote or changed where Plumb has one.
    kept: Vec<String>,
    errors: Vec<String>,
    /// Where each path planned so far really is: two names may be links to
    /// one file.
    seen: Vec<PathBuf>,
}

/// Writes what changed and gives the exit code: 0, or with `check`, which
/// only says what would change, 1 if anything would. 2 when a file cannot
/// be changed without losing something of a person's, 3 when one cannot be
/// read or written.
pub fn init(root: &Path, agents: Option<Vec<Agents>>, check: bool) -> u8 {
    let library = Library::shipped();
    let agents = agents.unwrap_or_else(|| {
        let mut found = vec![Agents::Agents];
        if root.join(".claude").is_dir() {
            found.push(Agents::Claude);
        }
        found
    });
    let plan = match plan(root, &agents, library) {
        Ok(plan) => plan,
        Err((path, e)) => {
            eprintln!("plumb: cannot read {path}: {e}");
            return TOOL_ERROR;
        }
    };
    if !plan.errors.is_empty() {
        for error in &plan.errors {
            eprintln!("plumb: {error}");
        }
        eprintln!("plumb: nothing was written");
        return BAD_REQUEST;
    }
    for (path, change) in &plan.changes {
        if !check {
            if let Err(e) = apply(root, path, change) {
                eprintln!("plumb: cannot write {path}: {e}");
                return TOOL_ERROR;
            }
        }
        let (did, would) = match change {
            Change::Write(_) => ("wrote", "write"),
            Change::Update(_) => ("changed", "change"),
            Change::Remove => ("removed", "remove"),
        };
        if check {
            println!("would {would} {path}");
        } else {
            println!("{did} {path}");
        }
    }
    for path in &plan.kept {
        println!("kept {path}: it is not as Plumb wrote it. Delete it to get Plumb's");
    }
    if plan.changes.is_empty() {
        println!("nothing to change");
    }
    if !agents.contains(&Agents::Claude) && !library.subagents.is_empty() {
        println!(
            "left out the subagents: only Claude Code can hold them to their capabilities. Add \
             them with --agents agents,claude"
        );
    }
    if check && !plan.changes.is_empty() {
        FAIL
    } else {
        0
    }
}

fn plan(root: &Path, agents: &[Agents], library: &Library) -> Result<Plan, (String, io::Error)> {
    let mut plan = Plan::default();
    if let Some(at) = plan.place(root, "AGENTS.md") {
        plan.block("AGENTS.md", &at, &library.block, None)?;
    }
    if agents.contains(&Agents::Agents) {
        plan.skills(root, ".agents/skills", library)?;
    }
    if agents.contains(&Agents::Claude) {
        plan.skills(root, ".claude/skills", library)?;
        let files: Vec<(String, &str)> = library
            .subagents
            .iter()
            .map(|s| (format!(".claude/agents/{}.md", s.name), s.claude.as_str()))
            .collect();
        for (path, text) in &files {
            plan.file(root, path, text)?;
        }
        for name in names(root, ".claude/agents")? {
            let path = format!(".claude/agents/{name}");
            if name.ends_with(".md") && !files.iter().any(|(p, _)| *p == path) {
                plan.gone(root, &path)?;
            }
        }
        // A file that is not there or is AGENTS.md itself needs no pointer.
        if fs::symlink_metadata(root.join("CLAUDE.md")).is_ok() {
            if let Some(at) = plan.place(root, "CLAUDE.md") {
                let [begin, end] = BLOCK_MARKERS;
                let pointer = format!("{begin}\n{POINTER}\n{end}\n");
                plan.block("CLAUDE.md", &at, &pointer, Some(POINTER))?;
            }
        }
    }
    Ok(plan)
}

/// What has Claude Code read AGENTS.md.
const POINTER: &str = "@AGENTS.md";

impl Plan {
    /// Where `path` really is, or `None` if it is not to be written: it is
    /// outside the repository, which is an error, or already planned.
    fn place(&mut self, root: &Path, path: &str) -> Option<PathBuf> {
        let Some(real) = real(root, path) else {
            self.errors.push(format!(
                "{path} leads out of the repository through a link, or to nothing"
            ));
            return None;
        };
        if self.seen.contains(&real) {
            return None;
        }
        self.seen.push(real.clone());
        Some(real)
    }

    /// Adds `block` to the file at `at`, or puts it in place of the one
    /// there. A file with no block that has the line `unless` needs none.
    fn block(
        &mut self,
        path: &str,
        at: &Path,
        block: &str,
        unless: Option<&str>,
    ) -> Result<(), (String, io::Error)> {
        let Some(old) = contents(at).map_err(|e| (path.to_string(), e))? else {
            self.changes
                .push((path.into(), Change::Write(block.into())));
            return Ok(());
        };
        match with_block(&old, block, unless) {
            Ok(new) if new == old => {}
            Ok(new) => self.changes.push((path.into(), Change::Update(new))),
            Err(why) => self.errors.push(format!("{path} {why}")),
        }
        Ok(())
    }

    /// The skills in `dir`, and those Plumb no longer ships.
    fn skills(
        &mut self,
        root: &Path,
        dir: &str,
        library: &Library,
    ) -> Result<(), (String, io::Error)> {
        for skill in &library.skills {
            self.file(root, &format!("{dir}/{}/SKILL.md", skill.name), &skill.file)?;
        }
        for name in names(root, dir)? {
            if !library.skills.iter().any(|s| s.name == name) {
                self.gone(root, &format!("{dir}/{name}/SKILL.md"))?;
            }
        }
        Ok(())
    }

    /// A file that is all Plumb's, unless a person made it theirs.
    fn file(&mut self, root: &Path, path: &str, text: &str) -> Result<(), (String, io::Error)> {
        let Some(at) = self.place(root, path) else {
            return Ok(());
        };
        let change = match contents(&at).map_err(|e| (path.to_string(), e))? {
            None => Change::Write(text.into()),
            Some(old) => match String::from_utf8(old) {
                Ok(old) if is_ours(&old) => {
                    // Git may have changed only its line endings.
                    if old.replace("\r\n", "\n") == text {
                        return Ok(());
                    }
                    Change::Update(text.into())
                }
                _ => {
                    self.kept.push(path.into());
                    return Ok(());
                }
            },
        };
        self.changes.push((path.into(), change));
        Ok(())
    }

    /// A file named as Plumb's are that Plumb does not ship: removed if it
    /// is as Plumb wrote it.
    fn gone(&mut self, root: &Path, path: &str) -> Result<(), (String, io::Error)> {
        // A link is a person's, wherever it leads.
        let inside = real(root, path).is_some_and(|at| !self.seen.contains(&at));
        let link = fs::symlink_metadata(root.join(path)).is_ok_and(|m| m.is_symlink());
        if !inside || link {
            return Ok(());
        }
        let old = contents(&root.join(path)).map_err(|e| (path.to_string(), e))?;
        if old
            .and_then(|old| String::from_utf8(old).ok())
            .is_some_and(|old| is_ours(&old))
        {
            self.changes.push((path.into(), Change::Remove));
        }
        Ok(())
    }
}

/// `old` with `block` as its one block. Everything outside it is kept as
/// it is.
fn with_block(old: &[u8], block: &str, unless: Option<&str>) -> Result<Vec<u8>, String> {
    let [begin, end] = BLOCK_MARKERS;
    // Each marker's line: which one, and where it starts and ends.
    let mut found: Vec<(&str, usize, usize)> = Vec::new();
    let mut told = false;
    let mut at = 0;
    for line in old.split_inclusive(|b| *b == b'\n') {
        let start = at;
        at += line.len();
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        for marker in [begin, end] {
            if text == marker.as_bytes() {
                found.push((marker, start, at));
            }
        }
        told |= unless.is_some_and(|line| text.trim_ascii() == line.as_bytes());
    }
    let first = old.iter().position(|b| *b == b'\n');
    let crlf = first.is_some_and(|i| i > 0 && old[i - 1] == b'\r');
    let eol = if crlf { "\r\n" } else { "\n" };
    let block = block.replace('\n', eol);
    match found[..] {
        [] if told => Ok(old.to_vec()),
        [] => {
            let mut new = old.to_vec();
            if !old.is_empty() && !old.ends_with(b"\n") {
                new.extend(eol.bytes());
            }
            let blank = format!("{eol}{eol}");
            if !new.is_empty() && !new.ends_with(blank.as_bytes()) {
                new.extend(eol.bytes());
            }
            new.extend(block.bytes());
            Ok(new)
        }
        [(a, start, _), (b, _, stop)] if a == begin && b == end => {
            // Its last line ends the file as the old one did.
            let block = if old[..stop].ends_with(b"\n") {
                block.as_str()
            } else {
                block.trim_end()
            };
            Ok([&old[..start], block.as_bytes(), &old[stop..]].concat())
        }
        _ => Err(format!(
            "needs one {begin} line and one {end} line after it, or neither: fix them, then run \
             plumb init again"
        )),
    }
}

/// Where `path` really is, following links, if that is in the repository.
/// What is not there yet is where it would be made.
fn real(root: &Path, path: &str) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let mut at = root.clone();
    for part in Path::new(path).components() {
        let Component::Normal(part) = part else {
            return None;
        };
        at.push(part);
        // A link to nothing is there, but leads nowhere that can be told.
        if fs::symlink_metadata(&at).is_ok() {
            at = at.canonicalize().ok()?;
        }
    }
    at.starts_with(&root).then_some(at)
}

/// What the file holds; `None` if it is not there.
fn contents(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// What in `dir` is named as Plumb's are, in order.
fn names(root: &Path, dir: &str) -> Result<Vec<String>, (String, io::Error)> {
    let entries = match fs::read_dir(root.join(dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err((dir.into(), e)),
    };
    let mut found: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("plumb-"))
        .collect();
    found.sort();
    Ok(found)
}

fn apply(root: &Path, path: &str, change: &Change) -> io::Result<()> {
    let at = root.join(path);
    match change {
        Change::Write(bytes) | Change::Update(bytes) => {
            if let Some(dir) = at.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(at, bytes)
        }
        Change::Remove => {
            fs::remove_file(&at)?;
            // A skill's folder goes with it, unless it holds more: removing
            // a folder that is not empty fails.
            if path.ends_with("/SKILL.md") {
                if let Some(dir) = at.parent() {
                    let _ = fs::remove_dir(dir);
                }
            }
            Ok(())
        }
    }
}
