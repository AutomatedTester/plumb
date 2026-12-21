//! Components a test mounts alone, from `plumb.toml`'s `[components]`
//! table (see `spec/components.md`).
//!
//! Each component is a node, `component:<name>`. Its inputs are the
//! component's module, its harness, its css, its test files and every
//! module they import by relative path; it depends on the workspace
//! packages they import by name. So an unchanged component skips its
//! tests, and a change reruns only the tests of the components it reaches.
//!
//! Building the node writes the component's harness page under
//! `target/plumb/components/<name>`: a page that loads the css, imports
//! the harness and the component, and waits for Plumb to mount, with each
//! module it reaches compiled for the browser as an ES module (TypeScript
//! types stripped). [`Page`] lists what the page serves at which path
//! below [`page_url`], for the engine to answer. An import the page
//! cannot serve as written (a package, or a specifier only a bundler
//! would resolve) fails the build, naming it.
//!
//! Testing the node builds its page, then runs its test files with node's
//! test runner, with `PLUMB_DEP_HASH` set to the node's hash so the runs
//! their sessions record say which inputs they ran on.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use plumb_protocol::{
    components::{Component, ComponentsConfig},
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};
use serde::{Deserialize, Serialize};

use crate::npm::{Npm, Reports};
use crate::world::{closure, normalize};
use crate::{junit, BuildAdapter, Target, TargetKind};

/// The id prefix of a component's node.
pub const PREFIX: &str = "component:";

/// What the harness page is, as a stamp: a change to how pages are
/// written rebuilds them all.
const GENERATOR: &str = "harness page 1";

/// The file in a page's directory that lists what the page serves.
const MANIFEST: &str = "page.json";

/// The id of the element the harness mounts into.
pub const ROOT_ID: &str = "plumb-root";

/// The path, on the app's origin, at which component `name`'s harness
/// page is served.
pub fn page_url(name: &str) -> String {
    format!("/__plumb/components/{name}")
}

/// Where component `name`'s harness page is written.
pub fn page_dir(root: &Path, name: &str) -> PathBuf {
    root.join("target")
        .join("plumb")
        .join("components")
        .join(name)
}

/// What a built harness page serves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    /// Each URL path the page serves (the page itself at [`page_url`],
    /// everything else below it), with the file that answers it.
    pub files: BTreeMap<String, Served>,
}

/// One file a harness page serves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Served {
    /// The file, relative to the page's directory.
    pub file: PathBuf,
    pub content_type: String,
}

impl Page {
    /// The page built in `dir`.
    pub fn read(dir: &Path) -> ToolResult<Page> {
        let path = dir.join(MANIFEST);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| internal(format!("cannot read {}: {e}", path.display())))?;
        serde_json::from_str(&text).map_err(|e| internal(format!("bad {}: {e}", path.display())))
    }

    /// The file that answers a request for `path` (without query or
    /// fragment), if the page serves it. The page itself answers with or
    /// without a trailing slash.
    pub fn lookup(&self, path: &str) -> Option<&Served> {
        self.files
            .get(path)
            .or_else(|| self.files.get(path.strip_suffix('/')?))
    }
}

const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";

/// Builds and tests the components `plumb.toml` declares.
#[derive(Debug, Clone)]
pub struct Components {
    root: PathBuf,
}

impl Components {
    pub fn new(root: impl Into<PathBuf>) -> Components {
        Components { root: root.into() }
    }

    /// Whether `root`'s `plumb.toml` declares any component.
    /// A table that does not parse counts, so its error is said rather
    /// than the components skipped.
    pub fn declared_in(root: &Path) -> bool {
        std::fs::read_to_string(root.join("plumb.toml"))
            .ok()
            .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
            .is_some_and(|table| table.contains_key("components"))
    }

    /// The `[components]` table, by name.
    pub fn config(&self) -> ToolResult<BTreeMap<String, Component>> {
        let path = self.root.join("plumb.toml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(internal(format!("cannot read plumb.toml: {e}"))),
        };
        let table: toml::Table =
            toml::from_str(&text).map_err(|e| internal(format!("bad plumb.toml: {e}")))?;
        let Some(components) = table.get("components") else {
            return Ok(BTreeMap::new());
        };
        let mut only = toml::Table::new();
        only.insert("components".into(), components.clone());
        let config: ComponentsConfig = only
            .try_into()
            .map_err(|e| internal(format!("plumb.toml: bad [components] table: {e}")))?;
        let components = config.components.unwrap_or_default();
        for name in components.keys() {
            let valid = name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
            if !valid {
                return Err(internal(format!(
                    "plumb.toml: component name {name:?} must be lowercase letters, digits, - and _, starting with a letter"
                )));
            }
        }
        Ok(components)
    }

    fn component(&self, target: &str) -> ToolResult<(String, Component)> {
        let name = target
            .strip_prefix(PREFIX)
            .ok_or_else(|| internal(format!("{target} is not a component target")))?;
        let component = self.config()?.remove(name).ok_or_else(|| {
            internal(format!(
                "plumb.toml: [components] declares no component {name}"
            ))
        })?;
        Ok((name.to_string(), component))
    }

    /// The file `path` (from `plumb.toml`) names, which must exist inside
    /// the repository.
    fn file(&self, name: &str, key: &str, path: &str) -> ToolResult<PathBuf> {
        let root = normalize(&self.root);
        let file = normalize(&root.join(path));
        if !file.starts_with(&root) {
            return Err(internal(format!(
                "plumb.toml: the {key} of component {name}, {path}, is outside the repository"
            )));
        }
        if !file.is_file() {
            return Err(internal(format!(
                "plumb.toml: the {key} of component {name}, {path}, does not exist"
            )));
        }
        let real = |p: &Path| std::fs::canonicalize(p).map_err(|e| io(p, e));
        if !real(&file)?.starts_with(real(&root)?) {
            return Err(internal(format!(
                "plumb.toml: the {key} of component {name}, {path}, links outside the repository"
            )));
        }
        Ok(file)
    }

    /// Builds component `name`'s harness page. `Err` is the tool's
    /// failure; `Ok(Err(why))` is the component's own: an import the page
    /// cannot serve, or a module node cannot compile.
    fn write_page(&self, name: &str, c: &Component) -> ToolResult<Result<(), String>> {
        let root = normalize(&self.root);
        let module = self.file(name, "module", &c.module)?;
        let harness = self.file(name, "harness", &c.harness)?;
        let css: Vec<PathBuf> = c
            .css
            .iter()
            .flatten()
            .map(|p| self.file(name, "css", p))
            .collect::<ToolResult<_>>()?;

        // Written beside the page and swapped in whole, so a page being
        // served never has half its files.
        let page = page_dir(&self.root, name);
        let parent = page.parent().expect("a page has a parent directory");
        std::fs::create_dir_all(parent)
            .map_err(|e| internal(format!("cannot create {}: {e}", parent.display())))?;
        let dir = parent.join(format!(".{name}.{}.building", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)
            .map_err(|e| internal(format!("cannot create {}: {e}", dir.display())))?;
        let written = self.write_page_into(&root, name, c, &module, &harness, &css, &dir);
        match written {
            Ok(Ok(())) => {
                let old = parent.join(format!(".{name}.{}.old", std::process::id()));
                let _ = std::fs::remove_dir_all(&old);
                let moved = std::fs::rename(&page, &old).is_ok();
                let swapped = std::fs::rename(&dir, &page)
                    .map_err(|e| internal(format!("cannot write {}: {e}", page.display())));
                if moved {
                    let _ = std::fs::remove_dir_all(&old);
                }
                swapped.map(Ok)
            }
            other => {
                let _ = std::fs::remove_dir_all(&dir);
                other
            }
        }
    }

    /// Writes component `name`'s harness page into `dir`.
    #[allow(clippy::too_many_arguments)]
    fn write_page_into(
        &self,
        root: &Path,
        name: &str,
        c: &Component,
        module: &Path,
        harness: &Path,
        css: &[PathBuf],
        dir: &Path,
    ) -> ToolResult<Result<(), String>> {
        let base = page_url(name);
        let url_of = |file: &Path| format!("{base}/{}", encode(&rel(root, file)));
        let mut files = BTreeMap::new();
        let compiled = match compile(root, dir, &[module, harness])? {
            Ok(compiled) => compiled,
            Err(why) => return Ok(Err(why)),
        };
        for r in compiled {
            files.insert(
                format!("{base}/{}", encode(&r)),
                Served {
                    file: PathBuf::from(&r),
                    content_type: JS.into(),
                },
            );
        }
        for file in css {
            let r = rel(root, file);
            let to = dir.join(&r);
            write(&to, &std::fs::read(file).map_err(|e| io(file, e))?)?;
            files.insert(
                url_of(file),
                Served {
                    file: PathBuf::from(&r),
                    content_type: CSS.into(),
                },
            );
        }

        let quote = |s: &str| serde_json::to_string(s).expect("a string serializes");
        // The modules load lazily, so one that throws as it loads fails
        // the mount, naming its error, rather than leaving a page with no
        // way to mount.
        let entry = format!(
            "// Written by Plumb: mounts component {name} when Plumb asks.\n\
             const ready = Promise.all([import({harness}), import({module})]);\n\
             ready.catch(() => {{}});\n\
             const root = document.getElementById({root_id});\n\
             let mounted = false;\n\
             async function mount(props) {{\n\
             \x20 let harness, exports;\n\
             \x20 try {{\n\
             \x20   [harness, exports] = await ready;\n\
             \x20 }} catch (e) {{\n\
             \x20   throw new Error(`the component's modules did not load: ${{e instanceof Error ? e.message : String(e)}}`);\n\
             \x20 }}\n\
             \x20 const component = exports[{export}];\n\
             \x20 if (component === undefined) throw new Error({no_export});\n\
             \x20 if (mounted) {{\n\
             \x20   if (typeof harness.unmount === \"function\") await harness.unmount(root);\n\
             \x20   else root.replaceChildren();\n\
             \x20 }}\n\
             \x20 mounted = true;\n\
             \x20 await harness.mount(root, component, props);\n\
             }}\n\
             Object.defineProperty(globalThis, \"__plumbMount\", {{ value: mount }});\n",
            harness = quote(&url_of(harness)),
            module = quote(&url_of(module)),
            root_id = quote(ROOT_ID),
            export = quote(c.export_name()),
            no_export = quote(&format!(
                "{} has no export {}",
                rel(root, module),
                c.export_name()
            )),
        );
        let entry_file = PathBuf::from("__plumb").join("mount.js");
        write(&dir.join(&entry_file), entry.as_bytes())?;
        files.insert(
            format!("{base}/__plumb/mount.js"),
            Served {
                file: entry_file,
                content_type: JS.into(),
            },
        );

        let attr = |s: &str| {
            s.replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;")
        };
        let links: String = css
            .iter()
            .map(|f| format!("<link rel=\"stylesheet\" href=\"{}\">\n", attr(&url_of(f))))
            .collect();
        let html = format!(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
             <title>{title}</title>\n{links}\
             <script type=\"module\" src=\"{base}/__plumb/mount.js\"></script>\n\
             </head>\n<body>\n<div id=\"{ROOT_ID}\"></div>\n</body>\n</html>\n",
            title = attr(name),
            base = attr(&base),
        );
        write(&dir.join("index.html"), html.as_bytes())?;
        files.insert(
            base.clone(),
            Served {
                file: PathBuf::from("index.html"),
                content_type: HTML.into(),
            },
        );

        let manifest = serde_json::to_vec_pretty(&Page { files })
            .map_err(|e| internal(format!("cannot write the page manifest: {e}")))?;
        write(&dir.join(MANIFEST), &manifest)?;
        Ok(Ok(()))
    }

    /// Runs component `name`'s test files, if it has any.
    fn run_tests(
        &self,
        target: &str,
        c: &Component,
        dep_hash: Option<&str>,
    ) -> ToolResult<Vec<RunItem>> {
        let tests = c.tests.clone().unwrap_or_default();
        if tests.is_empty() {
            return Ok(Vec::new());
        }
        let name = target.strip_prefix(PREFIX).unwrap_or(target);
        for t in &tests {
            self.file(name, "test", t)?;
        }
        let reports = Reports::new()?;
        let mut cmd = Command::new("node");
        cmd.arg("--test")
            .arg(format!("--test-reporter={}", reports.reporter_url()))
            .arg("--test-reporter-destination=stdout")
            .args(&tests)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .env_remove("PLUMB_DEP_HASH");
        if let Some(hash) = dep_hash {
            cmd.env("PLUMB_DEP_HASH", hash);
        }
        let out = crate::timing::output("node", &mut cmd)
            .map_err(|e| internal(format!("cannot run node: {e}")))?;
        let mut found = Vec::new();
        for xml in reports.read() {
            found.extend(junit::parse_named(&xml, |case| {
                let mut parts = case.suites.to_vec();
                parts.push(case.name);
                format!("{target}::{}", parts.join(" > "))
            })?);
        }
        if found.is_empty() {
            found.push(if out.status.success() {
                item(target, ItemOutcome::Pass, None)
            } else {
                item(target, ItemOutcome::Fail, Some(failure(&out)))
            });
        } else if !out.status.success() && found.iter().all(|i| i.outcome != ItemOutcome::Fail) {
            found.push(item(target, ItemOutcome::Fail, Some(failure(&out))));
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }

    fn test_at(&self, targets: &[String], dep_hash: Option<&str>) -> ToolResult<Vec<RunItem>> {
        let mut items = Vec::new();
        for t in targets {
            let (name, c) = self.component(t)?;
            if !c.tests.as_ref().is_some_and(|t| !t.is_empty()) {
                continue;
            }
            // The tests mount the built page: build it first.
            if let Err(why) = self.write_page(&name, &c)? {
                items.push(item(
                    t,
                    ItemOutcome::Fail,
                    Some(format!("the harness page did not build: {why}")),
                ));
                continue;
            }
            items.extend(self.run_tests(t, &c, dep_hash)?);
        }
        Ok(items)
    }
}

impl BuildAdapter for Components {
    fn name(&self) -> &str {
        "components"
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        let components = self.config()?;
        if components.is_empty() {
            return Ok(Vec::new());
        }
        let root = normalize(&self.root);
        let npm = Npm::new(&self.root);
        let node = Command::new("node")
            .arg("--version")
            .current_dir(&self.root)
            .output()
            .map_err(|e| internal(format!("cannot run node: {e}")))?;
        let node = format!("node {}", String::from_utf8_lossy(&node.stdout).trim());
        let mut out = Vec::new();
        for (name, c) in &components {
            let mut inputs = BTreeSet::new();
            let mut packages = BTreeSet::new();
            let mut entries = vec![
                self.file(name, "module", &c.module)?,
                self.file(name, "harness", &c.harness)?,
            ];
            for t in c.tests.iter().flatten() {
                entries.push(self.file(name, "test", t)?);
            }
            for entry in &entries {
                let (files, imported) = closure(&root, entry);
                inputs.extend(files);
                packages.extend(imported);
            }
            for css in c.css.iter().flatten() {
                inputs.insert(self.file(name, "css", css)?);
            }
            let mut deps = Vec::new();
            for package in packages {
                // Only the workspace's own packages are nodes; a repo
                // without an npm workspace has none.
                if npm.package_dir(&package).ok().flatten().is_some() {
                    deps.push(format!("npm:{package}"));
                }
            }
            let decl = serde_json::to_string(c).map_err(|e| internal(e.to_string()))?;
            out.push(Target {
                id: format!("{PREFIX}{name}"),
                kind: if c.tests.as_ref().is_some_and(|t| !t.is_empty()) {
                    TargetKind::Test
                } else {
                    TargetKind::Library
                },
                inputs: inputs.into_iter().collect(),
                deps,
                stamps: vec![
                    format!("component {decl}"),
                    GENERATOR.to_string(),
                    node.clone(),
                ],
            });
        }
        Ok(out)
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        targets
            .iter()
            .map(|t| {
                let (name, c) = self.component(t)?;
                Ok(match self.write_page(&name, &c)? {
                    Ok(()) => item(t, ItemOutcome::Pass, None),
                    Err(why) => item(t, ItemOutcome::Fail, Some(why)),
                })
            })
            .collect()
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        self.test_at(targets, None)
    }

    fn test_hashed_nodes(
        &self,
        nodes: &[&[String]],
        hashes: &[&str],
    ) -> Vec<ToolResult<Vec<RunItem>>> {
        nodes
            .iter()
            .zip(hashes)
            .map(|(targets, hash)| self.test_at(targets, Some(hash)))
            .collect()
    }
}

/// Compiles the modules the page loads, writing each into `out` at its
/// path from `root`, and gives those paths. Node does it, walking from
/// `entries` through each module's static imports as its own parser reads
/// them: TypeScript has its types stripped (node's `stripTypeScriptTypes`,
/// so the page needs nothing the repository does not already run), and
/// JavaScript is copied as it is. The browser loads each module as
/// written, with no bundler, so a relative import must name the file
/// itself, inside the repository; anything else, such as a package, JSX, a
/// stylesheet or a module that does not parse, is the component's failure,
/// named in `Ok(Err(..))`.
const COMPILE: &str = r#"
import { stripTypeScriptTypes } from "node:module";
import { SourceTextModule } from "node:vm";
import { readFileSync, writeFileSync, mkdirSync, statSync, realpathSync } from "node:fs";
import { dirname, relative, resolve, sep } from "node:path";
const { root, out, entries } = JSON.parse(readFileSync(0, "utf8"));
const rel = (file) => relative(root, file).split(sep).join("/");
const fail = (why) => {
  process.stderr.write(why);
  process.exit(2);
};
const isFile = (file) => {
  try {
    return statSync(file).isFile();
  } catch {
    return false;
  }
};
const seen = new Set();
const todo = [...entries];
while (todo.length > 0) {
  const file = todo.pop();
  if (seen.has(file)) continue;
  seen.add(file);
  if (/\.[jt]sx$/.test(file)) fail(`${rel(file)} is JSX, which the harness page cannot compile yet`);
  if (!/\.([mc]?[jt]s)$/.test(file)) fail(`${rel(file)} is not a JavaScript or TypeScript module`);
  let code = readFileSync(file, "utf8");
  if (/\.[mc]?ts$/.test(file)) {
    try {
      code = stripTypeScriptTypes(code, { mode: "strip" });
    } catch (e) {
      fail(`${rel(file)} does not compile: ${e.message}`);
    }
  }
  let specifiers;
  try {
    specifiers = new SourceTextModule(code, { identifier: file }).dependencySpecifiers;
  } catch (e) {
    fail(`${rel(file)} does not parse as a module: ${e.message}`);
  }
  for (const spec of specifiers) {
    if (!spec.startsWith("./") && !spec.startsWith("../")) {
      fail(`${rel(file)} imports ${JSON.stringify(spec)}, which the harness page cannot serve yet: only the repository's own modules, imported by relative path`);
    }
    const target = resolve(dirname(file), spec);
    if (!isFile(target)) {
      fail(`${rel(file)} imports ${JSON.stringify(spec)}, which names no file: the harness page serves modules as written, so name the file with its extension`);
    }
    const real = relative(realpathSync(root), realpathSync(target));
    if (relative(root, target).startsWith("..") || real.startsWith("..")) {
      fail(`${rel(file)} imports ${JSON.stringify(spec)}, which is outside the repository`);
    }
    if (!/\.([mc]?[jt]sx?)$/.test(target)) {
      fail(`${rel(file)} imports ${JSON.stringify(spec)}, which the harness page cannot load as a module yet: list stylesheets under css`);
    }
    todo.push(target);
  }
  const to = resolve(out, rel(file));
  mkdirSync(dirname(to), { recursive: true });
  writeFileSync(to, code);
}
process.stdout.write(JSON.stringify([...seen].map(rel).sort()));
"#;

fn compile(root: &Path, out: &Path, entries: &[&Path]) -> ToolResult<Result<Vec<String>, String>> {
    let input = serde_json::to_vec(&serde_json::json!({
        "root": root,
        "out": out,
        "entries": entries,
    }))
    .map_err(|e| internal(e.to_string()))?;
    let mut child = Command::new("node")
        .args([
            "--experimental-vm-modules",
            "--no-warnings",
            "--input-type=module",
            "-e",
            COMPILE,
        ])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| internal(format!("cannot run node: {e}")))?;
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(&input)
        .map_err(|e| internal(format!("cannot write to node: {e}")))?;
    let done = child
        .wait_with_output()
        .map_err(|e| internal(format!("cannot run node: {e}")))?;
    match done.status.code() {
        Some(0) => serde_json::from_slice(&done.stdout)
            .map(Ok)
            .map_err(|e| internal(format!("node gave no list of the page's modules: {e}"))),
        // The component's own failure, already in words.
        Some(2) => Ok(Err(String::from_utf8_lossy(&done.stderr)
            .trim()
            .to_string())),
        _ => Err(internal(format!(
            "node could not compile the harness page: {}",
            String::from_utf8_lossy(&done.stderr).trim()
        ))),
    }
}

/// A path from the repository as a URL path: each segment percent-encoded
/// but for what a URL path never misreads, so the browser asks for the
/// file by exactly this path.
fn encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `file` relative to `root`, with `/` separators.
fn rel(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

fn write(path: &Path, bytes: &[u8]) -> ToolResult<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    }
    std::fs::write(path, bytes).map_err(|e| io(path, e))
}

fn io(path: &Path, e: std::io::Error) -> ToolError {
    internal(format!("cannot write {}: {e}", path.display()))
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<String>) -> RunItem {
    RunItem {
        name: name.to_string(),
        outcome,
        reason,
    }
}

/// The last lines of a failed command's output.
fn failure(out: &Output) -> String {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = &lines[lines.len().saturating_sub(5)..];
    format!("exit {}: {}", out.status, tail.join(" | "))
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}
