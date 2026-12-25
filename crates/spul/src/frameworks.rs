//! The web apps `spul init` finds in a repository, and the tables of
//! `spul.toml` that run them. `spec/skills.md` ("Web frameworks") says what
//! it does with them.
//!
//! Everything here is read from the project's own files. What they do not
//! say becomes a comment in the tables, never a guess written as a fact.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::Value;
use spul_build::files::walk_code;

/// Directories whose projects are what tests read, not apps.
const SAMPLES: &[&str] = &[
    "fixtures",
    "__fixtures__",
    "testdata",
    "test",
    "tests",
    "__tests__",
    "spec",
];

const LOCKFILES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
];

/// What the Python adapter puts a project's packages in.
const PYTHON: &str = ".venv/bin/python";

/// The first port given out, as development servers sit on 3000 and 8000.
const FIRST_PORT: i64 = 4001;

/// One app, found by its framework.
#[derive(Debug)]
pub struct App {
    pub framework: &'static str,
    /// From the root, with `/` between its parts; empty for the root.
    pub dir: String,
    name: String,
    runs: Runs,
    /// What it needs that its files do not settle.
    notes: Vec<String>,
}

#[derive(Debug)]
enum Runs {
    Service(Service),
    /// A build that a static host serves.
    Files(Files),
    /// It is an app, but nothing in it says how to start it.
    Unknown,
}

#[derive(Debug, Default)]
struct Service {
    runtime: &'static str,
    start: Vec<String>,
    ready: Option<&'static str>,
    env: Vec<(&'static str, &'static str)>,
    workers: Vec<Vec<String>>,
    database: Option<Database>,
}

#[derive(Debug, Default)]
struct Database {
    /// Its further databases: variable and name.
    also: Vec<(String, String)>,
    migrate: Vec<String>,
    env: Vec<(&'static str, &'static str)>,
    /// From the root.
    inputs: BTreeSet<String>,
}

#[derive(Debug)]
struct Files {
    /// From the root.
    dir: String,
    base: Option<String>,
    /// Whether a path that names no file is the app's to route.
    routed: bool,
    /// The paths its development server sends to a back end.
    back_end: Vec<String>,
}

impl App {
    /// Whether there are tables for it.
    pub fn runs(&self) -> bool {
        !matches!(self.runs, Runs::Unknown)
    }

    /// Where it is, to say to a person.
    pub fn place(&self) -> &str {
        if self.dir.is_empty() {
            "the root"
        } else {
            &self.dir
        }
    }
}

/// The apps in the repository at `root` that `config`, its `spul.toml`,
/// does not name, in the order of their directories.
pub fn find(root: &Path, config: &toml::Table) -> io::Result<Vec<App>> {
    let files = walk_code(root).map_err(|e| io::Error::other(e.to_string()))?;
    let mut projects: BTreeMap<String, Project> = BTreeMap::new();
    for path in &files {
        let Some(path) = path.strip_prefix(root).ok().and_then(slashed) else {
            continue;
        };
        if path.split('/').any(|part| SAMPLES.contains(&part)) {
            continue;
        }
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", &path));
        if ["package.json", "pyproject.toml", "Gemfile"].contains(&name) {
            projects.insert(dir.into(), Project::new(root, dir));
        }
    }
    let named = Named::of(config);
    let mut apps = Vec::new();
    for project in projects.values() {
        if named.service(&project.dir) {
            continue;
        }
        let found = [javascript(project), python(project, &files), rails(project)];
        for app in found.into_iter().flatten() {
            let served = match &app.runs {
                Runs::Files(files) => named.files(&files.dir),
                _ => false,
            };
            if !served {
                apps.push(app);
            }
        }
    }
    Ok(apps)
}

/// The tables that run `apps`, to go at the end of `config`; empty when
/// there are none.
pub fn tables(apps: &[App], config: &toml::Table) -> String {
    let mut taken = Taken::of(config);
    let mut out = String::new();
    let mut services = Vec::new();
    for app in apps {
        if let Runs::Service(service) = &app.runs {
            let name = taken.name(&app.name);
            let port = taken.port();
            app.heading(&mut out, &name);
            write_service(&mut out, &name, &app.dir, port, service);
            services.push(name);
        }
    }
    let slice = match &services[..] {
        [] => None,
        [only] => Some(taken.slice(only)),
        _ => Some(taken.slice("app")),
    };
    if let Some(slice) = &slice {
        out.push_str(&format!(
            "[slices.{slice}]\nservices = {}\n\n",
            list(services.iter())
        ));
        match config.get("world") {
            None => out.push_str(&format!(
                "# Every test runs against these services. A request to anything else needs a\n\
                 # fixture or a tape.\n[world]\nslice = {}\n\n",
                quoted(slice)
            )),
            Some(world) if world.get("slice").is_none() => out.push_str(&format!(
                "# To run every test against them, add this to [world]: slice = {}\n\n",
                quoted(slice)
            )),
            Some(_) => {}
        }
    }
    for app in apps {
        let Runs::Files(files) = &app.runs else {
            continue;
        };
        let name = taken.fixture(&app.name);
        // A build and the back end it calls are one site, so where there is
        // one service, the build is served on its address.
        let host = match &services[..] {
            [only] if !files.back_end.is_empty() => only,
            _ => &name,
        };
        app.heading(&mut out, host);
        if host == &name && !files.back_end.is_empty() {
            out.push_str(&format!(
                "# It sends {} to a back end. Put the back end's service in the url below, or\n\
                 # answer those requests with fixtures or tapes.\n",
                files.back_end.join(" and ")
            ));
        }
        write_files(&mut out, &name, host, files);
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

impl App {
    fn heading(&self, out: &mut String, host: &str) {
        let place = match self.dir.as_str() {
            "" => String::new(),
            dir => format!(", in {dir}"),
        };
        out.push_str(&format!(
            "# {}{place}. Tests open http://{host}/.\n",
            self.framework
        ));
        for note in &self.notes {
            out.push_str(&format!("# {}\n", note.replace("{name}", host)));
        }
    }
}

fn write_service(out: &mut String, name: &str, dir: &str, port: i64, service: &Service) {
    out.push_str(&format!("[services.{name}]\n"));
    let port_said = port.to_string();
    let start = service
        .start
        .iter()
        .map(|word| word.replace(PORT, &port_said));
    out.push_str(&format!("start = {}\n", list(start)));
    if !dir.is_empty() {
        out.push_str(&format!("dir = {}\n", quoted(dir)));
    }
    out.push_str(&format!("runtime = {}\n", quoted(service.runtime)));
    out.push_str(&format!("port = {port}\n"));
    if let Some(ready) = service.ready {
        out.push_str(&format!("ready = {}\n", quoted(ready)));
    }
    if !service.env.is_empty() {
        out.push_str(&format!("env = {}\n", table(&service.env)));
    }
    if !service.workers.is_empty() {
        let workers: Vec<String> = service.workers.iter().map(|w| list(w.iter())).collect();
        out.push_str(&format!("workers = [{}]\n", workers.join(", ")));
    }
    let Some(database) = &service.database else {
        out.push('\n');
        return;
    };
    out.push_str(&format!("database = {}\n\n", quoted(name)));
    out.push_str(&format!("[databases.{name}]\nengine = \"postgres\"\n"));
    if !database.also.is_empty() {
        out.push_str(&format!("also = {}\n", table(&database.also)));
    }
    out.push_str(&format!("\n[databases.{name}.migrate]\n"));
    out.push_str(&format!("command = {}\n", list(database.migrate.iter())));
    if !dir.is_empty() {
        out.push_str(&format!("dir = {}\n", quoted(dir)));
    }
    if !database.env.is_empty() {
        out.push_str(&format!("env = {}\n", table(&database.env)));
    }
    out.push_str(&format!("inputs = {}\n\n", list(database.inputs.iter())));
}

fn write_files(out: &mut String, name: &str, host: &str, files: &Files) {
    out.push_str(&format!("[world.fixtures.{name}]\n"));
    out.push_str(&format!(
        "match = {{ url = {} }}\n",
        quoted(&format!("http://{host}/*"))
    ));
    let mut response = format!("dir = {}", quoted(&files.dir));
    if let Some(base) = &files.base {
        response.push_str(&format!(", base = {}", quoted(base)));
    }
    if files.routed {
        response.push_str(", fallback = \"index.html\"");
        if !files.back_end.is_empty() {
            let except = files.back_end.iter().map(|path| format!("{path}/*"));
            response.push_str(&format!(", except = {}", list(except)));
        }
    }
    out.push_str(&format!("response = {{ {response} }}\n\n"));
}

fn quoted(text: &str) -> String {
    toml::Value::String(text.into()).to_string()
}

fn list<S: AsRef<str>>(items: impl Iterator<Item = S>) -> String {
    let items: Vec<String> = items.map(|item| quoted(item.as_ref())).collect();
    format!("[{}]", items.join(", "))
}

fn table<K: AsRef<str>, V: AsRef<str>>(pairs: &[(K, V)]) -> String {
    let pairs: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("{} = {}", key.as_ref(), quoted(value.as_ref())))
        .collect();
    format!("{{ {} }}", pairs.join(", "))
}

/// The directories `spul.toml` names.
struct Named {
    services: BTreeSet<String>,
    files: BTreeSet<String>,
}

impl Named {
    fn of(config: &toml::Table) -> Named {
        let mut named = Named {
            services: BTreeSet::new(),
            files: BTreeSet::new(),
        };
        let dir = |table: &toml::Value| {
            let dir = table.get("dir").and_then(toml::Value::as_str);
            normal("", dir.unwrap_or(""))
        };
        named
            .services
            .extend(entries(config, "services").filter_map(|(_, service)| dir(service)));
        let migrates = entries(config, "databases").filter_map(|(_, base)| base.get("migrate"));
        named.services.extend(migrates.filter_map(dir));
        let worlds = config.get("world").into_iter().flat_map(|world| {
            let overrides = world.get("overrides").and_then(toml::Value::as_array);
            std::iter::once(world).chain(overrides.into_iter().flatten())
        });
        for world in worlds {
            let fixtures = world.get("fixtures").and_then(toml::Value::as_table);
            for (_, fixture) in fixtures.into_iter().flatten() {
                let response = fixture.get("response");
                if let Some(dir) = response.and_then(|r| r.get("dir")?.as_str()) {
                    named.files.extend(normal("", dir));
                }
            }
        }
        named
    }

    fn service(&self, dir: &str) -> bool {
        self.services.contains(dir)
    }

    fn files(&self, dir: &str) -> bool {
        self.files.contains(dir)
    }
}

fn entries<'t>(
    config: &'t toml::Table,
    key: &str,
) -> impl Iterator<Item = (&'t String, &'t toml::Value)> {
    let table = config.get(key).and_then(toml::Value::as_table);
    table.into_iter().flatten()
}

/// The names and ports in use.
struct Taken {
    /// Of services and databases, which share theirs here.
    names: BTreeSet<String>,
    slices: BTreeSet<String>,
    fixtures: BTreeSet<String>,
    ports: BTreeSet<i64>,
}

impl Taken {
    fn of(config: &toml::Table) -> Taken {
        let keys = |key| entries(config, key).map(|(name, _)| name.clone());
        let fixtures = config.get("world").and_then(|w| w.get("fixtures"));
        let fixtures = fixtures.and_then(toml::Value::as_table);
        Taken {
            // These name processes of Spul's own.
            names: ["browser", "spul", "test"]
                .map(String::from)
                .into_iter()
                .chain(keys("services"))
                .chain(keys("databases"))
                .collect(),
            slices: keys("slices").collect(),
            fixtures: fixtures
                .into_iter()
                .flatten()
                .map(|f| f.0.clone())
                .collect(),
            ports: entries(config, "services")
                .filter_map(|(_, service)| service.get("port")?.as_integer())
                .collect(),
        }
    }

    fn name(&mut self, name: &str) -> String {
        free(&mut self.names, name)
    }

    fn slice(&mut self, name: &str) -> String {
        self.slices.insert("test".into());
        free(&mut self.slices, name)
    }

    fn fixture(&mut self, name: &str) -> String {
        free(&mut self.fixtures, name)
    }

    fn port(&mut self) -> i64 {
        let port = (FIRST_PORT..).find(|port| !self.ports.contains(port));
        let port = port.unwrap_or(FIRST_PORT);
        self.ports.insert(port);
        port
    }
}

/// `name`, with a number if it is taken. In a variable's name `-` and `_`
/// read the same, so two names that differ only there are one.
fn free(taken: &mut BTreeSet<String>, name: &str) -> String {
    let same = |a: &str, b: &str| a.replace('-', "_") == b.replace('-', "_");
    let mut chosen = name.to_string();
    let mut n = 2;
    while taken.iter().any(|t| same(t, &chosen)) {
        chosen = format!("{name}-{n}");
        n += 1;
    }
    taken.insert(chosen.clone());
    chosen
}

/// `text` as a name `spul.toml` takes: `@acme/Web_shop` is `web_shop`.
fn name(text: &str) -> String {
    let last = text.rsplit('/').next().unwrap_or(text);
    let mut name = String::new();
    for c in last.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '_' {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_matches(['-', '_']);
    match name.starts_with(|c: char| c.is_ascii_lowercase()) {
        true => name.into(),
        false => format!("app-{name}").trim_end_matches('-').into(),
    }
}

/// A path as it is written in `spul.toml`.
fn slashed(path: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = path.iter().map(|part| part.to_str()).collect();
    Some(parts?.join("/"))
}

/// `path` as seen from `dir`, both from the root: without `.` and `..`.
/// `None` when it leads out of the repository.
fn normal(dir: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in dir.split('/').chain(path.split(['/', '\\'])) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// A directory with a manifest.
struct Project {
    root: PathBuf,
    dir: String,
}

impl Project {
    fn new(root: &Path, dir: &str) -> Project {
        Project {
            root: root.into(),
            dir: dir.into(),
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.root.join(&self.dir).join(path)
    }

    /// What a file holds; empty when it is not there or is no text.
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.at(path)).unwrap_or_default()
    }

    fn has(&self, path: &str) -> bool {
        self.at(path).exists()
    }

    /// The first of `names` that is there.
    fn first(&self, names: &[&str]) -> Option<String> {
        let found = names.iter().find(|name| self.at(name).is_file());
        found.map(|name| name.to_string())
    }

    /// `path` in it, from the root.
    fn path(&self, path: &str) -> Option<String> {
        normal(&self.dir, path)
    }

    /// Its last name, or the repository's.
    fn named(&self) -> String {
        let last = self.dir.rsplit('/').next().filter(|d| !d.is_empty());
        let root = self.root.file_name().and_then(|name| name.to_str());
        name(last.or(root).unwrap_or("app"))
    }

    /// The nearest of `names` in it or above it, from the root.
    fn nearest(&self, names: &[&str]) -> Option<String> {
        let mut dir = Some(self.dir.as_str());
        while let Some(at) = dir {
            for name in names {
                let path = normal(at, name)?;
                if self.root.join(&path).is_file() {
                    return Some(path);
                }
            }
            dir = match at.rsplit_once('/') {
                Some((above, _)) => Some(above),
                None if at.is_empty() => None,
                None => Some(""),
            };
        }
        None
    }

    /// The variables its example of an environment asks for, less those Spul
    /// or its tables set, as a note.
    fn asks_for(&self) -> Option<String> {
        const SET: &[&str] = &["DATABASE_URL", "REDIS_URL", "PORT", "NODE_ENV", "RAILS_ENV"];
        let example = self.first(&[".env.example", ".env.sample", ".env.template"])?;
        let text = self.read(&example);
        let names: BTreeSet<&str> = text
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                let (name, _) = line
                    .strip_prefix("export ")
                    .unwrap_or(line)
                    .split_once('=')?;
                let name = name.trim();
                let good = |c: char| c.is_ascii_alphanumeric() || c == '_';
                (!name.is_empty() && name.chars().all(good)).then_some(name)
            })
            .filter(|name| !SET.contains(name))
            .collect();
        if names.is_empty() {
            return None;
        }
        let names: Vec<&str> = names.into_iter().collect();
        Some(format!(
            "{example} asks for {}. Give those it cannot start or migrate without in env, there and in migrate, with values for tests alone.",
            names.join(", ")
        ))
    }
}

/// The note for an app with a Postgres driver and no command found that
/// builds its tables.
const NO_MIGRATE: &str = "It uses Postgres, and nothing found says how its tables are made. Declare it in [databases] with the command that makes them.";

// JavaScript.

/// What is read of a `package.json`.
struct Package {
    json: Value,
}

impl Package {
    /// Whether it needs `name` to run.
    fn needs(&self, name: &str) -> bool {
        self.json["dependencies"].get(name).is_some()
    }

    fn has(&self, name: &str) -> bool {
        self.needs(name) || self.json["devDependencies"].get(name).is_some()
    }

    /// The first of these scripts that starts one Node.js program and does
    /// nothing else, as a command that needs no shell. A `.env` file it
    /// reads is left out: it holds what a person's own machine uses.
    fn node(&self, scripts: &[&str]) -> Option<Vec<String>> {
        scripts.iter().find_map(|name| {
            let script = self.json["scripts"][name].as_str()?;
            if script.contains(['&', '|', ';', '<', '>', '$', '"', '\'', '`', '*', '%', '\\']) {
                return None;
            }
            let mut words = script.split_whitespace();
            if words.next() != Some("node") {
                return None;
            }
            let mut command = vec!["node".to_string()];
            while let Some(word) = words.next() {
                match word {
                    // It would start again on each change.
                    "--watch" => return None,
                    "--env-file" | "--env-file-if-exists" => {
                        words.next();
                    }
                    word if word.starts_with("--env-file") => {}
                    word => command.push(word.into()),
                }
            }
            (command.len() > 1).then_some(command)
        })
    }
}

fn javascript(project: &Project) -> Option<App> {
    let json = serde_json::from_str(&project.read("package.json")).ok()?;
    let package = Package { json };
    let named = package.json["name"].as_str().map_or(project.named(), name);
    let app = |framework, runs, notes| {
        Some(App {
            framework,
            dir: project.dir.clone(),
            name: named.clone(),
            runs,
            notes,
        })
    };
    if package.needs("next") {
        let config = project.config("next.config");
        let runs = match set_to(&config, "output").as_deref() {
            Some("export") => Runs::Files(Files {
                dir: project.path(&set_to(&config, "distDir").unwrap_or("out".into()))?,
                base: None,
                routed: false,
                back_end: Vec::new(),
            }),
            Some("standalone") => {
                let mut notes = vec![
                    "Its standalone server has no static files until the build copies public and .next/static beside it.".to_string(),
                ];
                let start = vec!["node".into(), ".next/standalone/server.js".into()];
                let runs = node_service(project, &package, start, &mut notes);
                return app("Next.js", runs, notes);
            }
            _ => {
                let start = [
                    "node".into(),
                    project.installed("next/dist/bin/next"),
                    "start".into(),
                ];
                let mut notes = Vec::new();
                let runs = node_service(project, &package, start.into(), &mut notes);
                return app("Next.js", runs, notes);
            }
        };
        return app("Next.js", runs, Vec::new());
    }
    if package.has("nuxt") {
        let mut notes = Vec::new();
        let start = vec!["node".into(), ".output/server/index.mjs".into()];
        let runs = node_service(project, &package, start, &mut notes);
        return app("Nuxt", runs, notes);
    }
    if package.needs("@angular/core") {
        return angular(project);
    }
    if package.needs("@nestjs/core") {
        let start = package.node(&["start:prod", "start"]);
        let start = start.unwrap_or_else(|| vec!["node".into(), "dist/main.js".into()]);
        let mut notes = Vec::new();
        let runs = node_service(project, &package, start, &mut notes);
        return app("NestJS", runs, notes);
    }
    // A page of its own tells an app from a library that Vite builds, and
    // these frameworks have servers of their own.
    let served = [
        "@sveltejs/kit",
        "@react-router/dev",
        "astro",
        "@remix-run/dev",
    ];
    if package.has("vite") && project.has("index.html") && !served.iter().any(|s| package.has(s)) {
        let framework = [
            ("react", "React with Vite"),
            ("vue", "Vue with Vite"),
            ("svelte", "Svelte with Vite"),
        ]
        .into_iter()
        .find(|(name, _)| package.has(name));
        if let Some((_, framework)) = framework {
            let config = project.config("vite.config");
            let out = set_to(&config, "outDir").unwrap_or("dist".into());
            let base = set_to(&config, "base")
                .filter(|base| base.len() > 1 && base.starts_with('/') && base.ends_with('/'));
            let files = Files {
                dir: project.path(&out)?,
                base,
                routed: true,
                back_end: after(&config, "proxy").map_or(Vec::new(), |at| paths(block(at))),
            };
            return app(framework, Runs::Files(files), Vec::new());
        }
    }
    if package.needs("express") {
        let mut notes = Vec::new();
        let runs = match package.node(&["start:prod", "start"]) {
            Some(start) => node_service(project, &package, start, &mut notes),
            None => Runs::Unknown,
        };
        return app("Express", runs, notes);
    }
    None
}

impl Project {
    /// What the configuration file `stem.*` holds, without the lines that
    /// are comments.
    fn config(&self, stem: &str) -> String {
        let names = ["ts", "js", "mjs", "mts", "cjs", "cts"].map(|e| format!("{stem}.{e}"));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.first(&names)
            .map_or(String::new(), |file| uncommented(&self.read(&file), "//"))
    }

    /// `path` in the `node_modules` it is installed in, from its directory:
    /// a workspace often installs into its root's.
    fn installed(&self, path: &str) -> String {
        let depth = self.dir.split('/').filter(|part| !part.is_empty()).count();
        (0..=depth)
            .map(|up| format!("{}node_modules/{path}", "../".repeat(up)))
            .find(|path| self.has(path))
            .unwrap_or_else(|| format!("node_modules/{path}"))
    }
}

fn node_service(
    project: &Project,
    package: &Package,
    start: Vec<String>,
    notes: &mut Vec<String>,
) -> Runs {
    let postgres = [
        "pg",
        "postgres",
        "@prisma/client",
        "@neondatabase/serverless",
    ];
    let mut database = None;
    // Prisma speaks to other databases too, and its schema says to which.
    let prisma = project.read("prisma/schema.prisma");
    let uses = postgres.iter().any(|name| {
        package.needs(name) && (*name != "@prisma/client" || prisma.contains("\"postgresql\""))
    });
    if uses {
        database = node_migrate(project, package);
        if database.is_none() {
            notes.push(NO_MIGRATE.into());
        }
    }
    notes.extend(project.asks_for());
    Runs::Service(Service {
        runtime: "node",
        start,
        ready: None,
        env: vec![("NODE_ENV", "production")],
        workers: package
            .node(&["worker", "start:worker"])
            .into_iter()
            .collect(),
        database,
    })
}

/// The command that builds its database: the project's own script, or its
/// ORM's.
fn node_migrate(project: &Project, package: &Package) -> Option<Database> {
    let mut inputs = BTreeSet::new();
    let own = package.node(&["db:migrate", "migrate", "migrate:deploy"]);
    let drizzle = ["ts", "js", "mjs"]
        .iter()
        .map(|ext| format!("drizzle.config.{ext}"))
        .find(|file| project.has(file));
    // Where drizzle-kit writes its migrations.
    let written = drizzle.as_ref().and_then(|file| {
        let config = uncommented(&project.read(file), "//");
        let out = set_to(&config, "out").unwrap_or("drizzle".into());
        project
            .path(&out)
            .filter(|out| project.root.join(out).is_dir())
    });
    let migrate = if let Some(own) = own {
        let script = own.iter().skip(1).find(|word| project.at(word).is_file())?;
        let dir = script.rsplit_once('/').map(|(dir, _)| dir);
        inputs.extend(
            project
                .path(dir.unwrap_or(script))
                .filter(|d| !d.is_empty()),
        );
        own
    } else if package.has("prisma") {
        inputs.insert(project.path("prisma")?);
        let prisma = project.installed("prisma/build/index.js");
        vec!["node".into(), prisma, "migrate".into(), "deploy".into()]
    } else if let (true, Some(config)) = (package.has("drizzle-kit"), &drizzle) {
        inputs.insert(project.path(config)?);
        let kit = project.installed("drizzle-kit/bin.cjs");
        vec!["node".into(), kit, "migrate".into()]
    } else {
        return None;
    };
    inputs.extend(written);
    inputs.extend(project.nearest(LOCKFILES));
    Some(Database {
        migrate,
        inputs,
        ..Database::default()
    })
}

/// The application of an Angular workspace. A workspace with several has the
/// first.
fn angular(project: &Project) -> Option<App> {
    let workspace: Value = serde_json::from_str(&project.read("angular.json")).ok()?;
    let projects = workspace["projects"].as_object()?;
    let (app, about) = projects
        .iter()
        .find(|(_, about)| about["projectType"] == "application")?;
    let targets = match &about["architect"] {
        Value::Null => &about["targets"],
        targets => targets,
    };
    let options = &targets["build"]["options"];
    let mut notes = Vec::new();
    if !options["ssr"].is_null() && options["ssr"] != false {
        notes.push("Its server renders pages too. Here its build is served as files alone.".into());
    }
    // A path is of the whole output, whose files for the browser go in a
    // directory of their own unless it says otherwise.
    let output = &options["outputPath"];
    let base = output.as_str().or(output["base"].as_str());
    let base = base.map_or_else(|| format!("dist/{app}"), String::from);
    let browser = output["browser"].as_str().unwrap_or("browser");
    let proxy = targets["serve"]["options"]["proxyConfig"].as_str();
    let proxy = proxy.map(|file| uncommented(&project.read(file), "//"));
    Some(App {
        framework: "Angular",
        dir: project.dir.clone(),
        name: name(app),
        runs: Runs::Files(Files {
            dir: project.path(&format!("{base}/{browser}"))?,
            base: None,
            routed: true,
            back_end: proxy.map_or(Vec::new(), |text| paths(&text)),
        }),
        notes,
    })
}

/// `text` without the lines that only comment.
fn uncommented(text: &str, mark: &str) -> String {
    let lines = text.lines().filter(|l| !l.trim_start().starts_with(mark));
    lines.collect::<Vec<_>>().join("\n")
}

/// What follows `key:` in a configuration written as JavaScript.
fn after<'t>(text: &'t str, key: &str) -> Option<&'t str> {
    text.match_indices(key).find_map(|(at, _)| {
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$' || c == '.';
        if text[..at].ends_with(word) {
            return None;
        }
        let rest = text[at + key.len()..].trim_start_matches(['"', '\'']);
        Some(rest.trim_start().strip_prefix(':')?.trim_start())
    })
}

/// The string that `key` is set to there.
fn set_to(text: &str, key: &str) -> Option<String> {
    let rest = after(text, key)?;
    let quote = rest.chars().next().filter(|c| ['"', '\''].contains(c))?;
    let (value, _) = rest[1..].split_once(quote)?;
    Some(value.into())
}

/// The braces `text` starts with and what is in them; nothing if it starts
/// with anything else.
fn block(text: &str) -> &str {
    let mut depth = 0;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &text[..at];
        }
    }
    text
}

/// The paths that are keys in `text`, such as a proxy's: `'/api': ...`.
fn paths(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for quote in ['"', '\''] {
        let parts: Vec<&str> = text.split(quote).collect();
        for pair in parts.windows(2) {
            let [path, then] = pair else { continue };
            let path = path.trim_end_matches(['*', '/']);
            let good = |c: char| c.is_ascii_alphanumeric() || "/-_.".contains(c);
            let is_path = path.starts_with('/') && path.len() > 1 && path.chars().all(good);
            if is_path && then.trim_start().starts_with(':') && !found.iter().any(|f| f == path) {
                found.push(path.into());
            }
        }
    }
    found
}

// Python.

fn python(project: &Project, files: &[PathBuf]) -> Option<App> {
    let table: toml::Table = toml::from_str(&project.read("pyproject.toml")).ok()?;
    let needs = requirements(&table);
    let needs = |name: &str| needs.iter().any(|(n, _)| n == name);
    let postgres = ["psycopg", "psycopg2", "psycopg2-binary", "asyncpg"];
    let postgres = postgres.iter().any(|name| needs(name));
    let named = table.get("project").and_then(|p| p.get("name")?.as_str());
    let named = named.map_or(project.named(), name);
    let run = |words: &[&str]| -> Vec<String> {
        let words = std::iter::once(&PYTHON).chain(words);
        words.map(|word| word.to_string()).collect()
    };
    let mut notes = Vec::new();
    let mut service = Service {
        runtime: "python",
        ..Service::default()
    };
    let mut inputs: BTreeSet<String> = project
        .nearest(&["uv.lock", "poetry.lock"])
        .into_iter()
        .collect();
    inputs.extend(project.path("pyproject.toml").filter(|_| inputs.is_empty()));
    let mut migrate = Vec::new();
    let framework = if needs("django") && project.has("manage.py") {
        // `config.settings` in manage.py: the package that also has wsgi.py.
        let manage = project.read("manage.py");
        let settings = manage
            .split(['"', '\''])
            .skip_while(|part| *part != "DJANGO_SETTINGS_MODULE")
            .nth(2)
            .unwrap_or("config.settings");
        let package = settings.split('.').next().unwrap_or("config");
        service.start = if needs("gunicorn") {
            notes.push("gunicorn does not run on Windows.".into());
            run(&["-m", "gunicorn", &format!("{package}.wsgi")])
        } else if needs("uvicorn") {
            run(&[
                "-m",
                "uvicorn",
                &format!("{package}.asgi:application"),
                "--port",
                PORT,
            ])
        } else {
            run(&["manage.py", "runserver", "--noreload", PORT])
        };
        notes.push(
            "With DEBUG off, its ALLOWED_HOSTS must hold {name} and localhost, and it must not send http to https.".into(),
        );
        if needs("django-tasks-db") {
            service.workers.push(run(&["manage.py", "db_worker"]));
        }
        migrate = run(&["manage.py", "migrate"]);
        // The settings are a module or a package of them.
        let path = settings.replace('.', "/");
        let module = [format!("{path}.py"), path];
        inputs.extend(
            module
                .iter()
                .find(|p| project.has(p))
                .and_then(|p| project.path(p)),
        );
        let own = project.at("");
        for file in files {
            let file = file.strip_prefix(&own).ok().and_then(slashed);
            let app = file.and_then(|f| {
                f.rsplit_once("/migrations/")
                    .map(|(app, _)| app.to_string())
            });
            if let Some(app) = app.filter(|app| !app.contains("/migrations")) {
                inputs.extend(project.path(&format!("{app}/migrations")));
            }
        }
        "Django"
    } else if needs("fastapi") {
        let main = project.first(&["main.py", "app/main.py", "src/main.py"]);
        let cli = needs("fastapi-cli") || standard(&table);
        let entry = table.get("tool").and_then(|t| t.get("fastapi")).is_some();
        if cli && (entry || main.is_some()) {
            service.start = run(&["-m", "fastapi", "run"]);
        } else if let (true, Some(main)) = (needs("uvicorn"), main) {
            let module = main.trim_end_matches(".py").replace('/', ".");
            service.start = run(&["-m", "uvicorn", &format!("{module}:app"), "--port", PORT]);
        }
        let alembic = ["alembic.ini", "migrations", "alembic"];
        let there: Vec<&&str> = alembic.iter().filter(|path| project.has(path)).collect();
        if needs("alembic") && !there.is_empty() {
            migrate = run(&["-m", "alembic", "upgrade", "heads"]);
            inputs.extend(there.iter().filter_map(|path| project.path(path)));
        }
        "FastAPI"
    } else if needs("flask") {
        "Flask"
    } else {
        return None;
    };
    if postgres && migrate.is_empty() {
        notes.push(NO_MIGRATE.into());
    } else if postgres {
        service.database = Some(Database {
            migrate,
            inputs,
            ..Database::default()
        });
    }
    let jobs = ["celery", "procrastinate", "dramatiq", "rq", "huey", "arq"];
    if let Some(jobs) = jobs.iter().find(|name| needs(name)) {
        notes.push(format!(
            "Its {jobs} jobs run in a process of their own. Give the command that starts it in workers."
        ));
    }
    notes.extend(project.asks_for());
    Some(App {
        framework,
        dir: project.dir.clone(),
        name: named,
        runs: match service.start.is_empty() {
            true => Runs::Unknown,
            false => Runs::Service(service),
        },
        notes,
    })
}

/// Stands for the service's port in a command that has to name it.
const PORT: &str = "{port}";

/// The packages a project needs to run, by their normal names, and what is
/// asked of each.
fn requirements(table: &toml::Table) -> Vec<(String, String)> {
    let normal = |name: &str| name.trim().to_ascii_lowercase().replace(['_', '.'], "-");
    let mut found = Vec::new();
    let listed = table
        .get("project")
        .and_then(|p| p.get("dependencies")?.as_array());
    for line in listed.into_iter().flatten().filter_map(toml::Value::as_str) {
        let good = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        let end = line.find(|c| !good(c)).unwrap_or(line.len());
        found.push((normal(&line[..end]), line[end..].to_string()));
    }
    let poetry = table.get("tool").and_then(|t| t.get("poetry"));
    let poetry = poetry.and_then(|p| p.get("dependencies")?.as_table());
    for (name, asked) in poetry.into_iter().flatten() {
        found.push((normal(name), asked.to_string()));
    }
    found
}

/// Whether it installs `fastapi[standard]`, which brings the `fastapi`
/// command.
fn standard(table: &toml::Table) -> bool {
    let needs = requirements(table);
    needs
        .iter()
        .any(|(name, asked)| name == "fastapi" && asked.contains("standard"))
}

// Ruby.

fn rails(project: &Project) -> Option<App> {
    let gemfile = uncommented(&project.read("Gemfile"), "#");
    let gem = |name: &str| {
        ['"', '\''].iter().any(|q| {
            let named = format!("gem {q}{name}{q}");
            gemfile
                .lines()
                .any(|line| line.trim_start().starts_with(&named))
        })
    };
    // An engine has the gem and no server of its own.
    if !gem("rails") || !project.has("bin/rails") || !project.has("config") {
        return None;
    }
    let run = |words: [&str; 3]| words.map(String::from).to_vec();
    let env = vec![("RAILS_ENV", "production"), ("SECRET_KEY_BASE_DUMMY", "1")];
    let mut notes = Vec::new();
    let production = uncommented(&project.read("config/environments/production.rb"), "#");
    if production.contains("config.force_ssl = true") {
        notes.push(
            "config.force_ssl sends every page to https, which nothing serves here. Read it from a variable, and turn that off in env.".into(),
        );
    }
    let mut service = Service {
        runtime: "ruby",
        start: run(["ruby", "bin/rails", "server"]),
        env: env.clone(),
        ..Service::default()
    };
    if project
        .read("config/routes.rb")
        .contains("rails/health#show")
    {
        service.ready = Some("/up");
    }
    if project.has("bin/jobs") {
        service.workers.push(vec!["ruby".into(), "bin/jobs".into()]);
        // Its jobs in threads: a process that forks is no use on Windows.
        service.env.push(("SOLID_QUEUE_SUPERVISOR_MODE", "async"));
    }
    if gem("sidekiq") {
        notes.push(
            "Its Sidekiq jobs need a Redis database in [databases], and Sidekiq in workers.".into(),
        );
    }
    if gem("pg") {
        let mut inputs: BTreeSet<String> = ["config", "db"]
            .iter()
            .filter(|path| project.has(path))
            .filter_map(|path| project.path(path))
            .collect();
        inputs.extend(project.nearest(&["Gemfile.lock"]));
        service.database = Some(Database {
            also: databases(&project.read("config/database.yml")),
            migrate: run(["ruby", "bin/rails", "db:prepare"]),
            env,
            inputs,
        });
    }
    notes.extend(project.asks_for());
    Some(App {
        framework: "Rails",
        dir: project.dir.clone(),
        name: project.named(),
        runs: Runs::Service(service),
        notes,
    })
}

/// The databases beside the primary one that `config/database.yml` gives
/// production, each with the variable Rails reads its URL from.
fn databases(text: &str) -> Vec<(String, String)> {
    let production = text
        .lines()
        .skip_while(|line| !line.starts_with("production:"))
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with([' ', '#']));
    let mut found = Vec::new();
    let mut depth = None;
    for line in production {
        let key = line.trim_start();
        let indent = line.len() - key.len();
        if key.is_empty() || key.starts_with('#') || *depth.get_or_insert(indent) != indent {
            continue;
        }
        let Some((key, value)) = key.split_once(':') else {
            continue;
        };
        // `database: shop` sets something; `cache:` and `cache: &x` open one.
        let value = value.trim();
        if (value.is_empty() || value.starts_with('&')) && key != "primary" && key != "<<" {
            found.push((format!("{}_DATABASE_URL", key.to_uppercase()), name(key)));
        }
    }
    found
}
