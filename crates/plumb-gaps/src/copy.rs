//! A copy of the repository to corrupt, so the working tree is never
//! touched: nothing a person or a watcher sees changes.
//!
//! What builds and tests write in the copy stays there: installed packages
//! are copied, and so is what a link outside the repository leads to. Only
//! a Python environment keeps such links, which lead to its interpreter.
//!
//! The copy is removed when dropped. One left by a Plumb that was killed is
//! removed when the next is made, once it is too old to be in use.

use std::{
    cell::Cell,
    ffi::OsStr,
    fs,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use plumb_build::moved;
use plumb_protocol::tool::{ToolError, ToolResult};

/// Left out at any depth: history, and what is only a cache.
const SKIP: &[&str] = &[
    ".git",
    ".hg",
    ".jj",
    ".svn",
    "__pycache__",
    ".pytest_cache",
    ".plumb",
];

/// What a copy may take: past it the repository holds data, not code.
const MOST_BYTES: u64 = 4 << 30;
/// How many files and directories it may have.
const MOST_ENTRIES: usize = 1_000_000;

const PREFIX: &str = "plumb-gaps-";
/// No check takes this long, so a copy this old was left behind.
const LEFT_BEHIND: Duration = Duration::from_secs(3600);

/// A copy of a repository, removed when dropped.
pub struct Copy {
    dir: tempfile::TempDir,
    root: PathBuf,
    /// The date of the last file written over.
    last: Cell<SystemTime>,
}

impl Copy {
    /// Copies the working tree at `root` as it is: sources, build output,
    /// installed packages and Python environments, as a build may write to
    /// them. Cargo's `target` is left out: it is large, and only Rust
    /// builds read it. An error once it is `until`.
    pub fn of(root: &Path, until: Instant) -> ToolResult<Copy> {
        let temp = std::env::temp_dir();
        remove_left_behind(&temp);
        let mut builder = tempfile::Builder::new();
        builder.prefix(PREFIX);
        // Others may not read here what they cannot read there.
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let dir = builder.tempdir().map_err(|e| io(&temp, &e))?;
        // Tools report the real path, on macOS a longer one.
        let to = fs::canonicalize(dir.path()).map_err(|e| io(dir.path(), &e))?;
        let from = fs::canonicalize(root).map_err(|e| io(root, &e))?;
        if to.starts_with(&from) {
            // Tools that look upwards, as git does, would find it.
            return Err(ToolError::Internal(
                "the temporary directory is inside it".into(),
            ));
        }
        let mut copying = Copying {
            places: vec![(from.clone(), to.clone())],
            bytes: 0,
            entries: 0,
            until,
        };
        // Tools may have written the root down as it was given.
        if root.is_absolute() && root != from {
            copying.places.push((root.to_path_buf(), to.clone()));
        }
        copying.dir(&from, &to, false)?;
        Ok(Copy {
            dir,
            root: to,
            last: Cell::new(SystemTime::now()),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `text` with the copy's own place, new each time, left out.
    pub fn unplaced(&self, text: &str) -> String {
        let text = text.replace(&*self.root.to_string_lossy(), ".");
        text.replace(&*self.dir.path().to_string_lossy(), ".")
    }

    /// What the file at `path`, relative to the root, holds. An error if it
    /// is a link that leads out of the copy: to write there would change
    /// something that is not a copy.
    pub fn read(&self, path: &str) -> ToolResult<String> {
        let at = self.root.join(path);
        let real = fs::canonicalize(&at).map_err(|e| io(&at, &e))?;
        if !real.starts_with(&self.root) {
            return Err(ToolError::Internal(format!(
                "{path} leads outside the repository"
            )));
        }
        fs::read_to_string(&at).map_err(|e| io(&at, &e))
    }

    /// Writes `text` over the file at `path`, relative to the root, once
    /// [`Copy::read`] has read it. Each
    /// write is dated at least two seconds after the one before, as Python
    /// tells a changed file by its size and the second it changed in, and
    /// never in the past, as others tell it by being newer than a build.
    pub fn write(&self, path: &str, text: &str) -> ToolResult<()> {
        let at = self.root.join(path);
        let write = || {
            let mut mode = fs::metadata(&at)?.permissions();
            if mode.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                mode.set_readonly(false);
                fs::set_permissions(&at, mode)?;
            }
            fs::write(&at, text)?;
            let date = SystemTime::now().max(self.last.get() + Duration::from_secs(2));
            self.last.set(date);
            fs::File::options()
                .write(true)
                .open(&at)?
                .set_modified(date)
        };
        write().map_err(|e| io(&at, &e))
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        remove(self.dir.path());
    }
}

/// Removes the directory at `dir`, also where a test made part of it
/// read-only.
fn remove(dir: &Path) {
    if fs::remove_dir_all(dir).is_ok() {
        return;
    }
    let mut todo = vec![dir.to_path_buf()];
    while let Some(dir) = todo.pop() {
        #[cfg(unix)]
        let _ = fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
        todo.extend(
            entries
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path()),
        );
    }
    let _ = fs::remove_dir_all(dir);
}

fn remove_left_behind(temp: &Path) {
    for entry in fs::read_dir(temp).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(PREFIX);
        // Not through a link.
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        let old = || {
            let made = entry.metadata().and_then(|m| m.modified()).ok()?;
            made.elapsed().ok()
        };
        if ours && is_dir && old().is_some_and(|age| age > LEFT_BEHIND) {
            remove(&entry.path());
        }
    }
}

struct Copying {
    /// What is copied, and where to: the repository, and each directory
    /// outside it that it links to.
    places: Vec<(PathBuf, PathBuf)>,
    bytes: u64,
    entries: usize,
    until: Instant,
}

impl Copying {
    /// Copies what is in `from` to `to`, which is in a Python environment if
    /// `kept` says so.
    fn dir(&mut self, from: &Path, to: &Path, kept: bool) -> ToolResult<()> {
        let environment = from.join("pyvenv.cfg").is_file();
        let packages = from.file_name() == Some(OsStr::new("node_modules"));
        for entry in entries(from)? {
            let (path, name) = (entry.path(), entry.file_name());
            if SKIP.iter().any(|s| name == OsStr::new(s))
                || is_cargo_output(&path)
                || packages && name == ".cache"
            {
                continue;
            }
            self.count(0)?;
            let (at, kind) = (to.join(&name), kind(&entry)?);
            if kind.is_symlink() {
                self.link(&path, &at, kept || environment)?;
            } else if kind.is_dir() {
                make(&at)?;
                self.dir(&path, &at, kept || environment)?;
            } else if kind.is_file() {
                self.file(&path, &at)?;
            }
        }
        if environment {
            self.lead_to_copy(to)?;
        }
        Ok(())
    }

    /// Counts one more entry of `bytes`, before it is copied.
    fn count(&mut self, bytes: u64) -> ToolResult<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        self.entries += 1;
        let too = if self.bytes > MOST_BYTES || self.entries > MOST_ENTRIES {
            "it is too large"
        } else if Instant::now() >= self.until {
            "it takes too long"
        } else {
            return Ok(());
        };
        Err(ToolError::Internal(too.into()))
    }

    fn file(&mut self, from: &Path, to: &Path) -> ToolResult<()> {
        self.count(fs::metadata(from).map_err(|e| io(from, &e))?.len())?;
        fs::copy(from, to).map_err(|e| io(from, &e))?;
        Ok(())
    }

    /// The link at `path` again at `at`: to the same place in the copy if it
    /// leads to something copied. Else what it leads to is copied there,
    /// unless it is `kept`.
    fn link(&mut self, path: &Path, at: &Path, kept: bool) -> ToolResult<()> {
        let to = fs::read_link(path).map_err(|e| io(path, &e))?;
        // One step only: what it leads to may be a link as well.
        let next = path.parent().unwrap_or(path).join(&to);
        let real = |p: &Path| Some(fs::canonicalize(p.parent()?).ok()?.join(p.file_name()?));
        let next = real(&next).or_else(|| fs::canonicalize(&next).ok());
        let Some(next) = next else {
            // It leads nowhere, and still does, but not into the original.
            let text = to.to_string_lossy();
            return symlink(Path::new(&moved(&text, &self.places)), at);
        };
        let inside = |(from, copy): &(PathBuf, PathBuf)| {
            let rest = next.strip_prefix(from).ok()?;
            Some(copy.join(rest))
        };
        if let Some(copied) = self.places.iter().find_map(inside) {
            let same = to.is_relative() && plain(&at.parent().unwrap_or(at).join(&to)) == copied;
            return symlink(if same { &to } else { &copied }, at);
        }
        let Ok(there) = fs::metadata(path) else {
            return symlink(&next, at);
        };
        if there.is_dir() && (!kept || path.join("pyvenv.cfg").is_file()) {
            let real = fs::canonicalize(path).map_err(|e| io(path, &e))?;
            if self.places.iter().any(|(from, _)| from.starts_with(&real)) {
                let why = format!("{} leads to what it is in", path.display());
                return Err(ToolError::Internal(why));
            }
            self.places.push((real.clone(), at.to_path_buf()));
            make(at)?;
            self.dir(&real, at, kept)
        } else if there.is_file() && !kept {
            self.file(path, at)
        } else {
            symlink(&next, at)
        }
    }

    /// A Python environment names its own place, and that of projects
    /// installed editable, in its scripts and path files. In the copy they
    /// are to name the copy, or its tests would import the original.
    fn lead_to_copy(&self, environment: &Path) -> ToolResult<()> {
        let mut todo = vec![environment.to_path_buf()];
        while let Some(dir) = todo.pop() {
            let is = |name: &str| dir.file_name().is_some_and(|n| n == name);
            let (scripts, packages) = (is("bin") || is("Scripts"), is("site-packages"));
            for entry in entries(&dir)? {
                let (path, kind) = (entry.path(), kind(&entry)?);
                let name = entry.file_name();
                let name = name.to_string_lossy();
                // Nothing under a package names either.
                let on_the_way = matches!(
                    &*name,
                    "bin" | "Scripts" | "lib" | "lib64" | "Lib" | "site-packages"
                ) || name.starts_with("python");
                if kind.is_dir() && on_the_way {
                    todo.push(path);
                // A module that stands alone there may be what an editable
                // install finds its project with.
                } else if kind.is_file()
                    && (scripts
                        || packages
                            && [".pth", ".py", ".egg-link"]
                                .iter()
                                .any(|end| name.ends_with(end)))
                {
                    self.rename_root(&path)?;
                }
            }
        }
        Ok(())
    }

    fn rename_root(&self, path: &Path) -> ToolResult<()> {
        // Not text: an interpreter, which names no project.
        let Ok(text) = fs::read_to_string(path) else {
            return Ok(());
        };
        let renamed = moved(&text, &self.places);
        if renamed != text {
            fs::write(path, renamed).map_err(|e| io(path, &e))?;
        }
        Ok(())
    }
}

/// Whether `dir` is where cargo builds: it marks it as a cache.
fn is_cargo_output(dir: &Path) -> bool {
    dir.file_name() == Some(OsStr::new("target"))
        && (dir.join("CACHEDIR.TAG").is_file() || dir.join("plumb").is_dir())
}

/// `path` with each `..` taken with what is before it.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

#[cfg(unix)]
fn symlink(target: &Path, at: &Path) -> ToolResult<()> {
    std::os::unix::fs::symlink(target, at).map_err(|e| io(at, &e))
}

#[cfg(not(unix))]
fn symlink(_: &Path, at: &Path) -> ToolResult<()> {
    let e = std::io::Error::from(std::io::ErrorKind::Unsupported);
    Err(io(at, &e))
}

fn entries(dir: &Path) -> ToolResult<Vec<fs::DirEntry>> {
    fs::read_dir(dir)
        .and_then(Iterator::collect)
        .map_err(|e| io(dir, &e))
}

fn kind(entry: &fs::DirEntry) -> ToolResult<fs::FileType> {
    entry.file_type().map_err(|e| io(&entry.path(), &e))
}

fn make(dir: &Path) -> ToolResult<()> {
    fs::create_dir(dir).map_err(|e| io(dir, &e))
}

fn io(path: &Path, e: &std::io::Error) -> ToolError {
    ToolError::Internal(format!("{}: {e}", path.display()))
}
