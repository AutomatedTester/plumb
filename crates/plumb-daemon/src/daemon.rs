//! The real dispatcher: sessions, run ids, byte budgets and routing to an
//! [`Engine`].

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use plumb_protocol::protocol::{
    Error, ErrorKind, ItemOutcome, Method, NextCall, Outcome, RunItem, RunResult, SessionNewResult,
    SessionRef, TimelineQueryParams, TimelineQueryResult, TreeGetParams, TreeGetResult,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

use crate::{
    bound,
    engine::{Engine, EngineResult, Session},
    Dispatch,
};

struct Entry {
    session: Session,
    /// Held for the length of each call on this session, so calls on one
    /// session never interleave. Calls on different sessions run side by side.
    turn: tokio::sync::Mutex<()>,
}

/// Owns sessions and run ids, and hands the work to an [`Engine`].
pub struct Daemon {
    engine: Box<dyn Engine>,
    sessions: Mutex<HashMap<String, Arc<Entry>>>,
    /// Distinguishes this daemon's ids from an earlier daemon's.
    epoch: String,
    counter: AtomicU64,
}

impl Daemon {
    pub fn new(engine: impl Engine) -> Self {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        Daemon {
            engine: Box::new(engine),
            sessions: Mutex::new(HashMap::new()),
            epoch: format!("{millis:x}"),
            counter: AtomicU64::new(0),
        }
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

    async fn session_new(&self) -> EngineResult<Value> {
        let session = Session {
            id: self.next_id("s"),
            run: self.next_id("r"),
        };
        self.engine.session_started(&session).await?;
        let result = SessionNewResult {
            session: session.id.clone(),
            run: Some(session.run.clone()),
        };
        let entry = Arc::new(Entry {
            session,
            turn: tokio::sync::Mutex::new(()),
        });
        self.sessions
            .lock()
            .expect("session map lock")
            .insert(entry.session.id.clone(), entry);
        to_value(result)
    }

    async fn session_end(&self, params: SessionRef) -> EngineResult<Value> {
        let entry = self
            .sessions
            .lock()
            .expect("session map lock")
            .remove(&params.session)
            .ok_or_else(|| unknown_session(&params.session))?;
        let _turn = entry.turn.lock().await;
        self.engine.session_ended(&entry.session).await?;
        Ok(json!({}))
    }

    async fn tree_get(&self, session: &Session, params: TreeGetParams) -> EngineResult<Value> {
        let (version, whole) = self.engine.tree(session).await?;
        let start = match &params.handle {
            None => &whole,
            Some(handle) => bound::node_for_handle(handle)
                .and_then(|id| bound::find(&whole, &id))
                .ok_or_else(|| {
                    Error::new(
                        ErrorKind::NotFound,
                        format!("handle {handle:?} is not in tree version {version}"),
                    )
                    .with_next(vec![NextCall {
                        method: Method::TreeGet,
                        params: Some(json!({"session": session.id})),
                    }])
                })?,
        };
        let (root, bytes, handles) = bound::tree(start, params.depth, params.max_bytes);
        to_value(TreeGetResult {
            version,
            root,
            bytes,
            handles,
        })
    }

    async fn timeline_query(&self, params: TimelineQueryParams) -> EngineResult<Value> {
        let all = self.engine.events(&params).await?;
        let (events, bytes, next_seq) = bound::events(all, params.max_bytes);
        to_value(TimelineQueryResult {
            events,
            bytes,
            next_seq,
        })
    }

    /// Calls that name a session wait their turn on it.
    async fn in_session(&self, method: Method, params: Value) -> EngineResult<Value> {
        let id = params
            .get("session")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let entry = self.entry(id)?;
        let _turn = entry.turn.lock().await;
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
            _ => unreachable!("{} is not a session call", method.as_str()),
        }
    }
}

#[async_trait]
impl Dispatch for Daemon {
    async fn call(&self, method: Method, params: Value) -> Result<Value, Error> {
        match method {
            Method::SessionNew => self.session_new().await,
            Method::SessionEnd => self.session_end(decode(params)?).await,
            Method::AppOpen
            | Method::ActPerform
            | Method::TreeGet
            | Method::AssertState
            | Method::AssertHistory => self.in_session(method, params).await,
            Method::TimelineQuery => self.timeline_query(decode(params)?).await,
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
        }
    }
}

/// A run fails if any item failed. Otherwise a tool error in any item makes
/// the run a tool error: Plumb could not tell. Otherwise it passes.
fn run_result(run: String, items: Vec<RunItem>) -> RunResult {
    let any = |o: ItemOutcome| items.iter().any(|i| i.outcome == o);
    let outcome = if any(ItemOutcome::Fail) {
        Outcome::Fail
    } else if any(ItemOutcome::ToolError) {
        Outcome::ToolError
    } else {
        Outcome::Pass
    };
    RunResult {
        outcome,
        run,
        items,
    }
}

fn unknown_session(id: &str) -> Error {
    Error::new(ErrorKind::NotFound, format!("no session {id:?}")).with_next(vec![NextCall {
        method: Method::SessionNew,
        params: Some(json!({})),
    }])
}

/// Params were already checked against the schema, so a decode failure
/// means the Rust types and the schema disagree.
fn decode<T: DeserializeOwned>(params: Value) -> EngineResult<T> {
    serde_json::from_value(params)
        .map_err(|e| Error::new(ErrorKind::InvalidParams, format!("invalid params: {e}")))
}

fn to_value<T: Serialize>(result: T) -> EngineResult<Value> {
    serde_json::to_value(result)
        .map_err(|e| Error::new(ErrorKind::ToolError, format!("cannot encode result: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Unwired;

    #[tokio::test]
    async fn a_call_that_looked_up_its_session_before_it_ended_is_not_found() {
        let daemon = Daemon::new(Unwired);
        let created = daemon.session_new().await.unwrap();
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
}
