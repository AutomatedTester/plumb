//! Leading what runs in a copy of a repository to the copy, where the
//! environment names the original.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

/// Lists of directories, each led only where it was copied: the original's
/// `target` is not, and may hold a tool that is needed.
const LISTS: [&str; 8] = [
    "PATH",
    "VIRTUAL_ENV",
    "PYTHONPATH",
    "NODE_PATH",
    "CLASSPATH",
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "PKG_CONFIG_PATH",
];

/// From what was copied to its copy.
#[derive(Debug)]
pub(crate) struct Lead {
    places: Vec<(PathBuf, PathBuf)>,
    set: Vec<(OsString, OsString)>,
}

impl Lead {
    /// From the repository at `root`, and what else is in `places`.
    pub(crate) fn new(root: &Path, copy: &Path, places: &[(PathBuf, PathBuf)]) -> Lead {
        let mut all = Vec::new();
        // The original as it was named, and as it really is.
        for from in [Some(root.to_path_buf()), root.canonicalize().ok()] {
            all.extend(
                from.filter(|f| f.is_absolute())
                    .map(|f| (f, copy.to_path_buf())),
            );
        }
        all.extend(places.iter().cloned());
        Lead {
            places: all,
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

    /// The variables of this process that name the original, naming the
    /// copy.
    pub(crate) fn led(&self) -> BTreeMap<String, String> {
        std::env::vars_os()
            .filter_map(|(name, value)| {
                let led = self.value(&name, &value);
                let changed = led != value;
                changed.then(|| Some((name.into_string().ok()?, led.into_string().ok()?)))?
            })
            .collect()
    }

    fn value(&self, name: &OsStr, value: &OsStr) -> OsString {
        if LISTS.iter().any(|l| name == *l) {
            let led = std::env::split_paths(value).map(|p| led(p, &self.places));
            return std::env::join_paths(led).unwrap_or_else(|_| value.to_owned());
        }
        match value.to_str() {
            Some(text) => {
                let there = moved_through_links(&moved(text, &self.places), &self.places);
                // A tool in what is not copied, such as `target`. Data there
                // could be written.
                if is_program(Path::new(text)) && !Path::new(&there).exists() {
                    return value.to_owned();
                }
                there.into()
            }
            None => value.to_owned(),
        }
    }
}

/// `text` with each path that leads into one of `places` through links, as
/// one through `~/app` to `/data/app` does, leading to its copy.
fn moved_through_links(text: &str, places: &[(PathBuf, PathBuf)]) -> String {
    let splits = |c: char| c.is_whitespace() || ":=,;?&'\"()<>|".contains(c);
    let mut out = String::new();
    for piece in text.split_inclusive(splits) {
        let path = piece.trim_end_matches(splits);
        // `///x` comes after `file:`, and `//x` names a host.
        let slashes = path.len() - path.trim_start_matches('/').len();
        let from = if slashes > 2 { slashes - 1 } else { 0 };
        let copy = (slashes > 0 && slashes != 2)
            .then(|| copy_of(Path::new(&path[from..]), places))
            .flatten();
        match copy {
            Some(copy) => {
                out.push_str(&path[..from]);
                out.push_str(&copy.to_string_lossy());
                out.push_str(&piece[path.len()..]);
            }
            None => out.push_str(piece),
        }
    }
    out
}

/// Where in the copy `path`, of which the end may not be there yet, is.
fn copy_of(path: &Path, places: &[(PathBuf, PathBuf)]) -> Option<PathBuf> {
    let (there, real) = path
        .ancestors()
        .find_map(|a| Some((a, a.canonicalize().ok()?)))?;
    let rest = path.strip_prefix(there).ok()?;
    places.iter().find_map(|(from, to)| {
        let inside = real.strip_prefix(from).ok()?.join(rest);
        // Not joined to nothing, which would end it in a `/`.
        Some(to.components().chain(inside.components()).collect())
    })
}

/// Where the copy of `path` is, if it was copied.
fn led(path: PathBuf, places: &[(PathBuf, PathBuf)]) -> PathBuf {
    // A relative one is read from where a command runs, in the copy.
    if !path.is_absolute() {
        return path;
    }
    let real = path.canonicalize().ok();
    let named = [Some(&path), real.as_ref()];
    let copy = named.into_iter().flatten().find_map(|path| {
        let at = |(from, to): &(PathBuf, PathBuf)| Some(to.join(path.strip_prefix(from).ok()?));
        places.iter().filter_map(at).find(|at| at.exists())
    });
    copy.unwrap_or(path)
}

#[cfg(unix)]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|e| e == "exe")
}

/// `text` with each path into one of `places` leading to its copy. A path
/// that only starts with the same letters, `/x/app-lib` for `/x/app`, is
/// another place, and so is one that only ends with them, `/home/app` for
/// `/app`.
pub fn moved(text: &str, places: &[(PathBuf, PathBuf)]) -> String {
    let places: Vec<_> = places
        .iter()
        .map(|(from, to)| (from.to_string_lossy(), to.to_string_lossy()))
        .collect();
    let firsts: BTreeSet<char> = places
        .iter()
        .filter_map(|(f, _)| f.chars().next())
        .collect();
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        // Most places start alike, and most of a text is in none.
        let at = if firsts.contains(&c) {
            &places[..]
        } else {
            &[]
        };
        let here = at.iter().find(|(from, _)| {
            rest.strip_prefix(&**from).is_some_and(|after| {
                let goes_on = |c: char| c.is_alphanumeric() || "-_.".contains(c);
                !after.starts_with(goes_on)
            })
        });
        let here = here.filter(|_| starts_a_path(&text[..text.len() - rest.len()]));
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

/// Whether a path can start after `before`: `file://`, `a=` and `-I`, but
/// not `/home` or `https://example.com`.
fn starts_a_path(before: &str) -> bool {
    let parts = |c: char| !(c.is_alphanumeric() || "/\\-_.~%$@{}+".contains(c));
    let word = before.rsplit(parts).next().unwrap_or(before);
    let slashes = word.len() > 1 && word.bytes().all(|b| b == b'/');
    let option = word.starts_with('-') && !word.contains(['/', '\\', '.']);
    word.is_empty() || slashes || option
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
        let places = [(root.clone(), copy.clone())];
        let led = |path: PathBuf| led(path, &places);
        assert_eq!(led(root.join(".venv/bin")), copy.join(".venv/bin"));
        assert_eq!(led(root.join("target")), root.join("target"), "not copied");
        let other = dir.path().join("app-2/bin");
        assert_eq!(led(other.clone()), other);
        assert_eq!(led("src".into()), PathBuf::from("src"));
    }

    #[cfg(unix)]
    #[test]
    fn a_tool_that_was_not_copied_is_still_found() {
        let (root, copy) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = root.path().canonicalize().unwrap();
        for file in ["tool", "both"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::fs::write(copy.path().join("both"), "").unwrap();
        let lead = Lead::new(&root, copy.path(), &[("/srv/www".into(), "/c/www".into())]);
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(root.join("tool"), mode).unwrap();
        std::fs::write(root.join("data"), "").unwrap();
        let led = |file: &str| lead.value(OsStr::new("APP"), root.join(file).as_os_str());
        assert_eq!(led("tool"), root.join("tool"));
        assert_eq!(led("both"), copy.path().join("both"));
        assert_eq!(led("data"), copy.path().join("data"));
        assert_eq!(led("/srv/www/out"), Path::new("/c/www/out"));
        // One that is yet to be written is written in the copy.
        assert_eq!(led("new"), copy.path().join("new"));
    }

    #[cfg(windows)]
    #[test]
    fn a_path_is_led_however_windows_spells_it() {
        let dir = tempfile::tempdir().unwrap();
        let (root, copy) = (dir.path().join("My App"), dir.path().join("Copy"));
        for d in ["My App/tools", "My App/target", "Copy/tools"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let link = dir.path().join("link");
        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&link, &root])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let lead = Lead::new(&root, &copy, &[]);
        let led = |name: &str, text: &str| {
            let led = lead.value(OsStr::new(name), OsStr::new(text));
            led.into_string().unwrap()
        };
        let ways: [fn(&str) -> String; 3] = [
            |path| path.to_owned(),
            |path| path.replace('\\', "/"),
            |path| path.replace('\\', "\\\\"),
        ];
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        for way in ways {
            let (root, copy, link) = (way(&text(&root)), way(&text(&copy)), way(&text(&link)));
            let sep = &way("\\");
            for from in [&root, &root.to_uppercase(), &root.to_lowercase(), &link] {
                let said = format!("{from}{sep}new{sep}a.txt;{from}");
                let wanted = format!("{copy}{sep}new{sep}a.txt;{copy}");
                assert_eq!(led("OUT", &said), wanted);
            }
            let other = format!("{root}-2{sep}a.txt");
            assert_eq!(led("OUT", &other), other);
        }
        let url = |path: &Path| format!("file:///{}", text(path).replace('\\', "/"));
        for from in [&root, &link] {
            assert_eq!(led("OUT", &url(from)), url(&copy));
        }
        // What Windows calls its list of programs, with one not copied.
        let list = format!(
            "{};{}",
            text(&root.join("target")),
            text(&root).to_lowercase() + "/TOOLS"
        );
        let wanted = format!(
            "{};{}",
            text(&root.join("target")),
            text(&copy.join("tools"))
        );
        assert_eq!(led("Path", &list), wanted);
    }

    /// Windows has one variable, whatever the case of its name.
    #[cfg(windows)]
    #[test]
    fn what_a_command_is_given_wins_over_what_it_inherits_in_another_case() {
        let root = std::env::var("USERPROFILE").unwrap();
        let lead = Lead::new(Path::new(&root), Path::new("C:\\copy"), &[]);
        let mut cmd = Command::new("true");
        cmd.env("UserProfile", "D:\\mine");
        lead.apply(&mut cmd);
        let of = |cmd: &Command| {
            let mut all = cmd.get_envs();
            let is = |name: &OsStr| name.eq_ignore_ascii_case("userprofile");
            all.find(|(n, _)| is(n)).unwrap().1.unwrap().to_owned()
        };
        assert_eq!(of(&cmd), "D:\\mine");
    }

    #[test]
    fn what_a_command_is_given_and_inherits_names_the_copy() {
        let [r, c] = if cfg!(windows) {
            ["C:/r", "C:/c"]
        } else {
            ["/r", "/c"]
        };
        let root = format!("{r}/app");
        let lead = Lead::new(Path::new(&root), Path::new(c), &[]).set("SPUL_URL", "none");
        let mut cmd = Command::new("true");
        cmd.current_dir(format!("{c}/web"))
            .env("OUT_DIR", format!("{r}/app/data"))
            .env("DATABASE_URL", format!("file:{r}/app/db.sqlite?mode=rw"))
            .env("OTHER", format!("{r}/app-2/data"))
            .env("SPUL_URL", "ws://here")
            .env_remove("GONE");
        lead.apply(&mut cmd);
        let of = |name: &str| {
            let mut all = cmd.get_envs();
            let (_, value) = all.find(|(n, _)| *n == name).unwrap();
            value.map(|v| v.to_string_lossy().into_owned())
        };
        assert_eq!(of("OUT_DIR").unwrap(), format!("{c}/data"));
        assert_eq!(
            of("DATABASE_URL").unwrap(),
            format!("file:{c}/db.sqlite?mode=rw")
        );
        assert_eq!(of("OTHER").unwrap(), format!("{r}/app-2/data"));
        assert_eq!(of("PWD").unwrap(), format!("{c}/web"));
        assert_eq!(of("SPUL_URL").unwrap(), "none");
        assert_eq!(of("GONE"), None);
    }

    #[test]
    fn only_a_whole_path_is_moved() {
        let places = [("/app".into(), "/c".into())];
        for (text, led) in [
            ("/app/x:/app", "/c/x:/c"),
            ("file:///app/x", "file:///c/x"),
            ("-I/app/inc --out=/app", "-I/c/inc --out=/c"),
            ("#!/app/bin/python", "#!/c/bin/python"),
            ("'/app'", "'/c'"),
        ] {
            assert_eq!(moved(text, &places), led);
        }
        for text in [
            "/home/app",
            "/usr/src/app/x",
            "https://example.com/app",
            "./app",
            "$HOME/app",
            "/app-2",
        ] {
            assert_eq!(moved(text, &places), text);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_through_a_link_is_led_as_well() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let (real, link) = (dir.join("data/app"), dir.join("app"));
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let lead = Lead::new(&real, Path::new("/c"), &[]);
        let led = |text: String| lead.value(OsStr::new("OUT"), OsStr::new(&text));
        let link = link.display();
        assert_eq!(led(format!("{link}")), "/c");
        assert_eq!(led(format!("{link}/new/out.txt")), "/c/new/out.txt");
        assert_eq!(led(format!("file:{link}/db?mode=rw")), "file:/c/db?mode=rw");
        assert_eq!(led(format!("file://{link}/a,{link}/b")), "file:///c/a,/c/b");
        assert_eq!(led(format!("http:/{link}")), *format!("http:/{link}"));
    }

    #[test]
    fn a_long_text_is_gone_through_once() {
        let places: Vec<_> = (0..2000)
            .map(|n| (format!("/app/{n}").into(), "/c".into()))
            .collect();
        let start = std::time::Instant::now();
        moved(&"x".repeat(300_000), &places);
        moved(&"x/app".repeat(2_000), &places);
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }
}
