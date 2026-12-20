//! Browser sessions: one Chrome per session, driven over WebDriver BiDi by
//! `plumb-browser`, with the tree probe (W4) and the idle probe (W5) in every
//! page, actions through `plumb-act`, and everything recorded in the
//! session's run.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use plumb_act::{settle, Actor, SettleFrom};
use plumb_browser::{
    chromium::{Chromium, LaunchOptions},
    record::{self, Recorder},
    BrowserSession,
};
use plumb_daemon::engine::{EngineResult, Session};
use plumb_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AppOpenParams, AppOpenResult, AssertHistoryParams,
        AssertResult, AssertStateParams, Error, ErrorKind, Node, Outcome,
    },
    timeline::{RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use plumb_semantic::{web::WebTree, TreeSource};
use plumb_timeline::{RunOptions, Store, TimelineWriter};
use serde_json::json;

/// The idle probe, bundled from `probe/web/src/idle.ts`.
pub const IDLE_PROBE: &str = include_str!("../../../probe/web/generated/idle.js");

/// The preload function that starts the idle probe in every top-level page.
/// It reports the tree version the tree probe's preload keeps in
/// `__plumbProbe.version` (the last diff sent; a diff still being batched
/// is not counted), or 1 before the tree probe has run.
pub fn idle_preload_script() -> String {
    format!(
        r#"(send) => {{
// In every document: in a frame the idle probe only forwards inputs to the
// top window and never sends on the channel itself.
{IDLE_PROBE}
const plumb = (globalThis.__plumbProbe ??= {{
  handlers: {{}},
  call(command) {{
    const handle = this.handlers[command.type];
    if (!handle) throw new Error(`the probe has no handler for ${{command.type}}`);
    return handle(command);
  }},
}});
__plumbIdle.startIdle(window, send, () => plumb.version ?? 1);
}}"#
    )
}

/// How long a page may take to load and settle before `app.open` fails.
const LOAD_CEILING: Duration = Duration::from_secs(30);

/// Worst outcome so far, as a number so it can be raised without a lock.
const PASS: u8 = 0;
const FAIL: u8 = 1;
const TOOL_ERROR: u8 = 2;

/// One live session.
struct Live {
    browser: Arc<Chromium>,
    tree: WebTree,
    writer: Arc<dyn TimelineWriter>,
    recorder: Recorder,
    worst: AtomicU8,
}

impl Live {
    /// Notes how a call went, so the run's outcome is the worst of them. A
    /// failed check fails the run; an error that is the tool's makes it a
    /// tool error, unless something already failed.
    fn note<T>(&self, result: &EngineResult<T>, outcome: impl Fn(&T) -> Outcome) {
        let seen = match result {
            Ok(value) => match outcome(value) {
                Outcome::Pass => return,
                Outcome::Fail => FAIL,
                Outcome::ToolError => TOOL_ERROR,
            },
            Err(e) => match e.data.kind {
                // The app's: the element is not there, or not usable.
                ErrorKind::NotFound | ErrorKind::Ambiguous | ErrorKind::NotActionable => FAIL,
                // Plumb's: it could not tell.
                ErrorKind::ToolError | ErrorKind::NotImplemented | ErrorKind::NotIdle => TOOL_ERROR,
                // The caller's mistake says nothing about the app.
                _ => return,
            },
        };
        // Fail outranks a tool error: the app was shown to be wrong.
        let _ = self
            .worst
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |was| {
                (was != FAIL && seen != was).then_some(seen)
            });
    }
}

/// The sessions an engine has open.
pub(crate) struct Browsers {
    options: Option<LaunchOptions>,
    live: Mutex<HashMap<String, Arc<Live>>>,
}

impl Browsers {
    pub(crate) fn new(options: Option<LaunchOptions>) -> Self {
        Browsers {
            options,
            live: Mutex::new(HashMap::new()),
        }
    }

    fn get(&self, session: &Session) -> EngineResult<Arc<Live>> {
        self.live
            .lock()
            .expect("session map lock")
            .get(&session.id)
            .cloned()
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::ToolError,
                    format!("the engine has no browser for session {}", session.id),
                )
            })
    }

    pub(crate) async fn start(&self, store: &Store, session: &Session) -> EngineResult<()> {
        let options = self.options.as_ref().ok_or_else(|| {
            ToolError::Internal(
                "no browser: set PLUMB_CHROMEDRIVER to a chromedriver matching your Chrome \
                 (and PLUMB_CHROME to that Chrome)"
                    .into(),
            )
        })?;
        // Chrome first: a session that cannot start leaves no run behind,
        // since its caller never learns the run's id.
        let browser = Arc::new(Chromium::launch(options).await?);
        let writer: Arc<dyn TimelineWriter> = Arc::new(store.create_run(
            &session.run,
            RunOptions {
                started_at: crate::now_rfc3339(),
                ..RunOptions::default()
            },
        )?);
        let recorder = Recorder::start(browser.bidi().events(), writer.clone());
        let probes = async {
            record::subscribe(browser.bidi(), browser.context()).await?;
            let tree = WebTree::install(browser.clone()).await?;
            browser.add_preload_script(&idle_preload_script()).await?;
            ToolResult::Ok(tree)
        };
        let tree = match probes.await {
            Ok(tree) => tree,
            Err(e) => {
                let _ = recorder.stop().await;
                let _ = writer.append(Stream::Log, None, json!({"tool_error": e.to_string()}));
                let _ = writer.finish(RunOutcome::ToolError);
                return Err(e.into());
            }
        };
        let live = Arc::new(Live {
            browser,
            tree,
            writer,
            recorder,
            worst: AtomicU8::new(PASS),
        });
        self.live
            .lock()
            .expect("session map lock")
            .insert(session.id.clone(), live);
        Ok(())
    }

    pub(crate) async fn end(&self, session: &Session) -> EngineResult<()> {
        let Some(live) = self
            .live
            .lock()
            .expect("session map lock")
            .remove(&session.id)
        else {
            return Ok(());
        };
        let stopped = live.recorder.stop().await;
        let outcome = match live.worst.load(Ordering::SeqCst) {
            FAIL => RunOutcome::Fail,
            TOOL_ERROR => RunOutcome::ToolError,
            _ if stopped.is_err() => RunOutcome::ToolError,
            _ => RunOutcome::Pass,
        };
        let finished = live.writer.finish(outcome);
        // The tree source holds the browser too; once it is gone this is
        // the last handle, and Chrome can be closed cleanly. Otherwise it is
        // killed when the last handle drops.
        if let Ok(Live { browser, tree, .. }) = Arc::try_unwrap(live) {
            drop(tree);
            if let Ok(chromium) = Arc::try_unwrap(browser) {
                let _ = chromium.close().await;
            }
        }
        finished?;
        stopped.map_err(Into::into)
    }

    pub(crate) async fn open(
        &self,
        session: &Session,
        params: AppOpenParams,
    ) -> EngineResult<AppOpenResult> {
        let live = self.get(session)?;
        let result = async {
            live.browser.navigate(&params.url).await?;
            settle(live.browser.as_ref(), SettleFrom::Load, LOAD_CEILING).await?;
            let (version, root) = live.tree.snapshot().await?;
            live.writer.append(
                Stream::Tree,
                None,
                json!({"root": root, "version": version}),
            )?;
            Ok(AppOpenResult { version })
        }
        .await;
        live.note(&result, |_| Outcome::Pass);
        result
    }

    pub(crate) async fn act(
        &self,
        session: &Session,
        params: ActPerformParams,
    ) -> EngineResult<ActPerformResult> {
        let live = self.get(session)?;
        let result = actor(&live).perform(&params).await;
        live.note(&result, |r| r.outcome);
        result
    }

    pub(crate) async fn tree(&self, session: &Session) -> EngineResult<(u64, Node)> {
        let live = self.get(session)?;
        let result = live.tree.snapshot().await.map_err(Error::from);
        live.note(&result, |_| Outcome::Pass);
        result
    }

    pub(crate) async fn assert_state(
        &self,
        session: &Session,
        params: AssertStateParams,
    ) -> EngineResult<AssertResult> {
        let live = self.get(session)?;
        let result = actor(&live).assert_state(&params).await;
        live.note(&result, |r| r.outcome);
        result
    }

    pub(crate) async fn assert_history(
        &self,
        store: &Store,
        session: &Session,
        params: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        let live = self.get(session)?;
        let result = plumb_act::assert_history(store, &session.run, &params);
        live.note(&result, |r| r.outcome);
        result
    }
}

fn actor(live: &Live) -> Actor<'_> {
    Actor::new(live.browser.as_ref(), &live.tree, live.writer.as_ref())
}
