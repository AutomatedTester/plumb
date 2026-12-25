//! Harness pages built by a project's own Vite (`spec/components.md`): what
//! such a page is built from, and building it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use spul_protocol::tool::{ToolError, ToolResult};

use crate::components::{css_references, LOCKFILES};
use crate::npm::{imports, package_of, SOURCE_EXTENSIONS};
use crate::world::normalize;
use crate::{files, Commands};

/// The names Vite finds its configuration under, in its order.
const CONFIGS: &[&str] = &[
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.ts",
    "vite.config.cjs",
    "vite.config.mts",
    "vite.config.cts",
];

/// The files Vite reads the environment of a production build from.
const ENVIRONMENT: &[&str] = &[
    ".env",
    ".env.local",
    ".env.production",
    ".env.production.local",
];

/// Files that hold a component of a framework, with its script and styles.
const COMPONENTS: &[&str] = &["vue", "svelte"];

const STYLES: &[&str] = &["css", "scss", "sass", "less", "styl", "pcss", "postcss"];

/// Where a manifest names the packages its code can import.
const DEPENDENCIES: &[&str] = &[
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

/// Whether the package in `dir` is built by Vite: it depends on it, or has a
/// configuration for it.
pub(crate) fn builds(dir: &Path) -> bool {
    CONFIGS.iter().any(|c| dir.join(c).is_file()) || declared(dir).contains("vite")
}

/// The Vite that the package in `package` runs, as `vite <version>`.
pub(crate) fn version(root: &Path, package: &Path) -> String {
    let above = package.ancestors().take_while(|dir| dir.starts_with(root));
    let found = above
        .map(|dir| dir.join("node_modules/vite/package.json"))
        .find_map(|manifest| std::fs::read_to_string(manifest).ok());
    let version = found.and_then(|text| {
        let manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(manifest["version"].as_str()?.to_owned())
    });
    format!("vite {}", version.as_deref().unwrap_or("not installed"))
}

/// The packages the manifest in `dir` depends on.
fn declared(dir: &Path) -> BTreeSet<String> {
    let text = std::fs::read_to_string(dir.join("package.json")).unwrap_or_default();
    let manifest: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let tables = DEPENDENCIES.iter().filter_map(|t| manifest[t].as_object());
    tables.flat_map(|t| t.keys().cloned()).collect()
}

/// What a page is built from.
#[derive(Debug, Default)]
pub(crate) struct Reads {
    pub files: BTreeSet<PathBuf>,
    /// The packages its code imports by name.
    pub packages: BTreeSet<String>,
}

/// The files of a package's own directory, `dir`, that say how its code is
/// compiled.
pub(crate) fn settings(dir: &Path) -> ToolResult<Vec<PathBuf>> {
    let mut found = vec![];
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let path = entry.map_err(|e| files::io(dir, e))?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let settings = name.contains(".config.")
            || (name.starts_with('.') && name.contains("rc"))
            || (name.starts_with("tsconfig") && name.ends_with(".json"))
            || ENVIRONMENT.contains(&&*name);
        if settings && path.is_file() {
            found.push(path);
        }
    }
    Ok(found)
}

/// What Vite reads to build a page from `entries`, all in the repository at
/// `root`, for a component of the package in `package`.
///
/// Aliases, globs and modules that plugins make up are Vite's to resolve, and
/// asking it takes longer than the rest of the graph. So this follows the
/// imports it can resolve as Vite does, with the `paths` a `tsconfig.json`
/// gives an alias. When something in the code names a module it cannot find,
/// all the code of the package counts.
pub(crate) fn reads(
    root: &Path,
    package: &Path,
    config: Option<&Path>,
    entries: &[PathBuf],
) -> ToolResult<Reads> {
    let mut reads = Reads::default();
    // What decides how the code is compiled, wherever it is imported from.
    let mut configs = settings(package)?;
    configs.extend(config.map(Path::to_path_buf));
    let above = package.ancestors().take_while(|dir| dir.starts_with(root));
    let locks = above.flat_map(|dir| LOCKFILES.iter().map(move |lock| dir.join(lock)));
    reads.files.extend(locks.filter(|lock| lock.is_file()));
    // Served as they are, at the root of the app.
    let public = package.join("public");
    if public.is_dir() {
        reads.files.extend(files::walk_all(&public)?);
    }

    let project = Project::of(root, package);
    let mut whole = false;
    // What a configuration imports is read, but cannot make the whole
    // package count: it often names packages in ways of its own.
    for file in configs {
        project.follow(file, &mut reads);
    }
    for entry in entries {
        whole |= project.follow(entry.clone(), &mut reads);
    }
    if whole {
        reads.files.extend(files::walk_code(package)?);
    }
    Ok(reads)
}

/// A specifier, as code or a stylesheet writes it.
enum Named {
    /// Files it is found at.
    Files(Vec<PathBuf>),
    Package(String),
    /// Nothing in the repository's code.
    Elsewhere,
    Unknown,
}

struct Project<'a> {
    root: &'a Path,
    package: &'a Path,
    aliases: Vec<Alias>,
}

/// One entry of `compilerOptions.paths`: `@/*` and what it stands for.
struct Alias {
    before: String,
    /// What follows the `*`, or `None` when the entry has none.
    after: Option<String>,
    targets: Vec<PathBuf>,
}

impl Project<'_> {
    fn of<'a>(root: &'a Path, package: &'a Path) -> Project<'a> {
        let mut aliases = Vec::new();
        let entries = std::fs::read_dir(package).into_iter().flatten().flatten();
        let mut configs: Vec<_> = entries.map(|e| e.path()).collect();
        configs.sort();
        for path in configs {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with("tsconfig") && name.ends_with(".json") || name == "jsconfig.json" {
                aliases.extend(paths_of(&path));
            }
        }
        Project {
            root,
            package,
            aliases,
        }
    }

    /// Adds `file` and all it reaches to `reads`. Gives whether something in
    /// it names what cannot be found.
    fn follow(&self, file: PathBuf, reads: &mut Reads) -> bool {
        let mut unknown = false;
        let mut todo = vec![file];
        while let Some(file) = todo.pop() {
            let file = normalize(&file);
            if !file.starts_with(self.root) || !reads.files.insert(file.clone()) {
                continue;
            }
            let extension = file.extension().and_then(|e| e.to_str()).unwrap_or("");
            let component = COMPONENTS.contains(&extension);
            let code = component || SOURCE_EXTENSIONS.contains(&extension);
            let style = component || STYLES.contains(&extension);
            if !code && !style {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            // An Angular component can have its styles in its own module.
            let style = style || (text.contains("@Component") && text.contains("styles"));
            let mut named = Vec::new();
            if code {
                named.extend(imports(&text).iter().map(|s| self.find(&file, s, false)));
                // Which files these are is worked out as they are built.
                unknown |= text.contains("import.meta.glob") || text.contains("import(`");
            }
            if style {
                let imported = css_references(&text).into_iter();
                let imported = imported.filter(|(_, import)| *import).map(|(s, _)| s);
                let imported = imported.chain(style_uses(&text));
                named.extend(imported.map(|s| self.find(&file, &s, true)));
            }
            for found in named {
                match found {
                    Named::Files(files) => todo.extend(files),
                    Named::Package(name) => {
                        reads.packages.insert(name);
                    }
                    Named::Elsewhere => {}
                    Named::Unknown => unknown = true,
                }
            }
            // A picture in a template, `new URL("./worker.ts", ...)`, the
            // `url()` of a style: whatever else names a file that is there.
            for literal in literals(&text) {
                if let Named::Files(files) = self.find(&file, literal, false) {
                    todo.extend(files);
                }
            }
        }
        unknown
    }

    /// What `spec` in `file` names.
    fn find(&self, file: &Path, spec: &str, style: bool) -> Named {
        let spec = spec.split(['?', '#']).next().filter(|s| !s.is_empty());
        // `#name`: a package's own `imports`.
        let Some(spec) = spec else {
            return Named::Unknown;
        };
        if spec.starts_with("node:") || spec.contains("://") || spec.starts_with("sass:") {
            return Named::Elsewhere;
        }
        let dir = file.parent().unwrap_or(self.root);
        let is = |path: PathBuf| resolve(&path, style);
        let at_root = spec.strip_prefix('/');
        let beside = spec.starts_with('.') || (style && at_root.is_none());
        if let Some(found) = beside.then(|| is(dir.join(spec))).flatten() {
            return Named::Files(vec![found]);
        }
        if let Some(spec) = at_root {
            let found = is(self.package.join(spec));
            return match found.or_else(|| is(self.package.join("public").join(spec))) {
                Some(found) => Named::Files(vec![found]),
                None => Named::Unknown,
            };
        }
        for alias in &self.aliases {
            let targets = alias.of(spec);
            let found: Vec<_> = targets.iter().cloned().filter_map(is).collect();
            if !found.is_empty() {
                return Named::Files(found);
            }
            // A library as it is built, whose manifest says which file it is.
            let built = targets.iter().filter(|t| t.join("package.json").is_file());
            let built: Vec<_> = built.flat_map(|t| files::walk_all(t)).flatten().collect();
            if !built.is_empty() {
                return Named::Files(built);
            }
        }
        let above = self.package.ancestors();
        let mut above = above.take_while(|dir| dir.starts_with(self.root));
        // Sass writes some with a `~`.
        match package_of(spec.strip_prefix('~').unwrap_or(spec)) {
            Some(name) if above.any(|dir| declared(dir).contains(name)) => {
                Named::Package(name.to_owned())
            }
            _ => Named::Unknown,
        }
    }
}

impl Alias {
    /// The paths that `spec` can stand for.
    fn of(&self, spec: &str) -> Vec<PathBuf> {
        let Some(after) = &self.after else {
            let same = spec == self.before;
            return self.targets.iter().filter(|_| same).cloned().collect();
        };
        let star = spec.strip_prefix(&*self.before);
        let star = star.and_then(|rest| rest.strip_suffix(&**after));
        let Some(star) = star else { return Vec::new() };
        let filled = |t: &PathBuf| PathBuf::from(t.to_string_lossy().replacen('*', star, 1));
        self.targets.iter().map(filled).collect()
    }
}

/// The `compilerOptions.paths` of the `tsconfig.json` at `path`.
fn paths_of(path: &Path) -> Vec<Alias> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let config: serde_json::Value = serde_json::from_str(&plain_json(&text)).unwrap_or_default();
    let options = &config["compilerOptions"];
    let base = path.parent().unwrap_or(Path::new(""));
    let base = base.join(options["baseUrl"].as_str().unwrap_or("."));
    let paths = options["paths"].as_object().into_iter().flatten();
    paths
        .map(|(alias, targets)| {
            let (before, after) = match alias.split_once('*') {
                Some((before, after)) => (before, Some(after.to_owned())),
                None => (&**alias, None),
            };
            let targets = targets.as_array().into_iter().flatten();
            Alias {
                before: before.to_owned(),
                after,
                targets: targets
                    .filter_map(|t| Some(base.join(t.as_str()?)))
                    .collect(),
            }
        })
        .collect()
}

/// A `tsconfig.json` without the comments and trailing commas that JSON does
/// not allow.
pub(crate) fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                out.push(c);
                out.extend(chars.next());
                continue;
            }
            '"' => quoted = !quoted,
            '/' if !quoted && chars.peek() == Some(&'/') => {
                while chars.next_if(|c| *c != '\n').is_some() {}
                continue;
            }
            '/' if !quoted && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                continue;
            }
            ']' | '}' if !quoted && out.trim_end().ends_with(',') => {
                out.truncate(out.trim_end().len() - 1);
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

/// The file `path` names: as written, with an extension that code or a
/// stylesheet may leave out, as a Sass partial, or as a directory's index.
fn resolve(path: &Path, style: bool) -> Option<PathBuf> {
    let path = normalize(path);
    if path.is_file() {
        return Some(path);
    }
    if !style {
        return crate::world::resolve(&path);
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let names = [name.clone(), format!("_{name}")];
    let named = names.iter().map(|name| path.with_file_name(name));
    let index = ["index", "_index"].iter().map(|name| path.join(name));
    named
        .chain(index)
        .flat_map(|path| {
            let with = |ext: &&str| PathBuf::from(format!("{}.{ext}", path.display()));
            let mut all = vec![path.clone()];
            all.extend(STYLES.iter().map(with));
            all
        })
        .find(|path| path.is_file())
}

/// What the `@use`, `@forward` and `@reference` of a stylesheet name.
fn style_uses(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for rule in ["@use", "@forward", "@reference"] {
        for (at, _) in text.match_indices(rule) {
            let rest = text[at + rule.len()..].trim_start();
            let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
            let named = quote.and_then(|q| rest[1..].split(q).next());
            out.extend(named.map(str::to_owned));
        }
    }
    out
}

/// What is between quotes, or between the brackets of a `url()`, on one line
/// and with a `/` in it.
fn literals(text: &str) -> impl Iterator<Item = &str> {
    let parts = text
        .lines()
        .flat_map(|line| line.split(['"', '\'', '`', '(', ')']));
    parts.filter(|part| part.contains('/') && !part.contains(char::is_whitespace))
}

/// What to build a page from.
pub(crate) struct Order<'a> {
    pub root: &'a Path,
    /// The component's package, which Vite runs in.
    pub package: &'a Path,
    pub config: Option<&'a Path>,
    /// Where Vite writes, which is there and empty.
    pub out: &'a Path,
    /// Where to write what was built, which is not in `out`.
    pub report: &'a Path,
    /// The directory below `out` for what the page loads, with `/`.
    pub assets: &'a str,
    /// The page's own module.
    pub entry: &'a str,
    /// The files that the entry's specifiers name.
    pub modules: BTreeMap<String, PathBuf>,
    /// The text of those Spul has.
    pub sources: BTreeMap<&'a str, &'a str>,
}

/// What Vite built.
#[derive(Debug, Deserialize)]
pub(crate) struct Built {
    /// The project's `base`, which its code finds what it loads under.
    pub base: String,
    /// The entry's file, relative to where Vite wrote.
    pub entry: String,
    /// The stylesheets to load before it.
    pub css: Vec<String>,
}

const BUILD: &str = include_str!("harness/vite.mjs");

/// Builds a page. `Err` is Spul's own failure or a Vite that is not there;
/// `Ok(Err(why))` is the project's.
pub(crate) fn build(commands: &Commands, order: &Order<'_>) -> ToolResult<Result<Built, String>> {
    let internal = |why: String| ToolError::Internal(why);
    let input = serde_json::to_vec(&serde_json::json!({
        "root": order.root,
        "out": order.out,
        "report": order.report,
        "assets": order.assets,
        "entry": order.entry,
        "modules": order.modules,
        "sources": order.sources,
        "config": order.config,
    }))
    .map_err(|e| internal(e.to_string()))?;
    let mut cmd = Command::new("node");
    cmd.args(["--input-type=module", "-e", BUILD])
        .current_dir(order.package)
        // As `vite build` sets it, whatever Spul itself runs under.
        .env_remove("NODE_ENV");
    let what = "node (build a harness page with vite)";
    let done = crate::timing::noted(commands, what, &mut cmd, Some(&input))
        .map_err(|e| internal(format!("cannot run node: {e}")))?;
    let why = String::from_utf8_lossy(&done.stderr).trim().to_owned();
    match done.status.code() {
        Some(0) => {
            let text = std::fs::read_to_string(order.report).unwrap_or_default();
            serde_json::from_str(&text)
                .map(Ok)
                .map_err(|e| internal(format!("Vite did not say what it built: {e}: {why}")))
        }
        Some(2) => Ok(Err(why)),
        _ => Err(internal(format!(
            "Vite could not build the harness page: {why}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        write(
            t.path(),
            &[
                ("package-lock.json", "{}"),
                (
                    "shop/package.json",
                    r#"{"dependencies": {"vue": "3", "@fontsource/inter": "5"}, "devDependencies": {"vite": "8"}}"#,
                ),
                ("shop/vite.config.ts", "import { alias } from './build/alias';"),
                ("shop/build/alias.ts", "export const alias = {};"),
                (
                    "shop/tsconfig.app.json",
                    "{ // Vite's own\n \"compilerOptions\": { \"paths\": { \"@/*\": [\"./src/*\"], }, /* and */ } }",
                ),
                ("shop/public/logo.svg", "<svg/>"),
                ("shop/src/unrelated.ts", "export {};"),
            ],
        );
        write(t.path(), files);
        t
    }

    /// What a page of `shop/src/A.vue` reads, but for what each page does.
    fn read(t: &tempfile::TempDir) -> (Vec<String>, Vec<String>) {
        let root = t.path();
        let entry = [root.join("shop/src/A.vue")];
        let found = reads(root, &root.join("shop"), None, &entry).unwrap();
        let mut files: Vec<_> = found
            .files
            .iter()
            .map(|f| f.strip_prefix(root).unwrap().to_string_lossy())
            .map(|f| f.replace('\\', "/"))
            .collect();
        for always in [
            "package-lock.json",
            "shop/build/alias.ts",
            "shop/public/logo.svg",
            "shop/tsconfig.app.json",
            "shop/vite.config.ts",
        ] {
            assert!(files.iter().any(|f| f == always), "{always}: {files:?}");
            files.retain(|f| f != always);
        }
        (files, found.packages.into_iter().collect())
    }

    #[test]
    fn a_page_reads_what_its_components_name() {
        let t = project(&[
            (
                "shop/src/A.vue",
                "<script setup lang=\"ts\">\nimport { ref } from 'vue';\n\
                 import B from '@/parts/B.vue';\nimport icon from './icon.svg?raw';\n\
                 const w = new Worker(new URL('./w.ts', import.meta.url));\n</script>\n\
                 <template><img src=\"@/assets/mug.png\"><img src=\"/logo.svg\"></template>\n\
                 <style lang=\"scss\">\n@use 'colors' as c;\n@import '@fontsource/inter/400.css';\n</style>",
            ),
            ("shop/src/parts/B.vue", "<style src=\"./b.css\"></style>"),
            ("shop/src/parts/b.css", "a { background: url(../assets/dot.png) }"),
            ("shop/src/icon.svg", ""),
            ("shop/src/w.ts", "import './w2';"),
            ("shop/src/w2.ts", ""),
            ("shop/src/_colors.scss", "@forward 'sass:math';"),
            ("shop/src/assets/mug.png", ""),
            ("shop/src/assets/dot.png", ""),
        ]);
        let (files, packages) = read(&t);
        assert_eq!(
            files,
            [
                "shop/src/A.vue",
                "shop/src/_colors.scss",
                "shop/src/assets/dot.png",
                "shop/src/assets/mug.png",
                "shop/src/icon.svg",
                "shop/src/parts/B.vue",
                "shop/src/parts/b.css",
                "shop/src/w.ts",
                "shop/src/w2.ts",
            ]
        );
        assert_eq!(packages, ["@fontsource/inter", "vue"]);
    }

    #[test]
    fn what_only_vite_can_resolve_makes_the_whole_package_count() {
        for code in [
            "import x from '~icons/mug';",
            "import x from 'virtual:pages';",
            "import x from '#shared/x';",
            "import x from './gone';",
            "const all = import.meta.glob('./parts/*.vue');",
            "const one = (n) => import(`./parts/${n}.vue`);",
        ] {
            let t = project(&[("shop/src/A.vue", &format!("<script>{code}</script>"))]);
            let (files, _) = read(&t);
            assert!(files.iter().any(|f| f == "shop/src/unrelated.ts"), "{code}");
        }
    }

    #[test]
    fn a_package_is_vite_s_by_its_manifest_or_its_configuration() {
        let t = project(&[("lib/package.json", "{}"), ("old/vite.config.mjs", "")]);
        assert!(builds(&t.path().join("shop")));
        assert!(builds(&t.path().join("old")));
        assert!(!builds(&t.path().join("lib")));
    }
}
