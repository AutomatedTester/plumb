//! A session's gated network (`spec/world.md`, "Network"): the
//! `plumb-world` interceptor run with the session's world, its test's
//! tape, and in record mode the tape written when the session ends.
//!
//! A test's tape is found by its name, `<package>::<title>`: the npm
//! package of that name owns it, at `<package>/<tapes.dir>/<title>.json`.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use plumb_browser::chromium::Chromium;
use plumb_build::npm::Npm;
use plumb_protocol::{
    timeline::NetworkPhase,
    tool::{ToolError, ToolResult},
    world::{RequestMatch, Tape, World},
};
use plumb_world::{
    gate::{fits, Mode},
    network::{Interceptor, Options, Verdict, Verdicts},
    tape,
};
use serde_json::{json, Value};

/// Where a session's test keeps its tape.
struct TapeFile {
    path: PathBuf,
    /// From the repository root, as events name it.
    name: String,
    test: String,
}

/// One session's gate.
pub(crate) struct SessionGate {
    interceptor: Interceptor,
    mode: Mode,
    tape: Option<TapeFile>,
    recorded_at: String,
    /// The world's declared polls.
    polls: Vec<RequestMatch>,
    /// The session's test, when it named one.
    test: Option<String>,
}

/// What a session's gate left when it stopped.
pub(crate) struct Finished {
    /// Plumb's failures: each makes the run a tool error.
    pub tool_errors: Vec<String>,
    /// Every request the gate refused, named `METHOD url`: each fails the
    /// test.
    pub refused: Vec<String>,
}

impl SessionGate {
    /// Starts gating `browser` with `world`, the session's world after its
    /// test's overrides. `test` is the session's test, which finds its
    /// tape; `started_at` is when the session started, for a recorded
    /// tape's `recorded_at`.
    pub(crate) async fn start(
        browser: Arc<Chromium>,
        world: &World,
        root: &Path,
        test: Option<&str>,
        mode: Mode,
        started_at: &str,
    ) -> ToolResult<SessionGate> {
        let tape = match test {
            Some(test) => tape_file(root, world, test, mode)?,
            None => None,
        };
        let replayed = match (&tape, mode) {
            (Some(file), Mode::Replay) => tape::read(&file.path)?,
            _ => None,
        };
        let interceptor = Interceptor::start(
            browser,
            Options {
                world: world.clone(),
                mode,
                tape: replayed,
                tape_path: tape.as_ref().map(|t| t.name.clone()),
                root: root.to_path_buf(),
                contexts: None,
            },
        )
        .await?;
        Ok(SessionGate {
            interceptor,
            mode,
            tape,
            recorded_at: started_at.to_owned(),
            polls: world.polls.clone().unwrap_or_default(),
            test: test.map(str::to_owned),
        })
    }

    /// What annotates the run's network events with the gate's decisions.
    pub(crate) fn annotator(&self) -> Annotator {
        Annotator {
            verdicts: self.interceptor.verdicts(),
            polls: self.polls.clone(),
        }
    }

    /// The session is opening its app at `url`: the first such origin is
    /// the app's, which tapes write as `{app}` (`spec/world.md`, "Tapes").
    pub(crate) fn opening_app(&self, url: &str) {
        self.interceptor.set_app_origin(url);
    }

    /// The requests refused so far, each named `METHOD url`.
    pub(crate) fn refused(&self) -> Vec<String> {
        self.interceptor
            .refused()
            .into_iter()
            .map(|(method, url)| format!("{method} {url}"))
            .collect()
    }

    /// Stops gating, and in record mode writes the test's tape.
    pub(crate) async fn finish(self) -> Finished {
        let report = self.interceptor.stop().await;
        let refused = report
            .handled
            .iter()
            .filter(|h| h.verdict == Verdict::Refused)
            .map(|h| format!("{} {}", h.method, h.url))
            .collect();
        let mut tool_errors = report.tool_errors;
        if self.mode == Mode::Record {
            for (method, url) in &report.incomplete {
                tool_errors.push(format!(
                    "{method} {url} had no response when the session ended, so it is not on the tape"
                ));
            }
            match &self.tape {
                Some(file) => {
                    let tape = Tape {
                        version: 1,
                        test: file.test.clone(),
                        recorded_at: self.recorded_at.clone(),
                        entries: report.recorded,
                    };
                    if let Err(e) = tape::write(&file.path, &tape) {
                        tool_errors.push(e.to_string());
                    }
                }
                None => tool_errors.push(match &self.test {
                    Some(test) => format!(
                        "record mode puts a test's tape in its npm package, but the test \
                         {test:?} names none: name it `<package>::<title>`"
                    ),
                    None => "record mode needs the session's test (session.new's test) to \
                             know where its tape goes"
                        .to_owned(),
                }),
            }
        }
        Finished {
            tool_errors,
            refused,
        }
    }
}

/// The tape of `test`, a `<package>::<title>` name; `None` when the name
/// names no package. When replaying in a repository with no npm package
/// of that name, the test has no tape, so its requests go unanswered;
/// when recording, the tape has nowhere to go, which is Plumb's failure.
fn tape_file(root: &Path, world: &World, test: &str, mode: Mode) -> ToolResult<Option<TapeFile>> {
    let Some((package, _)) = test.split_once("::") else {
        return Ok(None);
    };
    if mode == Mode::Replay && !root.join("package.json").exists() {
        return Ok(None);
    }
    let found = match Npm::new(root).package_dir(package)? {
        None if mode == Mode::Replay => return Ok(None),
        found => found,
    };
    let Some(dir) = found else {
        return Err(ToolError::Internal(format!(
            "the test {test:?} names the package {package:?}, which is not an npm workspace \
             package here, so its tape cannot be found"
        )));
    };
    let tapes_dir = world.tapes.as_ref().and_then(|t| t.dir.as_deref());
    let path = tape::tape_path_by_name(&dir, tapes_dir, test)?;
    let name = path
        .strip_prefix(root)
        .unwrap_or(&path)
        .to_string_lossy()
        .replace('\\', "/");
    Ok(Some(TapeFile {
        path,
        name,
        test: test.to_owned(),
    }))
}

/// Adds the gate's decisions to the run's network events.
pub(crate) struct Annotator {
    verdicts: Verdicts,
    polls: Vec<RequestMatch>,
}

impl Annotator {
    /// Adds the gate's decision to a network event's body. Every step of
    /// a request that fits a declared poll is periodic; that is known from
    /// its method and URL, since the gate may not have decided yet when the
    /// request's own step is written. A response says what answered it; a refused request's fetch
    /// error becomes its one `refused` step (`spec/world.md`). The gate
    /// decides before it tells the browser, so both are known by then.
    pub(crate) fn annotate(&self, body: &mut Value) {
        let Ok(phase) = serde_json::from_value::<NetworkPhase>(body["phase"].clone()) else {
            return;
        };
        if let (Some(method), Some(url)) = (body["method"].as_str(), body["url"].as_str()) {
            if self.polls.iter().any(|m| fits(m, method, url)) {
                body["periodic"] = json!(true);
            }
        }
        let Some(request) = body["request"].as_str().map(str::to_owned) else {
            return;
        };
        let redirect_count = body["redirect_count"].as_u64().unwrap_or(0);
        let Some(handled) = self.verdicts.of(&request, redirect_count) else {
            return;
        };
        match (phase, &handled.verdict) {
            (NetworkPhase::Response, Verdict::Answered(Some(by))) => {
                if let Ok(by) = serde_json::to_value(by) {
                    body["answered_by"] = by;
                }
            }
            (NetworkPhase::Error, Verdict::Refused) => {
                body["phase"] = json!(NetworkPhase::Refused);
                if let Some(map) = body.as_object_mut() {
                    map.remove("error");
                }
            }
            _ => {}
        }
    }
}
