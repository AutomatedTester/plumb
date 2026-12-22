//! Leading what runs in a copy of a repository to the copy, where the
//! environment names the original.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

/// Lists of directories, each led only where it was copied: the original's
/// `target` is not, and may hold a tool that is needed.
const LISTS: [&str; 4] = ["PATH", "VIRTUAL_ENV", "PYTHONPATH", "NODE_PATH"];

/// From a repository to its copy.
#[derive(Debug)]
pub(crate) struct Lead {
    root: PathBuf,
    copy: PathBuf,
    /// The original as it was named, and as it really is.
    places: Vec<(PathBuf, PathBuf)>,
    set: Vec<(OsString, OsString)>,
}

impl Lead {
    pub(crate) fn new(root: &Path, copy: &Path) -> Lead {
        let mut places = Vec::new();
        for from in [Some(root.to_path_buf()), root.canonicalize().ok()] {
            places.extend(
                from.filter(|f| f.is_absolute())
                    .map(|f| (f, copy.to_path_buf())),
            );
        }
        Lead {
            root: root.to_path_buf(),
            copy: copy.to_path_buf(),
            places,
            set: Vec::new(),
        }
    }

    /// Also gives each command this variable, whatever it had.
    pub(crate) fn set(mut self, name: &str, value: &str) -> Lead {
        self.set.push((name.into(), value.into()));
        self
    }

    /// Leads what `cmd` is given, and what it would inherit.
    pub(crate) fn apply(&self, cmd: &mut Command) {
        let given: Vec<(OsString, Option<OsString>)> = cmd
            .get_envs()
            .map(|(name, value)| (name.to_owned(), value.map(OsStr::to_owned)))
            .collect();
        let inherited = std::env::vars_os()
            .filter(|(name, _)| !given.iter().any(|(g, _)| g == name))
            .map(|(name, value)| (name, Some(value)));
        let all: Vec<_> = inherited.chain(given.iter().cloned()).collect();
        for (name, value) in all {
            let Some(value) = value else { continue };
            let led = self.value(&name, &value);
            if led != value {
                cmd.env(name, led);
            }
        }
        if let Some(dir) = cmd.get_current_dir().map(Path::to_path_buf) {
            cmd.env("PWD", dir);
        }
        cmd.envs(self.set.iter().map(|(name, value)| (name, value)));
    }

    fn value(&self, name: &OsStr, value: &OsStr) -> OsString {
        if LISTS.iter().any(|l| name == *l) {
            let led = std::env::split_paths(value).map(|p| led(p, &self.root, &self.copy));
            return std::env::join_paths(led).unwrap_or_else(|_| value.to_owned());
        }
        match value.to_str() {
            Some(text) => {
                let there = moved(text, &self.places);
                // A tool in what is not copied, such as `target`.
                if Path::new(text).is_file() && !Path::new(&there).exists() {
                    return value.to_owned();
                }
                there.into()
            }
            None => value.to_owned(),
        }
    }
}

/// Where `path` is in `copy`, if it is in `root` and was copied.
fn led(path: PathBuf, root: &Path, copy: &Path) -> PathBuf {
    // A relative one is read from where a command runs, in the copy.
    if !path.is_absolute() {
        return path;
    }
    let real = |p: &Path| p.canonicalize().ok();
    let named = path.strip_prefix(root).ok().map(Path::to_path_buf);
    let rest = named.or_else(|| {
        let real = real(&path)?.strip_prefix(real(root)?).ok()?.to_path_buf();
        Some(real)
    });
    match rest.map(|rest| copy.join(rest)) {
        Some(at) if at.exists() => at,
        _ => path,
    }
}

/// `text` with each path into one of `places` leading to its copy. A path
/// that only starts with the same letters, `/x/app-lib` for `/x/app`, is
/// another place.
pub fn moved(text: &str, places: &[(PathBuf, PathBuf)]) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_into_the_repository_leads_to_what_was_copied_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let (root, copy) = (dir.path().join("app"), dir.path().join("copy"));
        for d in ["app/.venv/bin", "app/target", "copy/.venv/bin", "app-2/bin"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let led = |path: PathBuf| led(path, &root, &copy);
        assert_eq!(led(root.join(".venv/bin")), copy.join(".venv/bin"));
        assert_eq!(led(root.join("target")), root.join("target"), "not copied");
        let other = dir.path().join("app-2/bin");
        assert_eq!(led(other.clone()), other);
        assert_eq!(led("src".into()), PathBuf::from("src"));
    }

    #[test]
    fn a_tool_that_was_not_copied_is_still_found() {
        let (root, copy) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = root.path().canonicalize().unwrap();
        for file in ["tool", "both"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::fs::write(copy.path().join("both"), "").unwrap();
        let lead = Lead::new(&root, copy.path());
        let led = |file: &str| lead.value(OsStr::new("APP"), root.join(file).as_os_str());
        assert_eq!(led("tool"), root.join("tool"));
        assert_eq!(led("both"), copy.path().join("both"));
        // One that is yet to be written is written in the copy.
        assert_eq!(led("new"), copy.path().join("new"));
    }

    #[test]
    fn what_a_command_is_given_and_inherits_names_the_copy() {
        let lead = Lead::new(Path::new("/r/app"), Path::new("/c")).set("PLUMB_URL", "none");
        let mut cmd = Command::new("true");
        cmd.current_dir("/c/web")
            .env("OUT_DIR", "/r/app/data")
            .env("DATABASE_URL", "file:/r/app/db.sqlite?mode=rw")
            .env("OTHER", "/r/app-2/data")
            .env("PLUMB_URL", "ws://here")
            .env_remove("GONE");
        lead.apply(&mut cmd);
        let of = |name: &str| {
            let mut all = cmd.get_envs();
            let (_, value) = all.find(|(n, _)| *n == name).unwrap();
            value.map(|v| v.to_string_lossy().into_owned())
        };
        assert_eq!(of("OUT_DIR").unwrap(), "/c/data");
        assert_eq!(of("DATABASE_URL").unwrap(), "file:/c/db.sqlite?mode=rw");
        assert_eq!(of("OTHER").unwrap(), "/r/app-2/data");
        assert_eq!(of("PWD").unwrap(), "/c/web");
        assert_eq!(of("PLUMB_URL").unwrap(), "none");
        assert_eq!(of("GONE"), None);
    }
}
