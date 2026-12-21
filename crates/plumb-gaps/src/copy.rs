//! A copy of the repository to corrupt, so the working tree is never
//! touched: nothing a person or a watcher sees changes, and nothing is left
//! behind if Plumb stops half way.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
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

/// A copy of a repository, removed when dropped.
pub struct Copy {
    dir: tempfile::TempDir,
}

impl Copy {
    /// Copies the working tree at `root` as it is: sources, build output and
    /// Python environments, which a build may write to. Installed npm
    /// packages are linked, as nothing writes to them. Cargo's `target` is
    /// left out: it is large, and only Rust builds read it.
    pub fn of(root: &Path) -> ToolResult<Copy> {
        let dir = tempfile::Builder::new()
            .prefix("plumb-gaps-")
            .tempdir()
            .map_err(|e| io(&std::env::temp_dir(), &e))?;
        // Tools report the real path, on macOS a longer one.
        let root = fs::canonicalize(root).map_err(|e| io(root, &e))?;
        copy_dir(&root, dir.path())?;
        Ok(Copy { dir })
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    /// Writes `text` over the file at `path`, relative to the root.
    pub fn write(&self, path: &str, text: &str) -> ToolResult<()> {
        let at = self.root().join(path);
        fs::write(&at, text).map_err(|e| io(&at, &e))
    }
}

fn copy_dir(from: &Path, to: &Path) -> ToolResult<()> {
    for entry in entries(from)? {
        let (path, name) = (entry.path(), entry.file_name());
        if SKIP.iter().any(|s| name == OsStr::new(s)) || is_cargo_output(&path) {
            continue;
        }
        let (at, kind) = (to.join(&name), kind(&entry)?);
        if kind.is_symlink() {
            link_again(&path, &at)?;
        } else if kind.is_dir() {
            make(&at)?;
            if name == "node_modules" {
                link_packages(&path, &at)?;
            } else {
                copy_dir(&path, &at)?;
            }
        } else if kind.is_file() {
            fs::copy(&path, &at).map_err(|e| io(&path, &e))?;
        }
    }
    Ok(())
}

/// Whether `dir` is where cargo builds: it marks it as a cache.
fn is_cargo_output(dir: &Path) -> bool {
    dir.file_name() == Some(OsStr::new("target"))
        && (dir.join("CACHEDIR.TAG").is_file() || dir.join("plumb").is_dir())
}

/// Links each package of a `node_modules`. A workspace's own packages are
/// relative links there, and stay so: in the copy they lead to the copy.
fn link_packages(from: &Path, to: &Path) -> ToolResult<()> {
    for entry in entries(from)? {
        let (path, at) = (entry.path(), to.join(entry.file_name()));
        let kind = kind(&entry)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_symlink() {
            link_again(&path, &at)?;
        } else if kind.is_dir() && (name.starts_with('@') || name == ".bin") {
            make(&at)?;
            link_packages(&path, &at)?;
        } else if kind.is_file() {
            fs::copy(&path, &at).map_err(|e| io(&path, &e))?;
        } else {
            symlink(&path, &at)?;
        }
    }
    Ok(())
}

/// The same link: a relative one leads to the same place in the copy.
fn link_again(path: &Path, at: &Path) -> ToolResult<()> {
    symlink(&fs::read_link(path).map_err(|e| io(path, &e))?, at)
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

fn make(dir: &PathBuf) -> ToolResult<()> {
    fs::create_dir(dir).map_err(|e| io(dir, &e))
}

fn io(path: &Path, e: &std::io::Error) -> ToolError {
    ToolError::Internal(format!("copy the repository: {}: {e}", path.display()))
}
