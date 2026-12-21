//! What the daemon delegates to: the browser, semantic model, actions,
//! timeline and build driver, behind one trait.
//!
//! The daemon itself owns sessions, run ids, params decoding, byte budgets
//! and error shaping. An [`Engine`] only does the work. Every method has a
//! default that answers `not_implemented`, so an engine can be wired up one
//! method at a time and [`Unwired`] is a valid engine on its own.

use async_trait::async_trait;
use plumb_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AppLifecycleParams, AppLifecycleResult, AppOpenParams,
        AppOpenResult, AssertHistoryParams, AssertResult, AssertStateParams, BuildRunParams,
        Capability, ClockAdvanceParams, ClockAdvanceResult, ClockState, ComponentMountParams,
        ComponentMountResult, ContractCheckParams, ContractCheckResult, DivergeParams,
        DivergeResult, Error, GraphGapsParams, GraphGapsResult, HandleReadParams, HandleReadResult,
        HttpSendParams, HttpSendResult, Node, RunItem, SessionForkParams, SessionForkResult,
        SessionPromoteParams, SessionPromoteResult, SessionSnapshot, SnapshotInfo,
        SnapshotRestoreParams, SnapshotSaveParams, TestRunParams, TimelineQueryParams,
    },
    timeline::Event,
    tool::ToolError,
};

/// An engine answers with a protocol [`Error`], so it can say `not_found` or
/// `ambiguous` as well as fail. A [`ToolError`] converts with `?` or `.into()`.
pub type EngineResult<T> = Result<T, Error>;

/// One open session, as the daemon tracks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    /// The run this session's events are recorded under.
    pub run: String,
    /// The test this session checks, as `RunItem::name` gives it, if the
    /// client said (`session.new`'s `test`).
    pub test: Option<String>,
    /// What the session was granted (`session.new`'s `capabilities`, under
    /// the daemon's ceiling), in [`Capability::ALL`]'s order. An engine
    /// refuses a world that needs one it lacks with
    /// [`crate::capability_denied`].
    pub capabilities: Vec<Capability>,
}

fn ni<T>(what: &'static str) -> EngineResult<T> {
    Err(ToolError::NotImplemented(what).into())
}

#[async_trait]
pub trait Engine: Send + Sync + 'static {
    /// A session was created. Engines open browsers and timelines here,
    /// and say which snapshot the session's test starts from, if any.
    async fn session_started(&self, _session: &Session) -> EngineResult<Option<SessionSnapshot>> {
        Ok(None)
    }

    /// A session was ended. Engines release what they opened.
    async fn session_ended(&self, _session: &Session) -> EngineResult<()> {
        Ok(())
    }

    async fn app_open(&self, _: &Session, _: AppOpenParams) -> EngineResult<AppOpenResult> {
        ni("app.open")
    }

    async fn act(&self, _: &Session, _: ActPerformParams) -> EngineResult<ActPerformResult> {
        ni("act.perform")
    }

    /// The whole current tree and its version. The daemon cuts it to fit.
    async fn tree(&self, _: &Session) -> EngineResult<(u64, Node)> {
        ni("tree.get")
    }

    async fn assert_state(&self, _: &Session, _: AssertStateParams) -> EngineResult<AssertResult> {
        ni("assert.state")
    }

    async fn assert_history(
        &self,
        _: &Session,
        _: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        ni("assert.history")
    }

    /// Events of a run, filtered by run, streams and sequence range, in
    /// sequence order. The daemon applies `max_bytes`.
    async fn events(&self, _: &TimelineQueryParams) -> EngineResult<Vec<Event>> {
        ni("timeline.query")
    }

    /// Builds under a run id the daemon allocated.
    async fn build(&self, _run: &str, _: BuildRunParams) -> EngineResult<Vec<RunItem>> {
        ni("build.run")
    }

    /// Runs tests under a run id the daemon allocated.
    async fn test(&self, _run: &str, _: TestRunParams) -> EngineResult<Vec<RunItem>> {
        ni("test.run")
    }

    async fn clock_advance(
        &self,
        _: &Session,
        _: ClockAdvanceParams,
    ) -> EngineResult<ClockAdvanceResult> {
        ni("clock.advance")
    }

    async fn clock_now(&self, _: &Session) -> EngineResult<ClockState> {
        ni("clock.now")
    }

    async fn snapshot_save(
        &self,
        _: &Session,
        _: SnapshotSaveParams,
    ) -> EngineResult<SnapshotInfo> {
        ni("snapshot.save")
    }

    /// Compares a run with its baseline. The daemon passes `max_bytes` on;
    /// the engine cuts the reply to fit.
    async fn diverge(&self, _: &DivergeParams) -> EngineResult<DivergeResult> {
        ni("timeline.diverge")
    }

    async fn snapshot_restore(
        &self,
        _: &Session,
        _: SnapshotRestoreParams,
    ) -> EngineResult<SnapshotInfo> {
        ni("snapshot.restore")
    }

    /// Sends the app a lifecycle event and answers once it settles.
    async fn app_lifecycle(
        &self,
        _: &Session,
        _: AppLifecycleParams,
    ) -> EngineResult<AppLifecycleResult> {
        ni("app.lifecycle")
    }

    /// Sends one request in at the edge of the session's slice.
    async fn http_send(&self, _: &Session, _: HttpSendParams) -> EngineResult<HttpSendResult> {
        ni("http.send")
    }

    /// Mounts one component alone in its harness page.
    async fn component_mount(
        &self,
        _: &Session,
        _: ComponentMountParams,
    ) -> EngineResult<ComponentMountResult> {
        ni("component.mount")
    }

    /// Checks a service's contracts with the services around it.
    async fn contract_check(&self, _: ContractCheckParams) -> EngineResult<ContractCheckResult> {
        ni("contract.check")
    }

    /// A part a bounded reply cut, by its handle.
    async fn handle_read(&self, _: HandleReadParams) -> EngineResult<HandleReadResult> {
        ni("handle.read")
    }

    /// A new session branched from a point in a run.
    async fn session_fork(&self, _: SessionForkParams) -> EngineResult<SessionForkResult> {
        ni("session.fork")
    }

    /// A session's actions and assertions written as a test.
    async fn session_promote(
        &self,
        _: &Session,
        _: SessionPromoteParams,
    ) -> EngineResult<SessionPromoteResult> {
        ni("session.promote")
    }

    /// What a change leaves untested.
    async fn graph_gaps(&self, _: GraphGapsParams) -> EngineResult<GraphGapsResult> {
        ni("graph.gaps")
    }
}

/// An engine with nothing wired in: every call is `not_implemented`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Unwired;

impl Engine for Unwired {}
