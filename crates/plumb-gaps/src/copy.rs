//! A copy of the repository to corrupt, so the working tree is never
//! touched: nothing a person or a watcher sees changes, and nothing is left
//! behind if Plumb stops half way.

use std::{
    cell::Cell,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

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
const MOST_BYTES: u64 = 2 << 30;

/// A copy of a repository, removed when dropped.
pub struct Copy {
    dir: tempfile::TempDir,
    root: PathBuf,
    /// The date of the last file written over.
    last: Cell<SystemTime>,
}

impl Copy {
    /// Copies the working tree at `root` as it is: sources, build output and
    /// Python environments, as a build may write to them. Installed npm
    /// packages are linked. Cargo's `target` is left out: it is large, and
    /// only Rust builds read it.
    pub fn of(root: &Path) -> ToolResult<Copy> {
        let dir = tempfile::Builder::new()
            .prefix("plumb-gaps-")
            .tempdir()
            .map_err(|e| io(&std::env::temp_dir(), &e))?;
        // Tools report the real path, on macOS a longer one.
        let to = fs::canonicalize(dir.path()).map_err(|e| io(dir.path(), &e))?;
        let from = fs::canonicalize(root).map_err(|e| io(root, &e))?;
        let mut copying = Copying {
            to: to.clone(),
            places: vec![(from.clone(), to.clone())],
            bytes: 0,
        };
        // Tools may have written the root down as it was given.
        if root.is_absolute() && root != from {
            copying.places.push((root.to_path_buf(), to.clone()));
        }
        copying.dir(&from, &to)?;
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

struct Copying {
    to: PathBuf,
    /// What is copied, and where to: the repository, and each Python
    /// environment outside it that it links to.
    places: Vec<(PathBuf, PathBuf)>,
    bytes: u64,
}

impl Copying {
    fn dir(&mut self, from: &Path, to: &Path) -> ToolResult<()> {
        let environment = from.join("pyvenv.cfg").is_file();
        for entry in entries(from)? {
            let (path, name) = (entry.path(), entry.file_name());
            // The temporary directory may be inside the repository.
            if SKIP.iter().any(|s| name == OsStr::new(s))
                || is_cargo_output(&path)
                || path == self.to
            {
                continue;
            }
            let (at, kind) = (to.join(&name), kind(&entry)?);
            if kind.is_symlink() && !path.join("pyvenv.cfg").is_file() {
                self.link(&path, &at)?;
            } else if path.is_dir() {
                // A link to a Python environment is followed: a build may
                // write to one.
                make(&at)?;
                if kind.is_symlink() {
                    let real = fs::canonicalize(&path).map_err(|e| io(&path, &e))?;
                    self.places.push((real, at.clone()));
                }
                if name == "node_modules" {
                    self.packages(&path, &at)?;
                } else {
                    self.dir(&path, &at)?;
                }
            } else if kind.is_file() {
                self.file(&path, &at)?;
            }
        }
        if environment {
            self.lead_to_copy(to)?;
        }
        Ok(())
    }

    fn file(&mut self, from: &Path, to: &Path) -> ToolResult<()> {
        self.bytes += fs::copy(from, to).map_err(|e| io(from, &e))?;
        if self.bytes > MOST_BYTES {
            return Err(ToolError::Internal(
                "the repository is too large to copy".into(),
            ));
        }
        Ok(())
    }

    /// Links each package of a `node_modules`. A workspace's own packages
    /// are links there, which lead to the copy from it. Directories tools
    /// keep there for themselves, such as `.cache`, are left out.
    fn packages(&mut self, from: &Path, to: &Path) -> ToolResult<()> {
        for entry in entries(from)? {
            let (path, at) = (entry.path(), to.join(entry.file_name()));
            let kind = kind(&entry)?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_symlink() {
                self.link(&path, &at)?;
            } else if kind.is_file() {
                self.file(&path, &at)?;
            } else if name.starts_with('@') || name == ".bin" {
                make(&at)?;
                self.packages(&path, &at)?;
            } else if name == ".pnpm" || !name.starts_with('.') {
                symlink(&path, &at)?;
            }
        }
        Ok(())
    }

    /// The link at `path` again at `at`: to the same place in the copy if it
    /// leads to something copied, else to where it leads.
    fn link(&self, path: &Path, at: &Path) -> ToolResult<()> {
        let to = fs::read_link(path).map_err(|e| io(path, &e))?;
        // One step only: what it leads to may be a link as well.
        let next = path.parent().unwrap_or(path).join(&to);
        let real = |p: &Path| Some(fs::canonicalize(p.parent()?).ok()?.join(p.file_name()?));
        let next = real(&next).or_else(|| fs::canonicalize(&next).ok());
        let Some(next) = next else {
            // It leads nowhere, and still does.
            return symlink(&to, at);
        };
        let inside = |(from, copy): &(PathBuf, PathBuf)| {
            let rest = next.strip_prefix(from).ok()?;
            Some(copy.join(rest))
        };
        match self.places.iter().find_map(inside) {
            Some(_) if to.is_relative() => symlink(&to, at),
            Some(copied) => symlink(&copied, at),
            None => symlink(&next, at),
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

/// `text` with each path into one of `places` leading to its copy. A path
/// that only starts with the same letters, `/x/app-lib` for `/x/app`, is
/// another place.
fn moved(text: &str, places: &[(PathBuf, PathBuf)]) -> String {
    let places: Vec<_> = places
        .iter()
        .map(|(from, to)| (from.to_string_lossy(), to.to_string_lossy()))
        .collect();
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let here = places.iter().find(|(from, _)| {
            rest.strip_prefix(&**from).is_some_and(|after| {
                let goes_on = |c: char| c.is_alphanumeric() || "-_.".contains(c);
                !after.starts_with(goes_on)
            })
        });
        match here {
            Some((from, to)) => {
                out.push_str(to);
                rest = &rest[from.len()..];
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// Whether `dir` is where cargo builds: it marks it as a cache.
fn is_cargo_output(dir: &Path) -> bool {
    dir.file_name() == Some(OsStr::new("target"))
        && (dir.join("CACHEDIR.TAG").is_file() || dir.join("plumb").is_dir())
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
