//! The real dispatcher: sessions, run ids, byte budgets and routing to an
//! [`Engine`].

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use plumb_protocol::protocol::{
    Capability, DivergeParams, Error, ErrorKind, ItemOutcome, Method, NextCall, Outcome, RunItem,
    RunPoint, RunResult, SessionForkParams, SessionForkResult, SessionNewParams, SessionNewResult,
    SessionPromoteParams, SessionPromoteResult, SessionRef, SessionSnapshot, TimelineQueryParams,
    TreeGetParams,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

use crate::{
    bound, capability_denied,
    engine::{Engine, EngineResult, ForkPoint, Session},
    promote::{self, Header, Step},
    Dispatch,
};

struct Entry {
    session: Session,
    /// Held for the length of each call on this session, so calls on one
    /// session never interleave. Calls on different sessions run side by side.
    turn: tokio::sync::Mutex<()>,
    /// Set, while holding `turn`, once the session has ended. A call that
    /// found this entry before `session.end` removed it sees this after
    /// taking its turn, and stops.
    ended: AtomicBool,
    /// The calls a promoted test repeats, in order ([`promote::kept`]).
    steps: Mutex<Vec<Step>>,
    /// The seq after the last event a step was seen to end on.
    next_seq: Mutex<u64>,
}

type Sessions = Arc<Mutex<HashMap<String, Arc<Entry>>>>;

/// Owns sessions and run ids, and hands the work to an [`Engine`].
pub struct Daemon {
    engine: Arc<dyn Engine>,
    sessions: Sessions,
    /// Distinguishes this daemon's ids from an earlier daemon's, and from
    /// another daemon's started in the same millisecond (several can share
    /// one timeline store, as the e2e suite's do).
    epoch: String,
    counter: AtomicU64,
    /// The most any session may be granted (`plumb up --capabilities`).
    ceiling: Vec<Capability>,
    /// What the session that made each run was granted, kept after the
    /// session ends so its run can still be forked.
    runs: Arc<Mutex<Runs>>,
}

/// The most runs whose grant the daemon remembers. Past this the oldest
/// is forgotten, and forking it is held to the ceiling like any run this
/// daemon did not start.
pub const REMEMBERED_RUNS: usize = 4096;

/// What each run's session was granted, oldest first.
#[derive(Default)]
struct Runs {
    grants: HashMap<String, Vec<Capability>>,
    /// Each finished run's steps, set when its session ends.
    steps: HashMap<String, Arc<Vec<Step>>>,
    order: std::collections::VecDeque<String>,
}

impl Runs {
    fn insert(&mut self, run: String, grant: Vec<Capability>) {
        if self.grants.insert(run.clone(), grant).is_none() {
            self.order.push_back(run);
        }
        while self.order.len() > REMEMBERED_RUNS {
            if let Some(old) = self.order.pop_front() {
                self.grants.remove(&old);
                self.steps.remove(&old);
            }
        }
    }
}

/// `wanted` (all when absent) under `ceiling`, in [`Capability::ALL`]'s order.
fn grant(wanted: Option<&[Capability]>, ceiling: &[Capability]) -> Vec<Capability> {
    Capability::ALL
        .into_iter()
        .filter(|c| ceiling.contains(c))
        .filter(|c| match wanted {
            Some(w) => w.contains(c),
            None => true,
        })
        .collect()
}

impl Daemon {
    pub fn new(engine: impl Engine) -> Self {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        Daemon {
            engine: Arc::new(engine),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            epoch: format!("{millis:x}p{:x}", std::process::id()),
            counter: AtomicU64::new(0),
            ceiling: Capability::ALL.to_vec(),
            runs: Arc::new(Mutex::new(Runs::default())),
        }
    }

    /// Stops the engine: call it before the process exits, so that what
    /// the engine keeps warm is closed cleanly.
    pub async fn shutdown(&self) {
        self.engine.shutdown().await;
    }

    /// Grants no session more than `ceiling`, whatever it asks for.
    pub fn with_ceiling(mut self, ceiling: Vec<Capability>) -> Self {
        self.ceiling = ceiling;
        self
    }

    fn next_id(&self, kind: &str) -> String {
        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        format!("{kind}-{}-{n}", self.epoch)
    }

    fn entry(&self, id: &str) -> EngineResult<Arc<Entry>> {
        self.sessions
            .lock()
            .expect("session map lock")
            .get(id)
            .cloned()
            .ok_or_else(|| unknown_session(id))
    }

    /// Session set-up and tear-down run on their own task, so a caller that
    /// disconnects halfway cannot leave the engine holding a session the
    /// daemon has forgotten.
    async fn session_new(&self, params: SessionNewParams) -> EngineResult<Value> {
        let capabilities = grant(params.capabilities.as_deref(), &self.ceiling);
        let (session, snapshot) = self.open(params.test, capabilities, None).await?;
        to_value(SessionNewResult {
            session: session.id.clone(),
            run: Some(session.run.clone()),
            snapshot,
            capabilities: Some(session.capabilities),
            platform: None,
            client: None,
            probe: None,
        })
    }

    /// Starts a session granted `capabilities`, on its own task so a caller
    /// that disconnects halfway cannot leave the engine holding a session
    /// the daemon has forgotten.
    async fn open(
        &self,
        test: Option<String>,
        capabilities: Vec<Capability>,
        fork: Option<ForkPoint>,
    ) -> EngineResult<(Session, Option<SessionSnapshot>)> {
        let session = Session {
            id: self.next_id("s"),
            run: self.next_id("r"),
            test,
            capabilities,
            fork,
        };
        let engine = self.engine.clone();
        let sessions = self.sessions.clone();
        let started = session.clone();
        let snapshot = detached(async move {
            let snapshot = engine.session_started(&started).await?;
            let entry = Arc::new(Entry {
                session: started,
                turn: tokio::sync::Mutex::new(()),
                ended: AtomicBool::new(false),
                steps: Mutex::new(Vec::new()),
                next_seq: Mutex::new(0),
            });
            sessions
                .lock()
                .expect("session map lock")
                .insert(entry.session.id.clone(), entry);
            Ok(snapshot)
        })
        .await?;
        self.runs
            .lock()
            .expect("run map lock")
            .insert(session.run.clone(), session.capabilities.clone());
        Ok((session, snapshot))
    }

    /// How many runs' grants the daemon remembers.
    pub fn known_runs(&self) -> usize {
        self.runs.lock().expect("run map lock").grants.len()
    }

    /// A `capability_denied` error, from the daemon or its engine, whose
    /// next call asks for more than the ceiling would grant suggests
    /// nothing, and says why instead.
    fn held_to_ceiling(&self, mut error: Error) -> Error {
        if error.data.kind != ErrorKind::CapabilityDenied {
            return error;
        }
        let ceiling: Vec<Value> = self.ceiling.iter().map(|c| json!(c)).collect();
        let before = error.data.next.len();
        error.data.next.retain(|next| {
            let asked = next
                .params
                .as_ref()
                .and_then(|p| p.get("capabilities"))
                .and_then(Value::as_array);
            match (next.method, asked) {
                (Method::SessionNew | Method::SessionFork, Some(asked)) => {
                    asked.iter().all(|c| ceiling.contains(c))
                }
                _ => true,
            }
        });
        if error.data.next.len() < before {
            let names: Vec<&str> = ceiling.iter().filter_map(Value::as_str).collect();
            error.message = format!(
                "{}; this daemon grants at most [{}] (plumb up --capabilities)",
                error.message,
                names.join(", ")
            );
        }
        error
    }

    async fn session_end(&self, params: SessionRef) -> EngineResult<Value> {
        let entry = self
            .sessions
            .lock()
            .expect("session map lock")
            .remove(&params.session)
            .ok_or_else(|| unknown_session(&params.session))?;
        detached(end(self.engine.clone(), self.runs.clone(), entry)).await?;
        Ok(json!({}))
    }

    async fn tree_get(&self, session: &Session, params: TreeGetParams) -> EngineResult<Value> {
        let (version, whole) = self.engine.tree(session).await?;
        let (start, offset) = match &params.handle {
            None => (&whole, 0),
            Some(handle) => bound::parse_handle(handle)
                .and_then(|(id, offset)| {
                    let node = bound::find(&whole, &id)?;
                    (offset < node.children.len().max(1)).then_some((node, offset))
                })
                .ok_or_else(|| {
                    Error::new(
                        ErrorKind::NotFound,
                        format!("handle {handle:?} is not in tree version {version}"),
                    )
                    .with_next(vec![NextCall {
                        method: Method::TreeGet,
                        params: Some(json!({"session": session.id})),
                        why: None,
                    }])
                })?,
        };
        to_value(bound::tree(
            version,
            start,
            offset,
            params.depth,
            params.max_bytes,
        ))
    }

    /// A fork may do no more than the session that made its run, which
    /// must have been granted `fork`. Only runs whose steps this daemon
    /// recorded can be forked; any other is checked against the ceiling,
    /// then not found.
    async fn session_fork(&self, params: SessionForkParams) -> EngineResult<Value> {
        let parent = self
            .runs
            .lock()
            .expect("run map lock")
            .grants
            .get(&params.run)
            .cloned()
            .unwrap_or_else(|| self.ceiling.clone());
        if !parent.contains(&Capability::Fork) {
            return Err(capability_denied(
                &[Capability::Fork],
                &parent,
                &format!("session.fork branches from run {:?}", params.run),
            ));
        }
        let wanted = params.capabilities.as_deref().unwrap_or(&parent);
        let beyond: Vec<Capability> = Capability::ALL
            .into_iter()
            .filter(|c| wanted.contains(c) && !parent.contains(c))
            .collect();
        if !beyond.is_empty() {
            return Err(capability_denied(
                &beyond,
                &parent,
                &format!(
                    "a fork of run {:?} is granted no more than the session that made it",
                    params.run
                ),
            ));
        }
        let granted = grant(Some(wanted), &parent);
        let steps = self.finished_steps(&params.run)?;
        let point = ForkPoint {
            run: params.run.clone(),
            seq: params.seq,
        };
        let mut replay = Vec::new();
        for step in steps.iter().filter(|s| s.replayed()) {
            match step.end {
                Some(end) if end <= params.seq => replay.push(step.clone()),
                Some(_) => break,
                None => {
                    return Err(Error::new(
                        ErrorKind::ToolError,
                        format!(
                            "cannot fork run {:?}: the engine did not say where its {} call ended",
                            params.run,
                            step.method.as_str()
                        ),
                    ))
                }
            }
        }
        // Start from the nearest snapshot at or before the point: what came
        // before it does not reach the restored state.
        if let Some(at) = replay
            .iter()
            .rposition(|s| s.method == Method::SnapshotRestore)
        {
            replay.drain(..at);
        }
        let snapshot = replay
            .first()
            .filter(|s| s.method == Method::SnapshotRestore)
            .and_then(|s| s.params.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let (session, _) = self.open(None, granted.clone(), Some(point)).await?;
        let mut guard = EndUnlessKept {
            engine: self.engine.clone(),
            runs: self.runs.clone(),
            sessions: self.sessions.clone(),
            id: Some(session.id.clone()),
        };
        let entry = self.entry(&session.id)?;
        for (i, step) in replay.iter().enumerate() {
            let mut call = step.params.clone();
            call["session"] = Value::from(session.id.clone());
            let what = || {
                let on = step
                    .params
                    .get("locator")
                    .map(|l| format!(" on {l}"))
                    .unwrap_or_default();
                format!(
                    "replaying run {:?} into {:?}, step {} ({}{on})",
                    params.run,
                    session.run,
                    i + 1,
                    step.method.as_str()
                )
            };
            let failed = match self.call_on(entry.clone(), step.method, call).await {
                Ok(result)
                    if result
                        .get("outcome")
                        .and_then(Value::as_str)
                        .unwrap_or("pass")
                        == "pass" =>
                {
                    None
                }
                Ok(result) => Some(Error::new(
                    ErrorKind::NotActionable,
                    format!("{}: {}", what(), result),
                )),
                Err(mut e) => {
                    e.message = format!("{}: {}", what(), e.message);
                    Some(e)
                }
            };
            if let Some(mut e) = failed {
                // Leave no half-replayed session behind.
                guard.id = None;
                let _ = self
                    .session_end(SessionRef {
                        session: session.id.clone(),
                    })
                    .await;
                if matches!(
                    e.data.kind,
                    ErrorKind::NotFound | ErrorKind::Ambiguous | ErrorKind::NotActionable
                ) {
                    e.data.next = vec![NextCall {
                        method: Method::TimelineDiverge,
                        params: Some(json!({"run": session.run, "baseline": params.run})),
                        why: Some("see where the replay first differed from the run".into()),
                    }];
                }
                return Err(e);
            }
        }
        guard.id = None;
        to_value(SessionForkResult {
            session: session.id,
            run: session.run,
            from: RunPoint {
                run: params.run,
                seq: params.seq,
            },
            snapshot,
            replayed: replay.len() as u64,
            capabilities: granted,
        })
    }

    /// The steps of a finished run: `not_found` for a run this daemon does
    /// not know, `invalid_params` for one whose session is still open.
    fn finished_steps(&self, run: &str) -> EngineResult<Arc<Vec<Step>>> {
        if let Some(steps) = self.runs.lock().expect("run map lock").steps.get(run) {
            return Ok(steps.clone());
        }
        let live = self
            .sessions
            .lock()
            .expect("session map lock")
            .values()
            .find(|e| e.session.run == run)
            .map(|e| e.session.id.clone());
        let known = self
            .runs
            .lock()
            .expect("run map lock")
            .grants
            .contains_key(run);
        Err(match live {
            None if known => Error::new(
                ErrorKind::InvalidParams,
                format!("run {run:?} is still finishing: fork it once its session.end returns"),
            ),
            Some(session) => Error::new(
                ErrorKind::InvalidParams,
                format!("run {run:?} is still going: only a finished run can be forked"),
            )
            .with_next(vec![NextCall {
                method: Method::SessionEnd,
                params: Some(json!({ "session": session })),
                why: Some("finish the run, then fork it".into()),
            }]),
            None => Error::new(
                ErrorKind::NotFound,
                format!("this daemon knows no finished run {run:?} to fork"),
            ),
        })
    }

    async fn timeline_query(&self, params: TimelineQueryParams) -> EngineResult<Value> {
        let all = self.engine.events(&params).await?;
        to_value(bound::events(all, params.max_bytes))
    }

    /// Calls that name a session wait their turn on it.
    async fn in_session(&self, method: Method, params: Value) -> EngineResult<Value> {
        let id = params
            .get("session")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let entry = self.entry(id)?;
        self.call_on(entry, method, params).await
    }

    async fn call_on(
        &self,
        entry: Arc<Entry>,
        method: Method,
        params: Value,
    ) -> EngineResult<Value> {
        let _turn = entry.turn.lock().await;
        if entry.ended.load(Ordering::SeqCst) {
            return Err(unknown_session(&entry.session.id));
        }
        let mut step = Step {
            method,
            params: params.clone(),
            end: None,
        };
        let result = self.dispatch_on(&entry, method, params).await?;
        if promote::kept(method, &result) {
            if step.replayed() {
                step.end = self.last_seq(&entry).await;
            }
            entry.steps.lock().expect("steps lock").push(step);
        }
        Ok(result)
    }

    /// The seq of the last event the session's run has recorded, reading
    /// only what is new since the last step. `None` where the engine
    /// cannot say.
    async fn last_seq(&self, entry: &Entry) -> Option<u64> {
        let from = *entry.next_seq.lock().expect("seq lock");
        let query = TimelineQueryParams {
            run: entry.session.run.clone(),
            streams: None,
            from_seq: Some(from),
            to_seq: None,
            max_bytes: None,
        };
        let events = self.engine.events(&query).await.ok()?;
        match events.last() {
            Some(e) => {
                *entry.next_seq.lock().expect("seq lock") = e.seq + 1;
                Some(e.seq)
            }
            // Nothing new: it ends where the step before it did, or, as
            // the first, before any event.
            None => Some(from.saturating_sub(1)),
        }
    }

    async fn dispatch_on(
        &self,
        entry: &Entry,
        method: Method,
        params: Value,
    ) -> EngineResult<Value> {
        let session = &entry.session;
        let engine = &self.engine;
        match method {
            Method::AppOpen => to_value(engine.app_open(session, decode(params)?).await?),
            Method::ActPerform => to_value(engine.act(session, decode(params)?).await?),
            Method::TreeGet => self.tree_get(session, decode(params)?).await,
            Method::AssertState => to_value(engine.assert_state(session, decode(params)?).await?),
            Method::AssertHistory => {
                to_value(engine.assert_history(session, decode(params)?).await?)
            }
            Method::ClockAdvance => to_value(engine.clock_advance(session, decode(params)?).await?),
            Method::ClockNow => to_value(engine.clock_now(session).await?),
            Method::SnapshotSave => to_value(engine.snapshot_save(session, decode(params)?).await?),
            Method::SnapshotRestore => {
                to_value(engine.snapshot_restore(session, decode(params)?).await?)
            }
            Method::SessionPromote => {
                if !session.capabilities.contains(&Capability::Promote) {
                    return Err(capability_denied(
                        &[Capability::Promote],
                        &session.capabilities,
                        "session.promote writes test code",
                    ));
                }
                let params: SessionPromoteParams = decode(params)?;
                let steps = entry.steps.lock().expect("steps lock").clone();
                let target = engine.promote_to(session, &params).await?;
                let code = promote::typescript(
                    &Header {
                        name: &params.name,
                        test: &target.test,
                        run: &session.run,
                        client: &target.client,
                    },
                    &steps,
                )?;
                let written = engine.write_test(&target, &code).await?;
                to_value(SessionPromoteResult {
                    path: target.path,
                    test: target.test,
                    run: session.run.clone(),
                    code,
                    tape: written.tape,
                    snapshot: written.snapshot,
                })
            }
            Method::AppLifecycle => to_value(engine.app_lifecycle(session, decode(params)?).await?),
            Method::HttpSend => to_value(engine.http_send(session, decode(params)?).await?),
            Method::ComponentMount => {
                to_value(engine.component_mount(session, decode(params)?).await?)
            }
            _ => unreachable!("{} is not a session call", method.as_str()),
        }
    }
}

#[async_trait]
impl Dispatch for Daemon {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        self.route(method, params)
            .await
            .map_err(|e| self.held_to_ceiling(e))
    }
}

impl Daemon {
    async fn route(&self, method: Method, params: Value) -> Result<Value, Error> {
        match method {
            Method::SessionNew => self.session_new(decode(params)?).await,
            Method::SessionEnd => self.session_end(decode(params)?).await,
            Method::AppOpen
            | Method::ActPerform
            | Method::TreeGet
            | Method::AssertState
            | Method::AssertHistory
            | Method::ClockAdvance
            | Method::ClockNow
            | Method::SnapshotSave
            | Method::SnapshotRestore
            | Method::SessionPromote
            | Method::AppLifecycle
            | Method::HttpSend
            | Method::ComponentMount => self.in_session(method, params).await,
            Method::TimelineQuery => self.timeline_query(decode(params)?).await,
            Method::TimelineDiverge => {
                let params: DivergeParams = decode(params)?;
                to_value(self.engine.diverge(&params).await?)
            }
            Method::BuildRun => {
                let run = self.next_id("r");
                let items = self.engine.build(&run, decode(params)?).await?;
                to_value(run_result(run, items))
            }
            Method::TestRun => {
                let run = self.next_id("r");
                let items = self.engine.test(&run, decode(params)?).await?;
                to_value(run_result(run, items))
            }
            Method::ContractCheck => to_value(self.engine.contract_check(decode(params)?).await?),
            Method::HandleRead => to_value(self.engine.handle_read(decode(params)?).await?),
            Method::SessionFork => self.session_fork(decode(params)?).await,
            Method::GraphGaps => to_value(self.engine.graph_gaps(decode(params)?).await?),
        }
    }
}

/// A run fails if any item failed. Otherwise a tool error in any item makes
/// the run a tool error: Plumb could not tell. A run with no items at all is
/// a tool error too, because nothing was checked. Otherwise it passes, even
/// if every item was skipped: each skip says why it was safe.
fn run_result(run: String, items: Vec<RunItem>) -> RunResult {
    let any = |o: ItemOutcome| items.iter().any(|i| i.outcome == o);
    let outcome = if any(ItemOutcome::Fail) {
        Outcome::Fail
    } else if items.is_empty() || any(ItemOutcome::ToolError) {
        Outcome::ToolError
    } else {
        Outcome::Pass
    };
    RunResult {
        outcome,
        run,
        items,
        bytes: None,
        handles: None,
    }
}

/// Ends a session the session map no longer holds: once its last call
/// finishes, keeps its run's steps for `session.fork`, then lets the
/// engine release it.
async fn end(
    engine: Arc<dyn Engine>,
    runs: Arc<Mutex<Runs>>,
    entry: Arc<Entry>,
) -> EngineResult<()> {
    let _turn = entry.turn.lock().await;
    entry.ended.store(true, Ordering::SeqCst);
    let steps = entry.steps.lock().expect("steps lock").clone();
    {
        let mut runs = runs.lock().expect("run map lock");
        if runs.grants.contains_key(&entry.session.run) {
            runs.steps
                .insert(entry.session.run.clone(), Arc::new(steps));
        }
    }
    engine.session_ended(&entry.session).await
}

/// Ends a forked session whose replay did not finish, unless disarmed,
/// even when the caller went away halfway.
struct EndUnlessKept {
    engine: Arc<dyn Engine>,
    runs: Arc<Mutex<Runs>>,
    sessions: Sessions,
    id: Option<String>,
}

impl Drop for EndUnlessKept {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let entry = self.sessions.lock().expect("session map lock").remove(&id);
        if let Some(entry) = entry {
            let (engine, runs) = (self.engine.clone(), self.runs.clone());
            tokio::spawn(async move {
                let _ = end(engine, runs, entry).await;
            });
        }
    }
}

fn unknown_session(id: &str) -> Error {
    Error::new(ErrorKind::NotFound, format!("no session {id:?}")).with_next(vec![NextCall {
        method: Method::SessionNew,
        params: Some(json!({})),
        why: None,
    }])
}

/// Params were already checked against the schema, so a decode failure
/// means the Rust types and the schema disagree: a fault in Plumb.
fn decode<T: DeserializeOwned>(params: Value) -> EngineResult<T> {
    serde_json::from_value(params).map_err(|e| {
        Error::new(
            ErrorKind::ToolError,
            format!("params passed the schema but not the types: {e}"),
        )
    })
}

/// Runs `work` on its own task, so it finishes even if the caller is
/// cancelled. A panic in it is a tool error.
async fn detached<F, T>(work: F) -> EngineResult<T>
where
    F: std::future::Future<Output = EngineResult<T>> + Send + 'static,
    T: Send + 'static,
{
    tokio::spawn(work).await.unwrap_or_else(|e| {
        Err(Error::new(
            ErrorKind::ToolError,
            format!("session set-up or tear-down failed: {e}"),
        ))
    })
}

fn to_value<T: Serialize>(result: T) -> EngineResult<Value> {
    serde_json::to_value(result)
        .map_err(|e| Error::new(ErrorKind::ToolError, format!("cannot encode result: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Unwired;

    #[test]
    fn ids_name_the_daemon_process_so_daemons_started_together_differ() {
        // Daemons sharing one timeline store can start in the same
        // millisecond; their process ids still differ.
        let daemon = Daemon::new(Unwired);
        let id = daemon.next_id("r");
        let pid = format!("{:x}", std::process::id());
        let epoch = id.strip_prefix("r-").unwrap().rsplit_once('-').unwrap().0;
        assert!(epoch.ends_with(&format!("p{pid}")), "{id}");
    }

    #[tokio::test]
    async fn a_call_that_looked_up_its_session_before_it_ended_is_not_found() {
        let daemon = Daemon::new(Unwired);
        let created = daemon.session_new(Default::default()).await.unwrap();
        let id = created["session"].as_str().unwrap().to_string();
        // The call found its entry, then lost the race to session.end.
        let stale = daemon.entry(&id).unwrap();
        daemon
            .session_end(SessionRef {
                session: id.clone(),
            })
            .await
            .unwrap();
        let e = daemon
            .call_on(stale, Method::TreeGet, json!({"session": id}))
            .await
            .unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::NotFound);
    }

    #[test]
    fn params_the_types_cannot_read_are_a_tool_error() {
        // The schema already accepted them, so the types and schema disagree.
        let e = decode::<SessionRef>(json!({})).unwrap_err();
        assert_eq!(e.data.kind, ErrorKind::ToolError);
    }

    #[tokio::test]
    async fn shutting_the_daemon_down_shuts_its_engine_down() {
        #[derive(Default)]
        struct Closes(Arc<std::sync::atomic::AtomicBool>);
        #[async_trait::async_trait]
        impl Engine for Closes {
            async fn shutdown(&self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let engine = Closes::default();
        let closed = engine.0.clone();
        let daemon = Daemon::new(engine);
        daemon.shutdown().await;
        assert!(closed.load(Ordering::SeqCst));
    }
}
