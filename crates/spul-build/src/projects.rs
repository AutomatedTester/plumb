//! Where the JavaScript packages of a repository are, and which package
//! manager runs their scripts.
//!
//! - A *project* is what one `npm install` (or pnpm's, or Yarn's) sets up:
//!   the directory with the lockfile. The repository's root is one when it
//!   has a `package.json`, and so is any directory below it with a
//!   `package.json` and a lockfile of its own.
//! - A project that names workspaces, in its `package.json` or in
//!   `pnpm-workspace.yaml`, is those packages, and its own root only when it
//!   lists `.`: a root's `build` script, more often than not, builds the
//!   packages Spul builds itself. Any other project is one package.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use spul_protocol::tool::{ToolError, ToolResult};

use crate::components::LOCKFILES;
use crate::files;

/// Directories below the root where no project is looked for: build output,
/// what is installed, and the sample projects tests read.
const NO_PROJECTS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "fixtures",
    "__fixtures__",
    "testdata",
];

const PNPM_WORKSPACE: &str = "pnpm-workspace.yaml";

/// What runs a project's scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Manager {
    Npm,
    Pnpm,
    Yarn,
}

impl Manager {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Manager::Npm => "npm",
            Manager::Pnpm => "pnpm",
            Manager::Yarn => "yarn",
        }
    }

    /// Its program: on Windows each is a script that starts node.
    pub(crate) fn program(self) -> String {
        let name = self.name();
        if cfg!(windows) {
            format!("{name}.cmd")
        } else {
            name.to_string()
        }
    }

    /// The one a project uses: the one its manifest names, as Corepack reads
    /// it, else the one whose lockfile it has, else npm.
    fn of(dir: &Path, manifest: &Manifest) -> Manager {
        let named = manifest.package_manager.as_deref();
        match named.and_then(|m| m.split('@').next()) {
            Some("npm") => return Manager::Npm,
            Some("pnpm") => return Manager::Pnpm,
            Some("yarn") => return Manager::Yarn,
            _ => {}
        }
        let has = |file: &str| dir.join(file).is_file();
        if has("package-lock.json") || has("npm-shrinkwrap.json") {
            Manager::Npm
        } else if has("pnpm-lock.yaml") || has(PNPM_WORKSPACE) {
            Manager::Pnpm
        } else if has("yarn.lock") {
            Manager::Yarn
        } else {
            Manager::Npm
        }
    }
}

/// A package whose scripts Spul runs.
#[derive(Debug)]
pub(crate) struct Package {
    pub(crate) name: String,
    pub(crate) dir: PathBuf,
    pub(crate) manifest: Manifest,
    /// The directory of the project it is installed with: its own, unless it
    /// is in a workspace.
    pub(crate) project: PathBuf,
    pub(crate) manager: Manager,
}

impl Package {
    /// The command that installs its project, when the project has a lockfile
    /// to install from and has nothing installed that it needs.
    pub(crate) fn install(&self) -> Option<&'static [&'static str]> {
        let has = |file: &str| self.project.join(file).exists();
        let needs = self.dir != self.project || self.manifest.declared().next().is_some();
        if !needs || has("node_modules") || has(".pnp.cjs") {
            return None;
        }
        match self.manager {
            Manager::Npm => {
                let locked = has("package-lock.json") || has("npm-shrinkwrap.json");
                locked.then_some(&["ci"])
            }
            Manager::Pnpm => has("pnpm-lock.yaml").then_some(&["install", "--frozen-lockfile"]),
            Manager::Yarn => {
                let lock = std::fs::read_to_string(self.project.join("yarn.lock")).ok()?;
                // Yarn 1 and those since call it by different names.
                Some(if lock.contains("__metadata:") {
                    &["install", "--immutable"]
                } else {
                    &["install", "--frozen-lockfile"]
                })
            }
        }
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manifest {
    #[serde(default)]
    pub(crate) name: Option<String>,
    #[serde(default)]
    workspaces: Option<Workspaces>,
    #[serde(default)]
    package_manager: Option<String>,
    #[serde(default)]
    pub(crate) scripts: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) bin: Option<serde_json::Value>,
    #[serde(default)]
    dependencies: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    dev_dependencies: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    peer_dependencies: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, serde_json::Value>,
}

impl Manifest {
    /// The packages it declares, each with the version or place it asks for.
    pub(crate) fn declared(&self) -> impl Iterator<Item = (&str, &str)> {
        self.dependencies
            .iter()
            .chain(&self.dev_dependencies)
            .chain(&self.peer_dependencies)
            .chain(&self.optional_dependencies)
            .map(|(name, wanted)| (name.as_str(), wanted.as_str().unwrap_or_default()))
    }

    /// The first of the scripts `names` that it has.
    pub(crate) fn script<'n>(&self, names: &[&'n str]) -> Option<&'n str> {
        let mut names = names.iter().copied();
        names.find(|n| self.scripts.contains_key(*n))
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Workspaces {
    List(Vec<String>),
    Object {
        #[serde(default)]
        packages: Vec<String>,
    },
}

fn read_manifest(path: &Path) -> ToolResult<Manifest> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| internal(format!("cannot read {}: {e}", path.display())))?;
    serde_json::from_str(&text).map_err(|e| internal(format!("bad {}: {e}", path.display())))
}

/// Whether there is any project at or below `root`. A directory that cannot
/// be read counts, so that its error is reported, not ignored.
pub(crate) fn any(root: &Path) -> bool {
    has_manifest(root) || below(root).map_or(true, |found| !found.is_empty())
}

/// Every package of every project at or below `root`, sorted by directory.
pub(crate) fn packages(root: &Path) -> ToolResult<Vec<Package>> {
    let mut found = at_the_root(root)?;
    let mut projects = below(root)?;
    // The outer ones first: a package of a workspace is not a project of its
    // own, whatever lockfile was left in it.
    projects.sort_by_key(|dir| dir.components().count());
    for dir in projects {
        if !found.iter().any(|p| p.dir == dir) {
            found.extend(project(&dir)?);
        }
    }
    found.sort_by(|a, b| a.dir.cmp(&b.dir));
    let mut seen: BTreeMap<&str, &Path> = BTreeMap::new();
    for p in &found {
        if let Some(other) = seen.insert(&p.name, &p.dir) {
            return Err(internal(format!(
                "two JavaScript packages are called {}: {} and {}",
                p.name,
                other.display(),
                p.dir.display()
            )));
        }
    }
    Ok(found)
}

/// The packages of the project at the repository's root, if there is one.
pub(crate) fn at_the_root(root: &Path) -> ToolResult<Vec<Package>> {
    if has_manifest(root) {
        project(root)
    } else {
        Ok(Vec::new())
    }
}

fn has_manifest(dir: &Path) -> bool {
    dir.join("package.json").is_file()
}

/// The directories below `root` with a manifest and a lockfile.
fn below(root: &Path) -> ToolResult<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut todo = directories(root)?;
    while let Some(dir) = todo.pop() {
        if has_manifest(&dir) && LOCKFILES.iter().any(|l| dir.join(l).is_file()) {
            found.push(dir.clone());
        }
        todo.extend(directories(&dir)?);
    }
    Ok(found)
}

/// The directories in `dir` that can hold a project.
fn directories(dir: &Path) -> ToolResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let entry = entry.map_err(|e| files::io(dir, e))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        if entry
            .file_type()
            .map_err(|e| files::io(&path, e))?
            .is_dir()
            && !name.starts_with('.')
            && !NO_PROJECTS.contains(&name.as_ref())
            && !files::SKIP_ALWAYS.contains(&name.as_ref())
            // A Python environment, whatever it is called.
            && !path.join("pyvenv.cfg").is_file()
        {
            out.push(path);
        }
    }
    Ok(out)
}

/// The packages of the project at `dir`.
fn project(dir: &Path) -> ToolResult<Vec<Package>> {
    let manifest = read_manifest(&dir.join("package.json"))?;
    let manager = Manager::of(dir, &manifest);
    let package = |at: PathBuf, name: String, manifest: Manifest| Package {
        name,
        dir: at,
        manifest,
        project: dir.to_path_buf(),
        manager,
    };
    let patterns = workspaces(dir, &manifest, manager)?;
    if patterns.is_empty() {
        let name = match &manifest.name {
            Some(name) if !name.is_empty() => name.clone(),
            // npm calls it by its directory too.
            _ => directory_name(dir)?,
        };
        return Ok(vec![package(dir.to_path_buf(), name, manifest)]);
    }
    let mut dirs = BTreeSet::new();
    for pattern in &patterns {
        match pattern.strip_prefix('!') {
            Some(not) => {
                let not = segments(not);
                dirs.retain(|d: &PathBuf| !matches(&not, &below_path(dir, d)));
            }
            None => expand(dir, &segments(pattern), &mut dirs)?,
        }
    }
    dirs.into_iter()
        .map(|at| {
            let manifest = read_manifest(&at.join("package.json"))?;
            let name = manifest
                .name
                .clone()
                .ok_or_else(|| internal(format!("{} has no name", at.display())))?;
            Ok(package(at, name, manifest))
        })
        .collect()
}

fn directory_name(dir: &Path) -> ToolResult<String> {
    let real = dir.canonicalize().map_err(|e| files::io(dir, e))?;
    let name = real.file_name().map(|n| n.to_string_lossy().into_owned());
    name.ok_or_else(|| {
        internal(format!(
            "{} has no name",
            dir.join("package.json").display()
        ))
    })
}

/// The patterns that say where the packages of the project at `dir` are.
fn workspaces(dir: &Path, manifest: &Manifest, manager: Manager) -> ToolResult<Vec<String>> {
    if manager == Manager::Pnpm {
        let file = dir.join(PNPM_WORKSPACE);
        if file.is_file() {
            let text = std::fs::read_to_string(&file).map_err(|e| files::io(&file, e))?;
            // Many have none: the file also holds pnpm's settings.
            let found = pnpm_packages(&text);
            if !found.is_empty() {
                return Ok(found);
            }
        }
    }
    Ok(match &manifest.workspaces {
        Some(Workspaces::List(l) | Workspaces::Object { packages: l }) => l.clone(),
        None => Vec::new(),
    })
}

/// The `packages` list of a `pnpm-workspace.yaml`, one to a line or in
/// brackets.
fn pnpm_packages(text: &str) -> Vec<String> {
    let mut lines = text.lines().map(uncommented);
    let first = lines.find_map(|l| l.strip_prefix("packages:").map(str::trim));
    let Some(first) = first else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(list) = first.strip_prefix('[') {
        let mut list = list.to_string();
        while !list.contains(']') {
            let Some(more) = lines.next() else { break };
            list.push_str(more);
        }
        let list = list.split(']').next().unwrap_or_default();
        out.extend(list.split(',').map(unquoted));
    } else {
        for line in lines.filter(|l| !l.trim().is_empty()) {
            match line.trim_start().strip_prefix('-') {
                Some(item) => out.push(unquoted(item)),
                None => break,
            }
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// A line of YAML without its comment, which starts at a `#` that is first or
/// after a space, and not in quotes.
fn uncommented(line: &str) -> &str {
    let (mut quote, mut before) = (None, ' ');
    for (at, c) in line.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && before.is_whitespace() => return line[..at].trim_end(),
            None => {}
        }
        before = c;
    }
    line.trim_end()
}

fn unquoted(text: &str) -> String {
    text.trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .to_string()
}

fn segments(pattern: &str) -> Vec<String> {
    let parts = pattern.split('/').filter(|s| !s.is_empty() && *s != ".");
    parts.map(str::to_string).collect()
}

/// `path` from `dir`, in its parts.
fn below_path(dir: &Path, path: &Path) -> Vec<String> {
    let rest = path.strip_prefix(dir).unwrap_or(path);
    let parts = rest.components();
    parts
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect()
}

/// Adds the packages at `pattern` from `dir`: a path, whose package has to be
/// there, or one with `*` for any part of a name and `**` for any
/// directories.
fn expand(dir: &Path, pattern: &[String], out: &mut BTreeSet<PathBuf>) -> ToolResult<()> {
    if let Some(odd) = pattern.iter().find(|s| s.contains(['{', '[', '?', '('])) {
        return Err(internal(format!(
            "unsupported workspaces pattern {}: {odd} is more than names, * and **",
            pattern.join("/")
        )));
    }
    let plain = pattern.iter().take_while(|s| !s.contains('*')).count();
    let from = pattern[..plain].iter().fold(dir.to_path_buf(), |d, s| {
        if s == ".." {
            d.parent().map(Path::to_path_buf).unwrap_or(d)
        } else {
            d.join(s)
        }
    });
    if plain == pattern.len() {
        out.insert(from);
        return Ok(());
    }
    if !from.is_dir() {
        return Ok(());
    }
    let pattern = &pattern[plain..];
    let deep = pattern.iter().any(|s| s == "**");
    let mut todo = vec![from.clone()];
    while let Some(at) = todo.pop() {
        let parts = below_path(&from, &at);
        if has_manifest(&at) && matches(pattern, &parts) {
            out.insert(at.clone());
        }
        if !deep && parts.len() >= pattern.len() {
            continue;
        }
        for entry in std::fs::read_dir(&at).map_err(|e| files::io(&at, e))? {
            let path = entry.map_err(|e| files::io(&at, e))?.path();
            if path.is_dir() && !path.ends_with("node_modules") && !path.ends_with(".git") {
                // A link could lead back up.
                if !deep || !path.is_symlink() {
                    todo.push(path);
                }
            }
        }
    }
    Ok(())
}

/// Whether the parts of a path are what `pattern` says.
fn matches(pattern: &[String], path: &[String]) -> bool {
    match (pattern.split_first(), path.split_first()) {
        (None, None) => true,
        (Some((p, rest)), _) if p == "**" => {
            matches(rest, path) || (!path.is_empty() && matches(pattern, &path[1..]))
        }
        (Some((p, rest)), Some((name, below))) => named(p, name) && matches(rest, below),
        _ => false,
    }
}

/// Whether `name` is what `pattern` says, where `*` is any text.
fn named(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((start, rest)) => name.strip_prefix(start).is_some_and(|name| {
            name.char_indices()
                .map(|(at, _)| at)
                .chain([name.len()])
                .any(|at| named(rest, &name[at..]))
        }),
    }
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}
