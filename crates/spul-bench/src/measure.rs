//! Measuring: `measures.toml` says how, and each kind of measurement here
//! takes the samples.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::json;
use spul_protocol::{
    performance::Unit,
    protocol::{ItemOutcome, Method, Outcome, Platform, PlatformName, RunResult},
};

use crate::{
    samples::{self, Edit},
    spul::{Daemon, Spul},
    turns::Turns,
};

/// Where a repository keeps how its budgets are measured.
pub const MEASURES: &str = "crates/spul-bench/measures.toml";

/// How one budget is measured: an entry of `measures.toml`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Measure {
    Session {},
    Tap {},
    Edit {
        /// The sample project; this repository when absent.
        sample: Option<String>,
        file: PathBuf,
        find: String,
        replace: String,
        /// The filter for the tests the edit affects.
        tests: String,
    },
    Idle {
        packages: u32,
        /// Tests in each package.
        tests: u32,
        /// Source modules in each package.
        modules: u32,
    },
    Size {
        files: Vec<PathBuf>,
    },
    /// Read from a CI run by `spul-bench ci-job`, so nothing here takes it.
    Ci {},
}

/// The Spul checkouts a measurement reads, which are one unless a commit is
/// compared with another.
#[derive(Debug, Clone, Copy)]
pub struct Dirs<'a> {
    /// The one that says what to measure: the budgets, the measurements and the
    /// sample projects. Both commits do the same work.
    pub ours: &'a Path,
    /// The one being measured, that the binary was built from.
    pub tested: &'a Path,
}

/// The most one number may take to measure, so that one that hangs does not
/// keep the others from being measured.
const CEILING: Duration = Duration::from_secs(5 * 60);

/// Samples of one number, and where the app ran if one did.
#[derive(Debug)]
pub struct Samples {
    pub values: Vec<f64>,
    pub platform: Option<Platform>,
}

/// Reads `measures.toml`: each budget's measurement by its id.
pub fn read(repo: &Path) -> Result<BTreeMap<String, Measure>, String> {
    let text = std::fs::read_to_string(repo.join(MEASURES))
        .map_err(|e| format!("cannot read {MEASURES}: {e}"))?;
    toml::from_str(&text).map_err(|e| format!("{MEASURES}: {e}"))
}

impl Measure {
    /// How many samples to take when nobody says.
    pub fn usual_samples(&self) -> u32 {
        match self {
            Measure::Session {} | Measure::Tap {} => 20,
            Measure::Edit { .. } | Measure::Idle { .. } => 10,
            Measure::Size { .. } | Measure::Ci {} => 1,
        }
    }

    /// Takes `n` samples in `unit` with `spul`, setting up and taking each
    /// sample in a turn of its own.
    pub async fn take(
        &self,
        spul: &Spul,
        dirs: Dirs<'_>,
        unit: Unit,
        n: u32,
        turns: &Turns,
    ) -> Result<Samples, String> {
        let platform = {
            let _turn = turns.next().await;
            platform(spul).await?
        };
        // Cutting it off stops its daemon and puts an edited file back.
        let values = tokio::select! {
            values = self.values(spul, dirs, unit, n, turns) => values?,
            () = turns.spent(CEILING) => {
                return Err(format!("it took over {} minutes", CEILING.as_secs() / 60));
            }
        };
        Ok(Samples { values, platform })
    }

    async fn values(
        &self,
        spul: &Spul,
        dirs: Dirs<'_>,
        unit: Unit,
        n: u32,
        turns: &Turns,
    ) -> Result<Vec<f64>, String> {
        let Dirs { ours, tested } = dirs;
        match (self, unit) {
            (Measure::Session {}, Unit::Ms) => session(spul, ours, n, turns).await,
            (Measure::Tap {}, Unit::Ms | Unit::Count) => tap(spul, ours, unit, n, turns).await,
            (
                Measure::Edit {
                    sample,
                    file,
                    find,
                    replace,
                    tests,
                },
                Unit::Ms,
            ) => {
                let copied = match sample {
                    Some(name) => Some(samples::copy(ours, name)?),
                    None => None,
                };
                let project = copied.as_ref().map_or(tested, |dir| dir.path());
                let edit = Edit::new(project.join(file), find, replace)?;
                edit_to_result(spul, project, edit, tests, n, turns).await
            }
            (
                Measure::Idle {
                    packages,
                    tests,
                    modules,
                },
                Unit::Ms,
            ) => {
                let project = samples::large(*packages, *tests, *modules)?;
                idle(spul, project.path(), packages * tests, n, turns).await
            }
            (Measure::Size { files }, Unit::Bytes) => size(tested, files),
            (Measure::Ci {}, _) => Err("spul-bench ci-job takes it, from a CI run".to_owned()),
            _ => Err(format!("this measurement does not give {unit:?}")),
        }
    }
}

/// Samples taken and not kept, while the daemon and the browser warm up.
const WARM_UP: u32 = 3;

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// Where a session of `spul` runs its app: its browser and that browser's
/// version, which `session.new` does not say yet.
async fn platform(spul: &Spul) -> Result<Option<Platform>, String> {
    let Some(browser) = &spul.browser else {
        return Ok(None);
    };
    let variable = match browser.as_str() {
        "chrome" => "SPUL_CHROME",
        "firefox" => "SPUL_FIREFOX",
        other => return Err(format!("this spul-bench cannot measure on {other}")),
    };
    // Without it, who picks the browser is chromedriver, and it does not say.
    let binary = std::env::var_os(variable)
        .ok_or_else(|| format!("set {variable} to the {browser} to measure on"))?;
    let out = tokio::process::Command::new(&binary)
        .arg("--version")
        .output()
        .await
        .map_err(|e| format!("cannot run {binary:?} for its version: {e}"))?;
    let said = String::from_utf8_lossy(&out.stdout);
    let version = said
        .split_whitespace()
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .ok_or_else(|| format!("{binary:?} --version gave no version: {said}"))?;
    Ok(Some(Platform {
        name: PlatformName::Web,
        browser: Some(browser.clone()),
        version: Some(version.to_owned()),
        form: None,
    }))
}

async fn session(spul: &Spul, repo: &Path, n: u32, turns: &Turns) -> Result<Vec<f64>, String> {
    let turn = turns.next().await;
    let project = samples::copy(repo, "small-page")?;
    let mut daemon = spul.up(project.path()).await?;
    let mut values = Vec::new();
    drop(turn);
    for i in 0..WARM_UP + n {
        let _turn = turns.next().await;
        let start = Instant::now();
        let session = daemon.call(Method::SessionNew, json!({})).await?;
        let took = ms(start);
        daemon
            .call(Method::SessionEnd, json!({"session": session["session"]}))
            .await?;
        if i >= WARM_UP {
            values.push(took);
        }
    }
    let _turn = turns.next().await;
    drop(daemon);
    Ok(values)
}

async fn tap(
    spul: &Spul,
    repo: &Path,
    unit: Unit,
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let turn = turns.next().await;
    let project = samples::copy(repo, "small-page")?;
    let mut daemon = spul.up(project.path()).await?;
    let session = daemon.call(Method::SessionNew, json!({})).await?;
    let id = &session["session"];
    daemon
        .call(
            Method::AppOpen,
            json!({"session": id, "url": "http://mugs.test/"}),
        )
        .await?;
    let mut values = Vec::new();
    drop(turn);
    for i in 0..WARM_UP + n {
        let _turn = turns.next().await;
        let params = json!({
            "session": id,
            "intent": "tap",
            "locator": {"role": "button", "name": "Add to cart"},
        });
        let start = Instant::now();
        let reply = daemon.call(Method::ActPerform, params).await?;
        let took = ms(start);
        if reply["outcome"] != "pass" {
            return Err(format!("a tap did not pass: {reply}"));
        }
        if i >= WARM_UP {
            values.push(match unit {
                Unit::Count => daemon.round_trips(Method::ActPerform)? as f64,
                _ => took,
            });
        }
    }
    let _turn = turns.next().await;
    let state = json!({
        "session": id,
        "locator": {"role": "status", "name": format!("{} in cart", WARM_UP + n)},
        "expect": {"visible": true},
    });
    // Every tap reached the page, or the numbers are of something else.
    let counted = daemon.call(Method::AssertState, state).await?;
    if counted["outcome"] != "pass" {
        return Err(format!("the page did not count every tap: {counted}"));
    }
    drop(daemon);
    Ok(values)
}

/// Runs the tests that changed, of those `filter` keeps. At least one has to
/// run and all have to pass, or there was nothing to time.
async fn affected(daemon: &mut Daemon, filter: &str) -> Result<(), String> {
    let params = json!({"selection": "affected", "filter": filter});
    let reply = daemon.call(Method::TestRun, params).await?;
    let run: RunResult = serde_json::from_value(reply)
        .map_err(|e| format!("test.run gave an unreadable result: {e}"))?;
    let ran = run.items.iter().any(|i| i.outcome == ItemOutcome::Pass);
    match run.outcome {
        Outcome::Pass if ran => Ok(()),
        _ => {
            let said: Vec<String> = run
                .items
                .iter()
                .map(|i| {
                    format!(
                        "{} {:?}: {}",
                        i.name,
                        i.outcome,
                        i.reason.as_deref().unwrap_or("")
                    )
                })
                .collect();
            Err(format!(
                "the edit's tests did not run and pass: {}",
                said.join("; ")
            ))
        }
    }
}

async fn edit_to_result(
    spul: &Spul,
    project: &Path,
    mut edit: Edit,
    filter: &str,
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let turn = turns.next().await;
    let mut daemon = spul.up(project).await?;
    let mut values = Vec::new();
    drop(turn);
    for i in 0..WARM_UP + n {
        let _turn = turns.next().await;
        edit.save()?;
        let start = Instant::now();
        affected(&mut daemon, filter).await?;
        if i >= WARM_UP {
            values.push(ms(start));
        }
    }
    let _turn = turns.next().await;
    drop(daemon);
    Ok(values)
}

/// Runs every test of `project`, `tests` in all, then times runs that have
/// none to run.
async fn idle(
    spul: &Spul,
    project: &Path,
    tests: u32,
    n: u32,
    turns: &Turns,
) -> Result<Vec<f64>, String> {
    let turn = turns.next().await;
    let run = || async {
        let out = spul
            .command(project, &["test", "--affected"])
            .output()
            .await
            .map_err(|e| format!("cannot run spul test: {e}"))?;
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let last = said.lines().last().unwrap_or_default().to_owned();
        if out.status.success() {
            Ok(last)
        } else {
            Err(format!(
                "spul test failed: {last} {}",
                String::from_utf8_lossy(&out.stderr)
            ))
        }
    };
    let first = run().await?;
    let all = format!("{tests} passed");
    if !first.contains(&all) {
        return Err(format!("the first run should say {all}, not: {first}"));
    }
    let mut values = Vec::new();
    drop(turn);
    for _ in 0..n {
        let _turn = turns.next().await;
        let start = Instant::now();
        let last = run().await?;
        values.push(ms(start));
        if last.contains("passed") || !last.contains("skipped") {
            return Err(format!(
                "a run with nothing to do should skip every test, not: {last}"
            ));
        }
    }
    Ok(values)
}

fn size(repo: &Path, files: &[PathBuf]) -> Result<Vec<f64>, String> {
    let mut bytes = 0;
    for file in files {
        bytes += std::fs::metadata(repo.join(file))
            .map_err(|e| format!("cannot read {}: {e}", file.display()))?
            .len();
    }
    Ok(vec![bytes as f64])
}
