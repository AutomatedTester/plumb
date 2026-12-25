//! The Ruby adapter: every directory with a `Gemfile`, built and tested the
//! way a Ruby project is.
//!
//! - A project is named after its gemspec, or else its directory. Edges
//!   come from the gems its `Gemfile.lock` takes from directories of the
//!   repository (`gem "core", path: "../core"`).
//! - Building a project is `bundle install`, where and how the project's own
//!   Bundler settings say, and only when `bundle check` finds a gem missing.
//! - Its tests run with the project's own command: `bin/rails test:all` or
//!   `bin/rails spec` in a Rails application, `rake test` where the
//!   `Rakefile` has a test task, else `rspec`, or each test file with
//!   Minitest. A project can have both Minitest tests and RSpec examples.
//!   Each case is one item, which Spul reads from a reporter of its own that
//!   the project knows nothing of.
//! - A Rails application whose test database is not there yet has it made,
//!   with `bin/rails db:create`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::Deserialize;
use spul_protocol::{
    protocol::{ItemOutcome, RunItem},
    tool::{ToolError, ToolResult},
};

use crate::{files, one_by_one, BuildAdapter, Commands, Target, TargetKind, Timed};

const PREFIX: &str = "rb:";

/// What makes a directory a project.
pub const GEMFILE: &str = "Gemfile";

/// Directories skipped at the top of a project: what Rails, Bundler and
/// coverage tools write there, gems that `rake build` made and dependencies.
pub const SKIP_DIRS: &[&str] = &[
    "coverage",
    "log",
    "node_modules",
    "pkg",
    "storage",
    "target",
    "tmp",
];

/// Paths in a project that are written and not read: installed gems, and
/// the assets a Rails application compiles.
pub const SKIP_PATHS: &[&str] = &["vendor/bundle", "public/assets", "app/assets/builds"];

/// What a Ruby process loads to tell Spul of each test, by file name.
const REPORTER: [(&str, &str); 2] = [
    ("spul_report.rb", include_str!("ruby/spul_report.rb")),
    ("spul_rspec.rb", include_str!("ruby/spul_rspec.rb")),
];

/// The most of a failure's message a reason keeps.
const MAX_REASON: usize = 2000;

#[derive(Debug, Clone)]
pub struct Ruby {
    root: PathBuf,
    ruby: OsString,
    commands: Commands,
}

impl Ruby {
    /// The adapter for the projects under `root`, run with `SPUL_RUBY`, or
    /// else the `ruby` on the path, which a version manager may pick for each
    /// project.
    pub fn new(root: impl Into<PathBuf>) -> Ruby {
        let ruby = std::env::var_os("SPUL_RUBY")
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "ruby".into());
        Ruby {
            root: root.into(),
            ruby,
            commands: Commands::default(),
        }
    }

    /// Whether any project lives under the root. A directory that cannot be
    /// read counts, so that its error is reported, not ignored.
    pub fn has_projects(&self) -> bool {
        let mut dirs = Vec::new();
        discover(&self.root, &self.root, &mut dirs).is_err() || !dirs.is_empty()
    }
}

impl BuildAdapter for Ruby {
    fn name(&self) -> &str {
        "ruby"
    }

    fn run_among(&mut self, commands: Commands) {
        self.commands = commands;
    }

    fn targets(&self) -> ToolResult<Vec<Target>> {
        let projects = self.projects()?;
        projects
            .iter()
            .map(|p| {
                let mut found = inputs(&p.dir, &p.nested)?;
                let mut deps = BTreeSet::new();
                for gem in p.local_gems() {
                    let mut known = false;
                    for q in projects.iter().filter(|q| gem.is(q)) {
                        known = true;
                        if q.dir != p.dir {
                            deps.insert(format!("{PREFIX}{}", q.name));
                        }
                    }
                    // One with no Gemfile of its own is no target, so its
                    // files feed this one's hash.
                    let inside = gem.dir.starts_with(&self.root) && gem.dir != self.root;
                    if !known && inside && !p.dir.starts_with(&gem.dir) && gem.dir.is_dir() {
                        found.extend(inputs(&gem.dir, &[])?);
                    }
                }
                found.sort();
                found.dedup();
                Ok(Target {
                    id: format!("{PREFIX}{}", p.name),
                    kind: if p.is_application() {
                        TargetKind::Binary
                    } else {
                        TargetKind::Library
                    },
                    inputs: found,
                    deps: deps.into_iter().collect(),
                    stamps: vec![self.version(p)],
                })
            })
            .collect()
    }

    fn build(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        let projects = self.projects()?;
        targets
            .iter()
            .map(|t| {
                Ok(match self.install(find(&projects, t)?)? {
                    None => item(t, ItemOutcome::Pass, None),
                    Some(why) => item(t, ItemOutcome::Fail, Some(why)),
                })
            })
            .collect()
    }

    fn test(&self, targets: &[String]) -> ToolResult<Vec<RunItem>> {
        self.test_at(targets, None)
    }

    /// Each node's tests, with `SPUL_DEP_HASH` set to its hash.
    fn test_hashed_nodes(
        &self,
        nodes: &[&[String]],
        hashes: &[&str],
    ) -> Vec<ToolResult<Vec<RunItem>>> {
        self.test_timed_nodes(nodes, hashes)
            .into_iter()
            .map(|(ran, _)| ran)
            .collect()
    }

    fn test_timed_nodes(&self, nodes: &[&[String]], hashes: &[&str]) -> Vec<Timed> {
        one_by_one(nodes, hashes, |targets, hash| {
            self.test_at(targets, Some(hash))
        })
    }

    /// Every project's Ruby files parse.
    fn check(&self) -> ToolResult<Vec<RunItem>> {
        let mut items = Vec::new();
        for p in self.projects()? {
            let name = format!("check: ruby syntax {}", p.name);
            let sources: Vec<String> = inputs(&p.dir, &p.nested)?
                .iter()
                .filter(|f| is_source(f))
                .map(|f| f.to_string_lossy().into_owned())
                .collect();
            if sources.is_empty() {
                items.push(item(&name, ItemOutcome::Pass, None));
                continue;
            }
            let mut cmd = self.ruby(&p, None);
            cmd.args(["-W0", "-Eutf-8", "-e", PARSE]);
            let out = self.run(&mut cmd, Some(sources.join("\n").as_bytes()))?;
            items.push(if out.status.success() {
                item(&name, ItemOutcome::Pass, None)
            } else {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let why = stdout.lines().map(str::trim).find(|l| !l.is_empty());
                let why = why.map_or_else(|| failure(&out), str::to_owned);
                item(&name, ItemOutcome::Fail, Some(why))
            });
        }
        Ok(items)
    }
}

/// Parses each file named on stdin, and says what is wrong with the first
/// that does not.
const PARSE: &str = r##"
$stdin.each_line(chomp: true) do |path|
  RubyVM::InstructionSequence.compile_file(path)
rescue SyntaxError => e
  # Ruby 3.4 and later point at the place in the code, and say why after it.
  why = e.message[/\^+ (.+)/, 1]
  puts [e.message.lines.first.strip, why].compact.join(" ")
  exit 1
end
"##;

/// Requires each of the test files it is given, as `rake test` would.
const LOAD: &str = "ARGV.each { |f| require File.expand_path(f) }";

struct Project {
    /// The gemspec's name, or else the directory's, or else, where two
    /// projects would share it, the path from the root.
    name: String,
    dir: PathBuf,
    /// Whether it is a gem: it has a gemspec.
    gem: bool,
    /// The directories of the projects inside this one, which are not its
    /// own sources or tests.
    nested: Vec<PathBuf>,
}

/// A gem that a `Gemfile.lock` takes from a directory.
struct LocalGem {
    dir: PathBuf,
    names: Vec<String>,
}

impl LocalGem {
    /// Whether `p` is this gem. A `path:` can name a directory of several.
    fn is(&self, p: &Project) -> bool {
        self.dir == p.dir || (p.gem && p.dir.starts_with(&self.dir) && self.names.contains(&p.name))
    }
}

impl Project {
    fn is_rails(&self) -> bool {
        self.dir.join("bin/rails").is_file() && self.dir.join("config/application.rb").is_file()
    }

    fn is_application(&self) -> bool {
        self.dir.join("config.ru").is_file() || self.is_rails()
    }

    fn lockfile(&self) -> String {
        std::fs::read_to_string(self.dir.join("Gemfile.lock")).unwrap_or_default()
    }

    /// Whether the project's `Gemfile.lock` has the gem `name`.
    fn locks(&self, name: &str) -> bool {
        let gem = format!("    {name} (");
        self.lockfile().lines().any(|l| l.starts_with(&gem))
    }

    fn local_gems(&self) -> Vec<LocalGem> {
        local_gems(&self.lockfile())
            .into_iter()
            .map(|(remote, names)| LocalGem {
                dir: plain(&self.dir.join(remote)),
                names,
            })
            .collect()
    }

    /// The project's files under `dir` whose name `is` a test's.
    fn tests(&self, dir: &str, is: impl Fn(&str) -> bool) -> ToolResult<Vec<PathBuf>> {
        let dir = self.dir.join(dir);
        let mut found = inputs(&self.dir, &self.nested)?;
        found.retain(|f| {
            let name = f.file_name().map(|n| n.to_string_lossy());
            f.starts_with(&dir) && name.is_some_and(|n| is(&n))
        });
        Ok(found)
    }

    /// Whether `rake test` runs its tests.
    fn has_test_task(&self) -> bool {
        ["Rakefile", "rakefile", "Rakefile.rb"].iter().any(|name| {
            std::fs::read_to_string(self.dir.join(name)).is_ok_and(|text| {
                let mut code = text.lines().filter(|l| !l.trim_start().starts_with('#'));
                code.any(|l| l.contains("TestTask"))
            })
        })
    }
}

/// How a project's tests are run.
#[derive(Debug, PartialEq, Eq)]
enum Suite {
    RailsTest,
    RailsSpec,
    RakeTest,
    Rspec,
    /// With Minitest or whatever else its test files load.
    Files(Vec<PathBuf>),
}

impl Suite {
    /// The suites of `p`, whose gems are installed: which are there decides.
    fn of(p: &Project) -> ToolResult<Vec<Suite>> {
        let mut suites = Vec::new();
        let tests = p.tests("test", |n| {
            n.ends_with("_test.rb") || (n.starts_with("test_") && n.ends_with(".rb"))
        })?;
        let specs = p.tests("spec", |n| n.ends_with("_spec.rb"))?;
        let rspec = !specs.is_empty() && p.locks("rspec-core");
        // A Minitest project can keep its tests in spec/.
        if !tests.is_empty() || (!specs.is_empty() && !rspec) {
            suites.push(if p.is_rails() && !tests.is_empty() {
                Suite::RailsTest
            } else if p.has_test_task() {
                Suite::RakeTest
            } else {
                // Its helper is loaded by the tests that need it.
                let helper = |f: &PathBuf| f.file_name().is_some_and(|n| n == "test_helper.rb");
                let mut files = if rspec {
                    tests
                } else {
                    [tests, specs].concat()
                };
                files.retain(|f| !helper(f));
                Suite::Files(files)
            });
        }
        if rspec {
            suites.push(if p.is_rails() && p.locks("rspec-rails") {
                Suite::RailsSpec
            } else {
                Suite::Rspec
            });
        }
        Ok(suites)
    }
}

/// One line of what the reporter wrote.
#[derive(Deserialize)]
#[serde(untagged)]
enum Reported {
    Case {
        name: String,
        outcome: ItemOutcome,
        reason: Option<String>,
    },
    Ran {
        #[serde(rename = "ran")]
        _framework: String,
    },
}

impl Ruby {
    fn projects(&self) -> ToolResult<Vec<Project>> {
        let mut dirs = Vec::new();
        discover(&self.root, &self.root, &mut dirs)?;
        dirs.sort();
        let mut projects = Vec::new();
        for dir in &dirs {
            let gemspec = gemspec(dir)?;
            // `.` has no name until it is looked up.
            let named = || {
                dir.canonicalize()
                    .ok()?
                    .file_name()?
                    .to_str()
                    .map(str::to_owned)
            };
            projects.push(Project {
                gem: gemspec.is_some(),
                name: gemspec.or_else(named).unwrap_or_else(|| "app".into()),
                dir: dir.clone(),
                nested: dirs
                    .iter()
                    .filter(|d| *d != dir && d.starts_with(dir))
                    .cloned()
                    .collect(),
            });
        }
        let mut times: BTreeMap<String, usize> = BTreeMap::new();
        for p in &projects {
            *times.entry(p.name.clone()).or_default() += 1;
        }
        for p in projects.iter_mut().filter(|p| times[&p.name] > 1) {
            let path = p.dir.strip_prefix(&self.root).unwrap_or(&p.dir);
            if !path.as_os_str().is_empty() {
                p.name = path.to_string_lossy().replace('\\', "/");
            }
        }
        Ok(projects)
    }

    /// The version of the Ruby that runs the project, such as `ruby 3.3.6
    /// (2024-11-05 revision 75015d4c1f) [x86_64-linux]`. A `Gemfile` alone
    /// may be there for one tool of a project in another language, so a
    /// machine without Ruby still has a graph: only building the target fails.
    fn version(&self, p: &Project) -> String {
        let mut cmd = Command::new(&self.ruby);
        cmd.arg("--version").current_dir(&p.dir);
        crate::timing::noted(&self.commands, "ruby --version", &mut cmd, None)
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .unwrap_or_else(|| "no ruby".into())
    }

    /// Installs the project's gems, unless they are. Answers with why its
    /// build failed, if it did.
    fn install(&self, p: &Project) -> ToolResult<Option<String>> {
        let out = self.run(self.bundle(p).arg("check"), None)?;
        if out.status.success() {
            return Ok(None);
        }
        let out = self.run(self.bundle(p).args(["install", "--quiet"]), None)?;
        Ok((!out.status.success()).then(|| format!("bundle install failed: {}", failure(&out))))
    }

    /// Runs the named targets' tests; with `dep_hash`, they see it as
    /// `SPUL_DEP_HASH`.
    fn test_at(&self, targets: &[String], dep_hash: Option<&str>) -> ToolResult<Vec<RunItem>> {
        let projects = self.projects()?;
        let mut items = Vec::new();
        for t in targets {
            let p = find(&projects, t)?;
            // Nothing to run, so nothing to install for it.
            if Suite::of(p)?.is_empty() {
                continue;
            }
            if let Some(why) = self.install(p)? {
                let why = format!("build failed: {why}");
                items.push(item(t, ItemOutcome::Fail, Some(why)));
                continue;
            }
            let mut found = Vec::new();
            // Again: installing may have written the lockfile.
            for suite in Suite::of(p)? {
                found.extend(self.run_suite(p, &suite, dep_hash)?);
            }
            found.sort_by(|a, b| a.name.cmp(&b.name));
            items.extend(found);
        }
        Ok(items)
    }

    fn run_suite(
        &self,
        p: &Project,
        suite: &Suite,
        dep_hash: Option<&str>,
    ) -> ToolResult<Vec<RunItem>> {
        let (mut out, mut reported) = self.run_tests(p, suite, dep_hash)?;
        // No test ran, so this is no second try at one.
        let none_ran = !reported.iter().any(|r| matches!(r, Reported::Case { .. }));
        if p.is_rails() && !out.status.success() && none_ran && no_database(&out) {
            let made = self.run(self.ruby(p, None).args(["bin/rails", "db:create"]), None)?;
            if !made.status.success() {
                let why = format!("bin/rails db:create failed: {}", failure(&made));
                return Ok(vec![item(&p.target(), ItemOutcome::Fail, Some(why))]);
            }
            (out, reported) = self.run_tests(p, suite, dep_hash)?;
        }
        // A framework Spul cannot read says only how it went.
        let unread = reported.is_empty();
        let mut found: Vec<RunItem> = reported
            .into_iter()
            .filter_map(|r| match r {
                Reported::Case {
                    name,
                    outcome,
                    reason,
                } => {
                    let name = format!("{}::{name}", p.name);
                    Some(item(&name, outcome, reason.map(|r| clip(&r))))
                }
                Reported::Ran { .. } => None,
            })
            .collect();
        if !out.status.success() && found.iter().all(|i| i.outcome != ItemOutcome::Fail) {
            found.push(item(&p.target(), ItemOutcome::Fail, Some(failure(&out))));
        } else if out.status.success() && unread {
            found.push(item(&p.target(), ItemOutcome::Pass, None));
        }
        Ok(found)
    }

    /// Runs one of the project's suites, and reads what was reported.
    fn run_tests(
        &self,
        p: &Project,
        suite: &Suite,
        dep_hash: Option<&str>,
    ) -> ToolResult<(Output, Vec<Reported>)> {
        let scratch = Scratch::new()?;
        for (name, text) in REPORTER {
            let at = scratch.0.join(name);
            std::fs::write(&at, text)
                .map_err(|e| internal(format!("cannot write {}: {e}", at.display())))?;
        }
        let mut cmd = match suite {
            Suite::RailsTest | Suite::RailsSpec => self.ruby(p, dep_hash),
            _ => self.bundle(p),
        };
        match suite {
            Suite::RailsTest => cmd.args(["bin/rails", "test:all"]),
            Suite::RailsSpec => cmd.args(["bin/rails", "spec"]),
            Suite::RakeTest => cmd.args(["exec", "rake", "test"]),
            Suite::Rspec => cmd.args(["exec", "rspec"]),
            Suite::Files(files) => {
                cmd.args(["exec", "ruby", "-Ilib", "-Itest", "-Ispec", "-e", LOAD]);
                // Short, as a command line on Windows has to be.
                cmd.args(files.iter().map(|f| f.strip_prefix(&p.dir).unwrap_or(f)))
            }
        };
        if let Some(hash) = dep_hash {
            cmd.env("SPUL_DEP_HASH", hash);
        }
        let opt = std::env::var("RUBYOPT").unwrap_or_default();
        cmd.env("SPUL_RUBY_REPORT", &scratch.0)
            // By name, as RUBYOPT cannot hold a path with a space in it.
            .env("RUBYLIB", first_on("RUBYLIB", &scratch.0))
            .env(
                "RUBYOPT",
                format!("{} -rspul_report", unbundled(&opt)).trim(),
            );
        if matches!(suite, Suite::Rspec | Suite::RailsSpec) {
            let opts = std::env::var("SPEC_OPTS").unwrap_or_default();
            let ours = "--require spul_rspec --format progress --format SpulRspec";
            cmd.env("SPEC_OPTS", format!("{opts} {ours}").trim());
        }
        let out = self.run(&mut cmd, None)?;
        let mut reported = Vec::new();
        for file in files::walk(&scratch.0, &[])? {
            if !file.extension().is_some_and(|e| e == "jsonl") {
                continue;
            }
            let text = std::fs::read_to_string(&file).map_err(|e| files::io(&file, e))?;
            for line in text.lines() {
                let read = serde_json::from_str(line);
                reported.push(read.map_err(|e| {
                    internal(format!("cannot read what a test reported, {line:?}: {e}"))
                })?);
            }
        }
        Ok((out, reported))
    }

    /// `ruby`, run in the project as nothing but Spul had started it.
    fn ruby(&self, p: &Project, dep_hash: Option<&str>) -> Command {
        let mut cmd = Command::new(&self.ruby);
        cmd.current_dir(&p.dir)
            .stdin(Stdio::null())
            // Tests must not reach the database a shell is set up for.
            .env("RAILS_ENV", "test")
            .env("RACK_ENV", "test")
            // Spul may run under another project's Bundler.
            .env_remove("BUNDLE_GEMFILE")
            .env_remove("BUNDLE_BIN_PATH")
            .env_remove("BUNDLER_SETUP")
            .env_remove("BUNDLER_VERSION")
            // Only the node being tested names a hash; one Spul inherited
            // from a script that ran it would be another node's.
            .env_remove("SPUL_DEP_HASH");
        // `bundle`, and the `ruby` it runs, are the ones beside this one.
        let own = Path::new(&self.ruby).parent();
        if let Some(bin) = own.filter(|d| !d.as_os_str().is_empty()) {
            cmd.env("PATH", first_on("PATH", bin));
        }
        if let Ok(opt) = std::env::var("RUBYOPT") {
            cmd.env("RUBYOPT", unbundled(&opt));
        }
        if let Some(hash) = dep_hash {
            cmd.env("SPUL_DEP_HASH", hash);
        }
        cmd
    }

    /// `bundle`, found by the project's own `ruby`: on Windows it is a batch
    /// file, which cannot be started by its name.
    fn bundle(&self, p: &Project) -> Command {
        let mut cmd = self.ruby(p, None);
        cmd.args(["-S", "bundle"]);
        cmd
    }

    fn run(&self, cmd: &mut Command, input: Option<&[u8]>) -> ToolResult<Output> {
        let program = cmd.get_program().to_string_lossy().to_string();
        crate::timing::output(&self.commands, "ruby", cmd, input)
            .map_err(|e| internal(format!("cannot run {program}: {e}")))
    }
}

impl Project {
    fn target(&self) -> String {
        format!("{PREFIX}{}", self.name)
    }
}

/// `RUBYOPT` without what `bundle exec` puts there.
fn unbundled(opt: &str) -> String {
    let words = opt.split_whitespace();
    let kept: Vec<&str> = words
        .filter(|w| !(w.starts_with("-r") && w.ends_with("bundler/setup")))
        .collect();
    kept.join(" ")
}

/// The list of directories in the variable `name`, with `dir` first.
fn first_on(name: &str, dir: &Path) -> OsString {
    let rest = std::env::var_os(name).unwrap_or_default();
    let dirs = std::iter::once(dir.to_path_buf())
        .chain(std::env::split_paths(&rest).filter(|d| !d.as_os_str().is_empty()));
    std::env::join_paths(dirs).unwrap_or_else(|_| dir.into())
}

/// Whether a Rails application stopped because its database is not made.
fn no_database(out: &Output) -> bool {
    [&out.stderr, &out.stdout]
        .iter()
        .any(|text| String::from_utf8_lossy(text).contains("ActiveRecord::NoDatabaseError"))
}

/// A temporary directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> ToolResult<Scratch> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("spul-ruby-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)
            .map_err(|e| internal(format!("cannot create {}: {e}", dir.display())))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The directories a `Gemfile.lock` takes gems from, as it spells them,
/// each with the names of its gems.
fn local_gems(lockfile: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    let mut local = false;
    for line in lockfile.lines() {
        if !line.starts_with(' ') {
            local = line.trim_end() == "PATH";
        } else if let Some(remote) = line.strip_prefix("  remote: ").filter(|_| local) {
            out.push((remote.trim_end().to_owned(), Vec::new()));
        } else if let (true, Some(gem), Some(last)) =
            (local, line.strip_prefix("    "), out.last_mut())
        {
            // Six spaces are what a gem needs, not a gem.
            if let Some((name, _)) = gem.split_once(" (").filter(|_| !gem.starts_with(' ')) {
                last.1.push(name.to_owned());
            }
        }
    }
    out
}

/// The name of the one gemspec in `dir`.
fn gemspec(dir: &Path) -> ToolResult<Option<String>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let name = entry.map_err(|e| files::io(dir, e))?.file_name();
        let name = name.to_string_lossy();
        if let Some(stem) = name.strip_suffix(".gemspec").filter(|s| !s.is_empty()) {
            found.push(stem.to_owned());
        }
    }
    Ok((found.len() == 1).then(|| found.remove(0)))
}

/// The directories from `dir` down holding a `Gemfile`; `around` is the
/// nearest project it is in, or else the root.
fn discover(dir: &Path, around: &Path, out: &mut Vec<PathBuf>) -> ToolResult<()> {
    let mut around = around;
    if dir.join(GEMFILE).is_file() {
        around = dir;
        out.push(dir.to_path_buf());
    }
    for entry in std::fs::read_dir(dir).map_err(|e| files::io(dir, e))? {
        let entry = entry.map_err(|e| files::io(dir, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| files::io(&path, e))?;
        if kind.is_dir() && !written(around, &path) {
            discover(&path, around, out)?;
        }
    }
    Ok(())
}

/// Whether tools write the directory `path` somewhere in `project`.
fn written(project: &Path, path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy());
    let name = name.unwrap_or_default();
    let is_project = project.join(GEMFILE).is_file();
    let at_top = match is_project {
        true => SKIP_DIRS,
        false => files::SKIP_DIRS,
    };
    name.starts_with('.')
        || name == "node_modules"
        || files::SKIP_ALWAYS.contains(&name.as_ref())
        || path.join("pyvenv.cfg").is_file()
        || (path.parent() == Some(project) && at_top.contains(&name.as_ref()))
        || (is_project && SKIP_PATHS.iter().any(|p| path == project.join(p)))
}

/// Every file of the project under `dir`, sorted: its sources, tests,
/// `Gemfile` and lockfile, without what its tools write and nested projects.
/// npm packages installed below it count as the record of what is installed.
fn inputs(dir: &Path, nested: &[PathBuf]) -> ToolResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for entry in std::fs::read_dir(&at).map_err(|e| files::io(&at, e))? {
            let entry = entry.map_err(|e| files::io(&at, e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| files::io(&path, e))?;
            if kind.is_dir() {
                let records = files::installed(&path);
                if !records.is_empty() && at != dir {
                    out.extend(records);
                } else if !written(dir, &path) && !nested.contains(&path) {
                    todo.push(path);
                }
            } else if kind.is_file() || std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Whether a file is Ruby as it stands: what generators fill in is not.
fn is_source(path: &Path) -> bool {
    let ruby = |e: &std::ffi::OsStr| e == "rb" || e == "rake" || e == "gemspec";
    path.extension().is_some_and(ruby) && !path.components().any(|c| c.as_os_str() == "templates")
}

/// `path` without its `.` and `..`, which a lockfile's directories have.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

fn find<'a>(projects: &'a [Project], target: &str) -> ToolResult<&'a Project> {
    let name = target
        .strip_prefix(PREFIX)
        .ok_or_else(|| internal(format!("{target} is not a Ruby target")))?;
    projects
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| internal(format!("no Ruby project named {name}")))
}

fn item(name: &str, outcome: ItemOutcome, reason: Option<String>) -> RunItem {
    RunItem {
        name: name.to_string(),
        outcome,
        reason,
    }
}

/// `reason`, cut at [`MAX_REASON`] bytes on a character boundary.
fn clip(reason: &str) -> String {
    if reason.len() <= MAX_REASON {
        return reason.to_owned();
    }
    let end = (0..=MAX_REASON)
        .rev()
        .find(|i| reason.is_char_boundary(*i))
        .unwrap_or(0);
    format!("{}…", &reason[..end])
}

/// The error line of a failed run, else its first line of output.
fn failure(out: &Output) -> String {
    let code = out
        .status
        .code()
        .map_or("a signal".to_string(), |c| format!("code {c}"));
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    // RSpec shows the code that raised, and then the error's class on a line
    // of its own.
    let is_error = |l: &&str| {
        (l.contains("Error") && !l.starts_with("Failure/Error:")) || l.starts_with("Could not")
    };
    let at = lines.iter().position(is_error).unwrap_or(0);
    match lines.get(at) {
        Some(l) if l.ends_with(':') => {
            let rest = lines.get(at + 1).copied().unwrap_or_default();
            format!("exited with {code}: {}", clip(&format!("{l} {rest}")))
        }
        Some(l) => format!("exited with {code}: {}", clip(l)),
        None => format!("exited with {code}"),
    }
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, p: &str, c: &str) {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, c).unwrap();
    }

    fn rel(root: &Path, p: &Path) -> String {
        let p = p.strip_prefix(root).unwrap();
        p.to_string_lossy().replace('\\', "/")
    }

    fn suites(root: &Path) -> Vec<Suite> {
        let ruby = Ruby::new(root);
        Suite::of(&ruby.projects().unwrap()[0]).unwrap()
    }

    /// `core`, a gem; `shop`, a Rails application that takes it from its
    /// directory; and what tools write in both.
    fn repo() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        for file in [
            "libs/core-gem/Gemfile",
            "libs/core-gem/core.gemspec",
            "libs/core-gem/lib/core.rb",
            "libs/core-gem/lib/core/tmp/kept.rb",
            "libs/core-gem/pkg/core-0.1.0.gem",
            "libs/core-gem/.bundle/config",
            "libs/loose/lib/loose.rb",
            "shop/Gemfile",
            "shop/config.ru",
            "shop/app/models/cart.rb",
            "shop/app/assets/builds/tailwind.css",
            "shop/log/test.log",
            "shop/node_modules/x/Gemfile",
            "shop/public/404.html",
            "shop/public/assets/app-1.css",
            "shop/storage/x",
            "shop/tmp/cache/x",
            "shop/vendor/bundle/ruby/3.3.0/gems/x/Gemfile",
            "shop/vendor/javascript/x.js",
            "shop/engines/pay/Gemfile",
            "shop/engines/pay/lib/pay.rb",
            "node_modules/x/Gemfile",
        ] {
            write(r, file, "");
        }
        write(
            r,
            "shop/Gemfile.lock",
            "PATH\n  remote: ../libs/core-gem\n  specs:\n    core (0.1.0)\n      rake (>= 1)\n\n\
             PATH\n  remote: ../libs/loose\n  specs:\n    loose (0.1.0)\n\n\
             GEM\n  remote: https://rubygems.org/\n  specs:\n    rake (13.0.0)\n",
        );
        t
    }

    #[test]
    fn reads_projects_edges_and_inputs_from_every_gemfile() {
        let t = repo();
        let mut targets = Ruby::new(t.path()).targets().unwrap();
        targets.sort_by(|a, b| a.id.cmp(&b.id));
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["rb:core", "rb:pay", "rb:shop"]);
        let (core, shop) = (&targets[0], &targets[2]);
        assert!(core.deps.is_empty());
        assert_eq!(shop.deps, ["rb:core"]);
        assert_eq!(core.kind, TargetKind::Library);
        assert_eq!(shop.kind, TargetKind::Binary);
        let of = |target: &Target| -> Vec<String> {
            target.inputs.iter().map(|p| rel(t.path(), p)).collect()
        };
        assert_eq!(
            of(core),
            [
                "libs/core-gem/Gemfile",
                "libs/core-gem/core.gemspec",
                "libs/core-gem/lib/core/tmp/kept.rb",
                "libs/core-gem/lib/core.rb",
            ]
        );
        // A gem with no Gemfile is no target: whoever uses it hashes it.
        assert_eq!(
            of(shop),
            [
                "libs/loose/lib/loose.rb",
                "shop/Gemfile",
                "shop/Gemfile.lock",
                "shop/app/models/cart.rb",
                "shop/config.ru",
                "shop/public/404.html",
                "shop/vendor/javascript/x.js",
            ]
        );
        assert!(core.stamps[0].starts_with("ruby "), "{:?}", core.stamps);
    }

    #[test]
    fn a_gem_that_loads_itself_has_no_edge_to_itself() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "core/Gemfile", "");
        write(t.path(), "core/core.gemspec", "");
        write(
            t.path(),
            "core/Gemfile.lock",
            "PATH\n  remote: .\n  specs:\n    core (0.1.0)\n",
        );
        let targets = Ruby::new(t.path()).targets().unwrap();
        assert_eq!(targets[0].id, "rb:core");
        assert!(targets[0].deps.is_empty());
    }

    #[test]
    fn one_path_can_hold_several_gems() {
        let t = tempfile::tempdir().unwrap();
        for gem in ["pay", "ship", "other"] {
            write(t.path(), &format!("engines/{gem}/Gemfile"), "");
            write(t.path(), &format!("engines/{gem}/{gem}.gemspec"), "");
        }
        write(t.path(), "app/Gemfile", "");
        write(
            t.path(),
            "app/Gemfile.lock",
            "PATH\n  remote: ../engines\n  specs:\n    pay (1)\n      other\n    ship (1)\n",
        );
        let targets = Ruby::new(t.path()).targets().unwrap();
        let app = targets.iter().find(|t| t.id == "rb:app").unwrap();
        assert_eq!(app.deps, ["rb:pay", "rb:ship"]);
        assert!(!app.inputs.iter().any(|i| i.ends_with("pay.gemspec")));
    }

    #[test]
    fn projects_that_share_a_name_go_by_their_paths() {
        let t = tempfile::tempdir().unwrap();
        for dir in ["a/web", "b/web", "c/api"] {
            write(t.path(), &format!("{dir}/Gemfile"), "");
        }
        let targets = Ruby::new(t.path()).targets().unwrap();
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["rb:a/web", "rb:b/web", "rb:api"]);
    }

    #[test]
    fn a_repository_without_a_gemfile_has_no_projects() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "node_modules/x/Gemfile", "");
        write(t.path(), "Rakefile", "");
        assert!(!Ruby::new(t.path()).has_projects());
        write(t.path(), "ios/Gemfile", "");
        assert!(Ruby::new(t.path()).has_projects());
    }

    #[test]
    fn a_machine_without_ruby_still_has_a_graph() {
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "ios/Gemfile", "");
        let mut ruby = Ruby::new(t.path());
        ruby.ruby = "spul-no-such-ruby".into();
        assert_eq!(ruby.targets().unwrap()[0].stamps, ["no ruby"]);
        let e = ruby.build(&["rb:ios".into()]).unwrap_err();
        assert!(e.to_string().contains("spul-no-such-ruby"), "{e}");
        // It has no tests, so it needs nothing installed to run them.
        assert_eq!(ruby.test(&["rb:ios".into()]).unwrap(), []);
    }

    #[test]
    fn each_projects_own_command_runs_its_tests() {
        let locked = |gems: &[&str]| {
            let gems = gems.iter().map(|g| format!("    {g} (1.0)\n"));
            format!("GEM\n  specs:\n{}", gems.collect::<String>())
        };
        /// What it is, its files, its gems and its suites.
        type Case<'a> = (&'a str, &'a [&'a str], &'a [&'a str], Vec<Suite>);
        let cases: [Case; 9] = [
            ("nothing", &[], &[], vec![]),
            (
                "rails",
                &[
                    "bin/rails",
                    "config/application.rb",
                    "test/models/x_test.rb",
                ],
                &["minitest"],
                vec![Suite::RailsTest],
            ),
            (
                "rails with both",
                &[
                    "bin/rails",
                    "config/application.rb",
                    "test/x_test.rb",
                    "spec/x_spec.rb",
                ],
                &["rspec-core", "rspec-rails"],
                vec![Suite::RailsTest, Suite::RailsSpec],
            ),
            (
                "a new rails application",
                &["bin/rails", "config/application.rb", "test/models/.keep"],
                &[],
                vec![],
            ),
            (
                "rake",
                &["Rakefile", "test/test_x.rb"],
                &[],
                vec![Suite::RakeTest],
            ),
            (
                "rspec, whatever the Rakefile",
                &["Rakefile", "spec/x_spec.rb"],
                &["rspec-core"],
                vec![Suite::Rspec],
            ),
            (
                "minitest's specs",
                &["Rakefile", "spec/x_spec.rb"],
                &["minitest"],
                vec![Suite::RakeTest],
            ),
            (
                "files",
                &["test/test_helper.rb", "test/x_test.rb"],
                &[],
                vec![Suite::Files(vec!["test/x_test.rb".into()])],
            ),
            ("only a helper", &["spec/spec_helper.rb"], &[], vec![]),
        ];
        for (what, files, gems, expected) in cases {
            let t = tempfile::tempdir().unwrap();
            write(t.path(), "Gemfile", "");
            write(t.path(), "Gemfile.lock", &locked(gems));
            for file in files {
                write(t.path(), file, "Minitest::TestTask.create\n");
            }
            let mut found = suites(t.path());
            for suite in &mut found {
                if let Suite::Files(files) = suite {
                    let short = files.iter().map(|f| rel(t.path(), f).into());
                    *files = short.collect();
                }
            }
            assert_eq!(found, expected, "{what}");
        }
    }

    #[test]
    fn what_bundler_adds_to_rubyopt_is_left_out() {
        assert_eq!(unbundled("-W0 -rbundler/setup --yjit"), "-W0 --yjit");
        assert_eq!(unbundled("-r/x/lib/bundler/setup"), "");
        assert_eq!(unbundled("-rset"), "-rset");
    }

    #[test]
    fn a_long_message_is_cut_between_characters() {
        let cut = clip(&"é".repeat(MAX_REASON));
        assert!(cut.len() <= MAX_REASON + '…'.len_utf8());
        assert!(cut.ends_with("é…"));
        assert_eq!(clip("short"), "short");
    }
}
