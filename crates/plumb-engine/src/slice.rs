//! Browserless sessions (`spec/services.md`, "Browserless sessions and API
//! tests"): the slice a test's world names, run for real. Its services
//! start in the world, on databases built from their migrations, with
//! their probes on the session's clock; `http.send` drives them from the
//! edge; and what each does is written to the session's run.
//!
//! A call answers once the whole slice has settled: every probe idle and
//! no call between services open, or nothing left but work that waits for
//! the virtual clock.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use plumb_daemon::{
    engine::{EngineResult, Session},
    handle::Handle,
};
use plumb_protocol::{
    protocol::{
        AssertHistoryParams, AssertResult, Choice, ClockAdvanceParams, ClockAdvanceResult,
        ClockState, ClockTarget, Error, ErrorKind, HttpFailure, HttpOutcome, HttpSendParams,
        HttpSendResult, Outcome, ProbeAccess, ProbeClockState, ServiceWork, SessionClient,
        WorkKind,
    },
    timeline::{
        trace_context, AdvanceReason, AnsweredBy, ClockBody, ClockMode, HttpSentBody,
        HttpSentEvent, NetworkBody, NetworkPhase, Origin, PlumbSource, RunOutcome, Stream,
    },
    tool::{ToolError, ToolResult},
    world::{NetworkMode, World},
};
use plumb_service::{
    env::{Environment, ProbeLoad},
    hub::{Hub, HubEvent, Listener, SessionClock as HubClock},
    plan::{plan, Planned},
    run::{start, Running, READY_TIMEOUT, READY_TRACE_ID},
    token::TokenKey,
    Postgres,
};
use plumb_timeline::{RunOptions, Store, TimelineWriter};
use plumb_world::{
    gate::Mode,
    services::{
        Answer, Failure, Observer, OpenCall, Options, Outgoing, SendError, Service, ServiceGate,
        Step, EDGE,
    },
};
use serde_json::{json, Value};
use tokio::{
    sync::{mpsc::UnboundedReceiver, oneshot},
    task::{JoinHandle, JoinSet},
};

use crate::{
    gate,
    verdict::{self, Verdict},
    world::{self, Admitted, SessionClock},
};

/// How long the slice may take to settle before a call fails.
const SETTLE_CEILING: Duration = Duration::from_secs(30);

/// How long work that looks as if it waits for the clock must stay as it
/// is before Plumb believes it.
const STILL: Duration = Duration::from_millis(100);

/// The same, when no timer was set since the request it waits on began: the
/// request is more likely at work that no probe reports (a file, a child
/// process, a long computation) than waiting for a timer set before it.
/// Work of that kind that takes longer than this is taken for waiting.
const STILL_UNSURE: Duration = Duration::from_secs(3);

/// How long a request already answered has to say so.
const ANSWER_CEILING: Duration = Duration::from_secs(5);

/// How long a ready service's probe has to connect: it does so before the
/// service binds its port, so only its hello can still be on its way.
const PROBE_GRACE: Duration = Duration::from_secs(5);

/// How long a service whose probe has gone has to exit.
const EXIT_GRACE: Duration = Duration::from_secs(1);

/// How long one `clock.advance` may take, on real time.
const ADVANCE_CEILING: Duration = Duration::from_secs(120);

/// How many timers one `clock.advance` stops at, at most.
const MAX_STEPS: usize = 100_000;

/// The service name a test runner's own process connects its probe as.
const RUNNER: &str = "test";

/// The headers Plumb sets on the requests it sends in.
const PLUMBS_HEADERS: [&str; 4] = ["traceparent", "tracestate", "host", "content-length"];

fn internal(message: impl Into<String>) -> ToolError {
    ToolError::Internal(message.into())
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidParams, message)
}

/// Where a session's virtual clock stands, a `Date.now` value.
struct Position {
    start_ms: f64,
    now_ms: Mutex<f64>,
}

impl Position {
    fn now(&self) -> f64 {
        *self.now_ms.lock().expect("clock lock")
    }

    fn set(&self, to_ms: f64) {
        *self.now_ms.lock().expect("clock lock") = to_ms;
    }

    /// `ms` on the run clock: nanoseconds since the clock's start.
    fn t(&self, ms: f64) -> u64 {
        ((ms - self.start_ms).max(0.0) * 1e6).round() as u64
    }
}

/// The run clock under a virtual clock: where the clock stands.
struct RunClock(Arc<Position>);

impl plumb_timeline::Clock for RunClock {
    fn now(&self) -> u64 {
        self.0.t(self.0.now())
    }
}

/// Writes what the slice does to the session's run.
struct Scribe {
    writer: Box<dyn TimelineWriter>,
    /// Each request sent in, by its trace.
    sent: Mutex<HashMap<String, Sent>>,
    /// Whether a pass-through host answered a call.
    passed_through: AtomicBool,
    /// Set once the slice is ready and has settled.
    ready: AtomicBool,
    /// Set when the services are told to stop: what they do from then on
    /// is no part of the run.
    closed: AtomicBool,
    /// The first event that could not be written.
    lost: Mutex<Option<String>>,
    verdict: Verdict,
}

struct Sent {
    /// The request's action, which everything in its trace names.
    cause: String,
    /// The seq of its response's event, once it is answered.
    answered: Option<u64>,
}

impl Scribe {
    fn write(
        &self,
        stream: Stream,
        cause: Option<&str>,
        origin: &Origin,
        body: Value,
    ) -> Option<u64> {
        match self.writer.append_from(stream, cause, Some(origin), body) {
            Ok(seq) => Some(seq),
            Err(e) => {
                self.lose(e.to_string());
                None
            }
        }
    }

    fn lose(&self, why: String) {
        self.lost.lock().expect("lost lock").get_or_insert(why);
    }

    fn cause(&self, origin: &Origin) -> Option<String> {
        let sent = self.sent.lock().expect("sent lock");
        sent.get(origin.trace_id.as_deref()?)
            .map(|s| s.cause.clone())
    }

    /// One step of a call between services, or of one Plumb sent in.
    fn step(&self, mut step: Step) {
        // A refused call fails the test, so the run always says which.
        let refused = step.phase == NetworkPhase::Refused;
        if self.closed.load(Ordering::SeqCst) || (!refused && self.starting(&step.origin)) {
            return;
        }
        step.origin = without_ready_trace(step.origin);
        if matches!(step.answered_by, Some(AnsweredBy::PassThrough { .. })) {
            self.passed_through.store(true, Ordering::SeqCst);
        }
        let blob = step.body.as_ref().and_then(|b| {
            let stored = self.writer.put_blob(b);
            stored.map_err(|e| self.lose(e.to_string())).ok()
        });
        let (request_body, response_body) = match step.phase {
            NetworkPhase::Request => (blob, None),
            _ => (None, blob),
        };
        let body = NetworkBody {
            phase: step.phase,
            request: step.request,
            method: step.method,
            url: step.url,
            redirect_count: None,
            status: step.status,
            mime_type: step.mime_type,
            from_cache: None,
            error: step.error,
            duration_ms: None,
            answered_by: step.answered_by,
            periodic: step.periodic.then_some(true),
            faults: (!step.faults.is_empty()).then_some(step.faults),
            request_body: request_body.map(|h| h.0),
            response_body: response_body.map(|h| h.0),
        };
        let cause = self.cause(&step.origin);
        let seq = self.write(Stream::Network, cause.as_deref(), &step.origin, json!(body));
        if step.phase == NetworkPhase::Response && step.origin.process == EDGE {
            let mut sent = self.sent.lock().expect("sent lock");
            let trace = step.origin.trace_id.as_deref().unwrap_or_default();
            if let Some(sent) = sent.get_mut(trace) {
                sent.answered = seq;
            }
        }
    }

    /// Whether something happened only because Plumb asked if a service was
    /// ready: no part of the run. What such a poll started and left running
    /// (a worker, say) is part of it from when the slice is ready.
    fn starting(&self, origin: &Origin) -> bool {
        polls_ready(origin) && !self.ready.load(Ordering::SeqCst)
    }

    /// Something a probe reported.
    fn heard(&self, event: HubEvent) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        match event {
            HubEvent::Record { origin, body, .. } => {
                if self.starting(&origin) {
                    return;
                }
                let origin = without_ready_trace(origin);
                let cause = self.cause(&origin);
                self.write(Stream::Service, cause.as_deref(), &origin, json!(body));
            }
            HubEvent::Escaped {
                service,
                api,
                detail,
                ..
            } => {
                let what = format!("clock: {api} in service:{service}");
                let body = ClockBody::Escaped { api, detail };
                self.write(Stream::Clock, None, &of(&service), json!(body));
                if let Err(e) = self.writer.declare_nondeterminism(&what) {
                    self.lose(e.to_string());
                }
            }
            HubEvent::Log {
                service,
                level,
                text,
                ..
            } => {
                let body = json!({"level": level, "text": text});
                self.write(Stream::Log, None, &of(&service), body);
            }
            HubEvent::Connected { .. } | HubEvent::Disconnected { .. } => {}
        }
    }

    fn tool_error(&self, why: &str) {
        self.verdict.tool_error();
        let _ = self
            .writer
            .append(Stream::Log, None, json!({"tool_error": why}));
    }
}

fn polls_ready(origin: &Origin) -> bool {
    origin.trace_id.as_deref() == Some(READY_TRACE_ID)
}

/// `origin`, without the trace of Plumb's ready polls: no action made it.
fn without_ready_trace(origin: Origin) -> Origin {
    if polls_ready(&origin) {
        Origin::process(origin.process)
    } else {
        origin
    }
}

fn of(service: &str) -> Origin {
    Origin::process(format!("service:{service}"))
}

/// What the probes report, written in the order it came, whether a call
/// or the background task gets to it first.
struct Reports {
    rx: Mutex<UnboundedReceiver<HubEvent>>,
    scribe: Arc<Scribe>,
}

impl Reports {
    /// Writes everything already here.
    fn drain(&self) {
        let mut rx = self.rx.lock().expect("reports lock");
        while let Ok(event) = rx.try_recv() {
            self.scribe.heard(event);
        }
    }

    /// Writes each report as it comes, until the hub is gone.
    async fn pump(self: Arc<Self>) {
        std::future::poll_fn(|cx| {
            let mut rx = self.rx.lock().expect("reports lock");
            loop {
                match rx.poll_recv(cx) {
                    std::task::Poll::Ready(Some(event)) => self.scribe.heard(event),
                    std::task::Poll::Ready(None) => return std::task::Poll::Ready(()),
                    std::task::Poll::Pending => return std::task::Poll::Pending,
                }
            }
        })
        .await;
    }
}

/// How long a call between services is held to hear what a service did
/// before it. Past that the call goes on, and the run may have what the
/// two did in another order.
const HEAR_CEILING: Duration = Duration::from_secs(1);

/// Writes the gate's steps among what the probes report, in the order
/// things happened: the two reach Plumb on connections of their own, so
/// before each step it waits for the reports that go first.
struct Steps {
    session: String,
    hub: Hub,
    reports: Arc<Reports>,
}

#[async_trait]
impl Observer for Steps {
    fn step(&self, step: Step) {
        self.reports.drain();
        self.reports.scribe.step(step);
    }

    async fn calling(&self, service: &str) {
        let heard = self.hub.caught_up(&self.session, service);
        let _ = tokio::time::timeout(HEAR_CEILING, heard).await;
    }

    /// The answer can come before the probe says the request is answered,
    /// so it waits until the service handles fewer requests than there are
    /// calls to it.
    async fn answering(&self, service: &str, open: usize) {
        let mut changes = self.hub.changes();
        let heard = async {
            loop {
                changes.borrow_and_update();
                let _ = self.hub.caught_up(&self.session, service).await;
                let handling = self.hub.busy(&self.session);
                let handling = handling
                    .iter()
                    .filter(|(s, w)| s == service && w.kind == WorkKind::Request);
                if handling.count() < open || changes.changed().await.is_err() {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(HEAR_CEILING, heard).await;
    }
}

/// Stops a task when dropped.
struct Task(JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How the slice stands.
#[derive(Debug, PartialEq)]
enum Standing {
    Idle,
    /// What is left waits for the virtual clock to move.
    Waiting,
    /// Work Plumb waits for, named.
    Busy(Vec<String>),
}

/// One running slice.
struct Live {
    session: String,
    scribe: Arc<Scribe>,
    reports: Arc<Reports>,
    _pump: Task,
    hub: Hub,
    _listener: Listener,
    probe: ProbeAccess,
    gate: Arc<ServiceGate>,
    running: Vec<Running>,
    /// The slice's services, and those of them with a probe.
    services: Vec<String>,
    probed: BTreeSet<String>,
    postgres: Option<Postgres>,
    /// `None` when time is real.
    clock: Option<Arc<Position>>,
    seed: u32,
    started: Instant,
    /// Requests sent in that may still be waiting for their answer.
    sending: Mutex<JoinSet<()>>,
    sends: AtomicU64,
    /// How many refused calls a check has already failed for.
    refusals_told: AtomicUsize,
    turn: Arc<tokio::sync::Mutex<()>>,
    /// How many timers each process had set when the slice last settled
    /// with nothing under way.
    idle_timers: Mutex<BTreeMap<(String, u64), u64>>,
}

impl Live {
    /// The work under way in the services and the calls open between them,
    /// without the declared polls and the work each one is at both ends:
    /// settling never waits for those.
    fn under_way(&self) -> (Vec<(String, ServiceWork)>, Vec<OpenCall>) {
        let mut busy = self.hub.busy(&self.session);
        let (polls, calls): (Vec<_>, Vec<_>) =
            self.gate.open_calls().into_iter().partition(|c| c.periodic);
        for poll in &polls {
            // One whose answer a fault holds is no work at its service.
            let asked = poll.held.is_none().then_some((&poll.to, WorkKind::Request));
            let ends = [(&poll.from, WorkKind::Message)];
            for (service, kind) in ends.into_iter().chain(asked) {
                let its = |(s, w): &(String, ServiceWork)| s == service && w.kind == kind;
                if let Some(at) = busy.iter().position(its) {
                    busy.remove(at);
                }
            }
        }
        (busy, calls)
    }

    /// Whether every request, job and piece of declared work under way that
    /// waits for no other service has had a timer set in its service since
    /// it began.
    fn timers_set(&self, states: &[(String, u64, ProbeClockState)]) -> bool {
        let (busy, calls) = self.under_way();
        let before = self.idle_timers.lock().expect("timers lock");
        let set = |service: &str| {
            states.iter().any(|(name, pid, state)| {
                let had = before.get(&(name.clone(), *pid)).copied().unwrap_or(0);
                name == service && state.pending > had
            })
        };
        busy.iter()
            .filter(|(_, w)| matches!(w.kind, WorkKind::Request | WorkKind::Job | WorkKind::Other))
            .filter(|(service, _)| !calls.iter().any(|c| c.from == *service))
            .all(|(service, _)| set(service))
    }

    fn standing(&self) -> Standing {
        let (busy, calls) = self.under_way();
        if busy.is_empty() && calls.is_empty() {
            return Standing::Idle;
        }
        let names = || {
            let work = busy
                .iter()
                .map(|(service, w)| format!("{service}: {}", w.detail.as_deref().unwrap_or(&w.id)));
            let open = calls
                .iter()
                .map(|c| format!("{} {} from {}", c.method, c.url, c.from));
            work.chain(open).collect()
        };
        let later = match (&self.clock, self.next_due()) {
            (Some(clock), Some(due)) => due > clock.now(),
            _ => false,
        };
        // An answer a fault holds is Plumb's to release, now or later.
        let held = calls.iter().any(|c| c.held.is_some());
        // Work that real time ends, not the clock: a query, a call that
        // left the gate's sight, or one to a service that has no probe or
        // has not yet said it received it.
        let real = busy.iter().any(|(service, w)| match w.kind {
            WorkKind::Timer => true,
            WorkKind::Message => {
                let through_the_gate = calls.iter().filter(|c| c.from == *service).count();
                let messages = busy
                    .iter()
                    .filter(|(s, w)| s == service && w.kind == WorkKind::Message);
                messages.count() > through_the_gate
            }
            WorkKind::Other => w.id == "first work report",
            WorkKind::Request | WorkKind::Job => false,
        }) || calls.iter().filter(|c| c.held.is_none()).any(|c| {
            !busy
                .iter()
                .any(|(service, w)| *service == c.to && w.kind == WorkKind::Request)
        });
        if (later || held) && !real {
            Standing::Waiting
        } else {
            Standing::Busy(names())
        }
    }

    /// When the next timer in a service, or answer a fault holds, is due.
    fn next_due(&self) -> Option<f64> {
        let timers = self.hub.next_due(&self.session).into_iter();
        timers.chain(self.gate.next_due()).reduce(f64::min)
    }

    /// Waits until the slice is idle, or waits for nothing but the clock.
    /// Each answer a `reorder` holds goes out on the way, one at a time,
    /// whenever the rest has settled.
    async fn settle(&self) -> EngineResult<()> {
        let deadline = tokio::time::Instant::now() + SETTLE_CEILING;
        let (mut work, mut calls) = (self.hub.changes(), self.gate.changes());
        loop {
            // Seen from here on: any later change wakes the waits below.
            work.borrow_and_update();
            calls.borrow_and_update();
            let changed = async {
                tokio::select! {
                    _ = work.changed() => {}
                    _ = calls.changed() => {}
                }
            };
            let standing = self.standing();
            if let Standing::Busy(what) = &standing {
                if tokio::time::timeout_at(deadline, changed).await.is_err() {
                    return Err(Error::new(
                        ErrorKind::NotIdle,
                        format!(
                            "the slice did not settle in {SETTLE_CEILING:?}: {}",
                            what.join(", ")
                        ),
                    ));
                }
                continue;
            }
            // Every report a probe had on its way is here once it answers.
            let asked = tokio::time::timeout_at(deadline, self.hub.now(&self.session)).await;
            let states =
                asked.map_err(|_| internal("the services' probes stopped answering"))??;
            let still = match standing {
                Standing::Waiting if self.timers_set(&states) => STILL,
                Standing::Waiting => STILL_UNSURE,
                _ => Duration::ZERO,
            };
            if tokio::time::timeout(still, changed).await.is_ok() {
                continue;
            }
            self.reports.drain();
            if self.gate.release_reordered() {
                continue;
            }
            if standing == Standing::Idle {
                let timers = states.into_iter().map(|(s, pid, c)| ((s, pid), c.pending));
                *self.idle_timers.lock().expect("timers lock") = timers.collect();
            }
            return Ok(());
        }
    }

    /// Reads the clock of every process, as one.
    fn combined(&self, states: &[(String, u64, ProbeClockState)]) -> (u64, u64, Option<f64>) {
        let fired = states.iter().map(|(_, _, s)| s.fired).sum();
        let pending: u64 = states.iter().map(|(_, _, s)| s.pending).sum();
        // An answer a fault holds is a timer of the world's own.
        (fired, pending + self.gate.held() as u64, self.next_due())
    }

    async fn clock_now(&self) -> EngineResult<ClockState> {
        let Some(clock) = &self.clock else {
            return Ok(ClockState {
                mode: ClockMode::Real,
                t: u64::try_from(self.started.elapsed().as_nanos()).unwrap_or(u64::MAX),
                wall_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0.0, |d| d.as_secs_f64() * 1000.0),
                pending: 0,
                next_due: None,
            });
        };
        let states = self.hub.now(&self.session).await?;
        let (_, pending, next_due) = self.combined(&states);
        Ok(ClockState {
            mode: ClockMode::Virtual,
            t: clock.t(clock.now()),
            wall_ms: clock.now(),
            pending,
            next_due: next_due.map(|d| clock.t(d)),
        })
    }

    /// Moves every service's clock together, stopping at each timer on the
    /// way to let the slice settle, so what one service's timer starts in
    /// another happens at the time it was due.
    async fn clock_advance(&self, params: &ClockAdvanceParams) -> EngineResult<ClockAdvanceResult> {
        let clock = self.clock.as_ref().ok_or_else(|| {
            invalid(
                "this session's clock is real; a [world] table in plumb.toml runs sessions on a \
                 virtual clock",
            )
        })?;
        // The next timer is the one that is next once the slice settled.
        self.settle().await?;
        let from_ms = clock.now();
        let due = || self.next_due();
        let (to_ms, reason) = match (params.ms, params.to) {
            (Some(ms), None) if ms.is_finite() && ms >= 0.0 => {
                (from_ms + ms, AdvanceReason::Duration)
            }
            (None, Some(ClockTarget::NextTimer)) => (
                due().map_or(from_ms, |d| d.max(from_ms)),
                AdvanceReason::NextTimer,
            ),
            _ => {
                return Err(invalid(
                    "clock.advance takes exactly one of ms (a duration of 0 or more) and to",
                ))
            }
        };
        if to_ms > MAX_WALL_MS {
            return Err(invalid(format!(
                "cannot move the clock to {to_ms}: past the latest time Date can hold"
            )));
        }
        let mut fired = 0;
        let mut moved = Ok(());
        let begun = Instant::now();
        for step in 1.. {
            let stop = due().map_or(to_ms, |d| d.clamp(clock.now(), to_ms));
            if step > MAX_STEPS {
                moved = Err(internal(format!(
                    "the services had more than {MAX_STEPS} timers due in one clock.advance"
                ))
                .into());
                break;
            }
            // Before the probes: what their timers do happens at `stop`.
            clock.set(stop);
            self.gate.set_now(stop);
            match self.hub.advance(&self.session, stop).await {
                Ok(states) => fired += self.combined(&states).0,
                Err(e) => {
                    moved = Err(e.into());
                    break;
                }
            }
            // Then each answer due by now, once what came before it settled.
            let settled = async {
                self.settle().await?;
                while self.gate.release_due(stop) {
                    fired += 1;
                    self.settle().await?;
                }
                Ok(())
            };
            if let Err(e) = settled.await {
                moved = Err(e);
                break;
            }
            if stop >= to_ms && due().map_or(true, |d| d > to_ms) {
                break;
            }
            if begun.elapsed() > ADVANCE_CEILING {
                moved = Err(Error::new(
                    ErrorKind::NotIdle,
                    format!(
                        "clock.advance took over {ADVANCE_CEILING:?} for {step} of the timers on \
                         its way: advance less at a time"
                    ),
                ));
                break;
            }
        }
        // The clock moved, whether or not the slice then settled.
        let (from, to) = (clock.t(from_ms), clock.t(clock.now()));
        let body = ClockBody::Advance {
            from,
            to,
            reason,
            fired,
        };
        self.scribe
            .writer
            .append(Stream::Clock, None, json!(body))?;
        moved?;
        let states = self.hub.now(&self.session).await?;
        let (_, pending, next_due) = self.combined(&states);
        Ok(ClockAdvanceResult {
            from,
            to,
            fired,
            wall_ms: clock.now(),
            pending,
            next_due: next_due.map(|d| clock.t(d)),
        })
    }

    /// `http.send`: records the request, sends it in, and answers once the
    /// slice has settled.
    async fn send(&self, params: HttpSendParams) -> EngineResult<HttpSendResult> {
        let (headers, body) = self.checked(&params)?;
        let cause = format!("send-{}", self.sends.fetch_add(1, Ordering::SeqCst) + 1);
        let trace = trace_context(self.seed, &cause);
        self.scribe.sent.lock().expect("sent lock").insert(
            trace.trace_id.clone(),
            Sent {
                cause: cause.clone(),
                answered: None,
            },
        );
        let origin = Origin {
            trace_id: Some(trace.trace_id.clone()),
            span_id: Some(trace.span_id.clone()),
            ..Origin::process(EDGE)
        };
        let record = HttpSentBody {
            source: PlumbSource::Plumb,
            event: HttpSentEvent::HttpSent,
            service: params.service.clone(),
            method: params.method.clone(),
            path: params.path.clone(),
            headers: params.headers,
            body: params.body,
            text: params.text,
        };
        let seq = self.scribe.writer.append_from(
            Stream::Action,
            Some(&cause),
            Some(&origin),
            json!(record),
        )?;
        let out = Outgoing {
            service: params.service,
            method: params.method,
            path: params.path,
            headers,
            body,
            trace: trace.clone(),
        };
        // On a task of its own: a caller that goes away does not cut it
        // short, and one left waiting for the clock goes on.
        let (done, mut answer) = oneshot::channel();
        let gate = self.gate.clone();
        let scribe = self.scribe.clone();
        let mut opened = self.gate.changes();
        self.sending
            .lock()
            .expect("sending lock")
            .spawn(async move {
                let answer = gate.send(out).await;
                let failed = matches!(&answer, Err(SendError::Service(_)));
                // Here, as the caller may have left with it still waiting.
                if failed && !scribe.closed.load(Ordering::SeqCst) {
                    scribe.verdict.fail();
                }
                let _ = done.send(answer);
            });
        let open = || {
            let mut calls = self.gate.open_calls().into_iter();
            calls.any(|c| c.from == EDGE && c.trace_id.as_deref() == Some(&trace.trace_id))
        };
        // Once it is under way, settling waits for it.
        let mut early = None;
        while early.is_none() && !open() {
            tokio::select! {
                _ = opened.changed() => {}
                answer = &mut answer => early = Some(answer.ok()),
            }
        }
        self.settle().await?;
        let answer = match early {
            Some(answer) => answer,
            None if open() => return self.sent(None, seq, &trace.trace_id),
            None => {
                let answer = tokio::time::timeout(ANSWER_CEILING, answer).await;
                answer
                    .map_err(|_| internal("the request ended without an answer"))?
                    .ok()
            }
        };
        let answer = answer.ok_or_else(|| internal("the request was dropped before its answer"))?;
        self.sent(Some(answer), seq, &trace.trace_id)
    }

    /// Refuses a check on what a service did when it records nothing here:
    /// its `never` would pass whatever it did.
    fn records(&self, params: &AssertHistoryParams) -> EngineResult<()> {
        let matchers = std::iter::once(&params.subject).chain(&params.other);
        for matcher in matchers.filter(|m| m.stream == Stream::Service) {
            let process = matcher.process.as_deref().unwrap_or_default();
            let Some(name) = process.strip_prefix("service:") else {
                let unseen = self.services.iter().find(|s| !self.probed.contains(*s));
                if let (true, Some(name)) = (process.is_empty(), unseen) {
                    return Err(invalid(format!(
                        "service {name} runs without a probe, so nothing records what it does: \
                         name the process to check, or match calls on the network stream"
                    )));
                }
                continue;
            };
            if !self.services.iter().any(|s| s == name) {
                return Err(invalid(format!(
                    "the session's slice runs no service {name:?}: match its calls on the \
                     network stream instead"
                )));
            }
            if !self.probed.contains(name) {
                return Err(invalid(format!(
                    "service {name} runs without a probe, so nothing records what it does: match \
                     its calls on the network stream instead"
                )));
            }
        }
        Ok(())
    }

    /// The headers and body to send, or why the request is refused.
    #[allow(clippy::type_complexity)]
    fn checked(&self, params: &HttpSendParams) -> EngineResult<(Vec<(String, String)>, Vec<u8>)> {
        if !self.services.contains(&params.service) {
            let mut error = Error::new(
                ErrorKind::NotFound,
                format!("the session's slice runs no service {:?}", params.service),
            );
            let choices = self.services.iter().map(|s| Choice {
                value: s.clone(),
                detail: None,
            });
            error.data.choices = Some(choices.collect());
            return Err(error);
        }
        let mut headers: Vec<(String, String)> =
            params.headers.clone().into_iter().flatten().collect();
        let named = |headers: &[(String, String)], wanted: &str| {
            let found = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted));
            found.map(|(_, value)| value.clone())
        };
        if let Some(name) = PLUMBS_HEADERS.iter().find(|n| named(&headers, n).is_some()) {
            return Err(invalid(format!("Plumb sets {name} itself: leave it out")));
        }
        let body = match (&params.body, &params.text) {
            (Some(_), Some(_)) => {
                return Err(invalid("http.send takes at most one of body and text"))
            }
            (Some(json), None) => {
                match named(&headers, "content-type") {
                    None => headers.push(("content-type".into(), "application/json".into())),
                    Some(kind) if is_json(&kind) => {}
                    Some(kind) => {
                        return Err(invalid(format!(
                            "body is sent as JSON, but content-type is {kind}: send it as text"
                        )))
                    }
                }
                json.to_string().into_bytes()
            }
            (None, Some(text)) => text.clone().into_bytes(),
            (None, None) => Vec::new(),
        };
        // Before it is recorded, so a request never sent leaves no record.
        plumb_world::services::check_request(&params.method, &params.path, &headers)
            .map_err(|e| invalid(e.to_string()))?;
        Ok((headers, body))
    }

    /// The result of a request: its answer, or `None` while it waits.
    fn sent(
        &self,
        answer: Option<Result<Answer, SendError>>,
        seq: u64,
        trace: &str,
    ) -> EngineResult<HttpSendResult> {
        let mut result = HttpSendResult {
            outcome: HttpOutcome::Pending,
            status: None,
            headers: None,
            body: None,
            text: None,
            failure: None,
            seq,
            bytes: 0,
            handles: Vec::new(),
        };
        let answer = match answer {
            None => return Ok(result),
            Some(Ok(answer)) => answer,
            Some(Err(SendError::Service(failure))) => {
                result.outcome = HttpOutcome::Failed;
                result.failure = Some(match failure {
                    Failure::Refused => HttpFailure::Refused,
                    Failure::Reset => HttpFailure::Reset,
                });
                return Ok(result);
            }
            Some(Err(SendError::BadRequest(why))) => return Err(invalid(why)),
            Some(Err(e)) => return Err(internal(e.to_string()).into()),
        };
        let mut headers: BTreeMap<String, String> = BTreeMap::new();
        for (name, value) in &answer.headers {
            let value = String::from_utf8_lossy(value.as_bytes());
            let joined = headers.entry(name.to_string());
            joined
                .and_modify(|all| {
                    *all += if name == "set-cookie" { "\n" } else { ", " };
                    *all += &value;
                })
                .or_insert_with(|| value.clone().into_owned());
        }
        result.outcome = HttpOutcome::Answered;
        result.status = Some(answer.status);
        let json = headers.get("content-type").is_some_and(|k| is_json(k));
        result.headers = Some(headers);
        if answer.body.is_empty() {
            return Ok(result);
        }
        if json {
            result.body = serde_json::from_slice(&answer.body).ok();
        }
        if result.body.is_none() {
            match String::from_utf8(answer.body.to_vec()) {
                Ok(text) => result.text = Some(text),
                Err(_) => {
                    // Its response's event names the blob that holds it.
                    let sent = self.scribe.sent.lock().expect("sent lock");
                    let event = sent.get(trace).and_then(|s| s.answered);
                    result.handles.extend(event.map(|seq| {
                        Handle::Events {
                            run: self.scribe.writer.run().to_owned(),
                            from: seq,
                            to: Some(seq),
                            streams: Some(vec![Stream::Network]),
                        }
                        .render()
                    }));
                }
            }
        }
        Ok(result)
    }

    /// Ends the slice: its probes, its services, then the calls between
    /// them, then its databases and its run.
    async fn finish(self) -> EngineResult<()> {
        self.reports.drain();
        let mut running = self.running;
        let connected = self.hub.connected(&self.session);
        for service in &mut running {
            // One whose probe is gone is on its way out: the connection
            // closes a moment before the process can be seen to have exited.
            if self.probed.contains(&service.name) && !connected.contains(&service.name) {
                let deadline = tokio::time::Instant::now() + EXIT_GRACE;
                while service.exited().is_none() && tokio::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            // Nothing but the service itself ends it while the run goes on.
            if let Some(status) = service.exited() {
                let text = format!("the service exited while the test ran: {status}");
                let body = json!({"level": "error", "text": text});
                let origin = of(&service.name);
                self.scribe.write(Stream::Log, None, &origin, body);
                self.scribe.verdict.fail();
            }
        }
        if !self.gate.refused().is_empty() {
            self.scribe.verdict.fail();
        }
        // What the services do as they stop is no part of the run.
        self.scribe.closed.store(true, Ordering::SeqCst);
        self.hub.close(&self.session);
        let mut stopping = JoinSet::new();
        for service in running {
            stopping.spawn(service.stop());
        }
        while let Some(stopped) = stopping.join_next().await {
            if let Ok(Err(e)) = stopped {
                self.scribe.tool_error(&e.to_string());
            }
        }
        let mut sending = self.sending.into_inner().expect("sending lock");
        sending.shutdown().await;
        match Arc::try_unwrap(self.gate) {
            Ok(gate) => {
                for e in &gate.stop().await.tool_errors {
                    self.scribe.tool_error(e);
                }
            }
            Err(_) => self
                .scribe
                .tool_error("a call was still using the services' gate when the session ended"),
        }
        if let Some(postgres) = self.postgres {
            if let Err(e) = postgres.stop().await {
                self.scribe.tool_error(&e.to_string());
            }
        }
        let lost = self.scribe.lost.lock().expect("lost lock").take();
        if let Some(why) = lost {
            self.scribe
                .tool_error(&format!("part of the run is missing: {why}"));
        }
        let outcome = self.scribe.verdict.outcome();
        self.scribe.writer.finish(outcome).map_err(Into::into)
    }
}

/// The latest time `Date` can hold, in ms.
const MAX_WALL_MS: f64 = 8.64e15;

/// Whether a content type is JSON: `application/json` or any `+json`.
fn is_json(content_type: &str) -> bool {
    let kind = content_type.split(';').next().unwrap_or_default().trim();
    let kind = kind.to_ascii_lowercase();
    kind == "application/json" || kind.ends_with("+json")
}

/// The slices an engine has running, one to a browserless session.
pub(crate) struct Slices {
    world: Option<World>,
    root: PathBuf,
    tapes: Mode,
    live: Mutex<HashMap<String, Arc<Live>>>,
    /// The test whose world each run was in, for the forks of it: a fork's
    /// own run names no test.
    tests: Mutex<HashMap<String, String>>,
    stopping: AtomicBool,
}

impl Slices {
    pub(crate) fn new(world: Option<World>, root: PathBuf) -> Self {
        Slices {
            world,
            root,
            tapes: Mode::Replay,
            live: Mutex::new(HashMap::new()),
            tests: Mutex::new(HashMap::new()),
            stopping: AtomicBool::new(false),
        }
    }

    pub(crate) fn recording_tapes(self) -> Self {
        Slices {
            tapes: Mode::Record,
            ..self
        }
    }

    /// Starts the slice the session's test's world names, and its run. A
    /// forked session runs in the world of the run it was forked from.
    pub(crate) async fn start(
        &self,
        store: &Store,
        session: &Session,
        run: RunOptions,
    ) -> EngineResult<()> {
        let test = match &session.fork {
            Some(fork) => self
                .tests
                .lock()
                .expect("tests lock")
                .get(&fork.run)
                .cloned(),
            None => session.test.clone(),
        };
        let test = test.as_deref();
        let world = world::for_session(self.world.as_ref(), test);
        let admitted = world::admit(session, world, self.tapes)?;
        let world = admitted.world.clone().unwrap_or_default();
        let slice = world.slice.as_deref().ok_or_else(|| {
            invalid(
                "a browserless session runs its test's slice, and the test's world names none: \
                 set slice in [world] or in one of its overrides",
            )
        })?;
        if admitted.recording {
            return Err(
                ToolError::NotImplemented("recording tapes in a browserless session").into(),
            );
        }
        if world.snapshot.is_some() {
            return Err(ToolError::NotImplemented("snapshots in a browserless session").into());
        }
        if self.stopping.load(Ordering::SeqCst) {
            return Err(internal("the engine is shutting down: it starts no more sessions").into());
        }
        let live = begin(
            &self.root, store, session, run, slice, test, &world, &admitted,
        )
        .await?;
        if let Some(test) = test {
            let mut tests = self.tests.lock().expect("tests lock");
            tests.insert(session.run.clone(), test.to_owned());
        }
        let live = Arc::new(live);
        let late = {
            let mut all = self.live.lock().expect("slices lock");
            // Looked at again under the lock shutdown takes its slices
            // under: one it did not see is ended here.
            let late = self.stopping.load(Ordering::SeqCst);
            if !late {
                all.insert(session.id.clone(), live.clone());
            }
            late
        };
        if late {
            let why = "the engine shut down as the session started";
            live.scribe.tool_error(why);
            let _ = end(live).await;
            return Err(internal(why).into());
        }
        Ok(())
    }

    fn live_of(&self, session: &Session) -> EngineResult<Arc<Live>> {
        let live = self.live.lock().expect("slices lock");
        live.get(&session.id).cloned().ok_or_else(|| {
            internal(format!(
                "the engine has no slice for session {}",
                session.id
            ))
            .into()
        })
    }

    pub(crate) fn probe(&self, session: &Session) -> Option<ProbeAccess> {
        self.live_of(session).ok().map(|live| live.probe.clone())
    }

    pub(crate) fn passed_through(&self, session: &Session) -> bool {
        let live = self.live_of(session);
        live.is_ok_and(|l| l.scribe.passed_through.load(Ordering::SeqCst))
    }

    pub(crate) async fn end(&self, session: &Session) -> EngineResult<()> {
        let live = self.live.lock().expect("slices lock").remove(&session.id);
        match live {
            Some(live) => end(live).await,
            None => Ok(()),
        }
    }

    /// Ends every slice still running as a tool error, and starts no more.
    pub(crate) async fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let running: Vec<_> = self.live.lock().expect("slices lock").drain().collect();
        for (_, live) in running {
            live.scribe
                .tool_error("the engine shut down before the session ended");
            let _ = end(live).await;
        }
    }

    pub(crate) async fn http_send(
        &self,
        session: &Session,
        params: HttpSendParams,
    ) -> EngineResult<HttpSendResult> {
        let live = self.live_of(session)?;
        let _turn = live.turn.lock().await;
        let result = live.send(params).await;
        // A service not in the slice is the caller's mistake, not the
        // app's; so is a request HTTP cannot carry.
        if !matches!(&result, Err(e) if e.data.kind == ErrorKind::NotFound) {
            // A connection refused or reset is the service's failure.
            live.scribe.verdict.note(&result, |r| match r.outcome {
                HttpOutcome::Failed => Outcome::Fail,
                HttpOutcome::Answered | HttpOutcome::Pending => Outcome::Pass,
            });
        }
        result
    }

    pub(crate) async fn assert_history(
        &self,
        store: &Store,
        session: &Session,
        params: AssertHistoryParams,
    ) -> EngineResult<AssertResult> {
        let live = self.live_of(session)?;
        let _turn = live.turn.lock().await;
        let mut result = live
            .records(&params)
            .and_then(|()| plumb_act::assert_history(store, &session.run, &params));
        if let Ok(assert) = &mut result {
            let refused = live.gate.refused();
            let told = live.refusals_told.swap(refused.len(), Ordering::SeqCst);
            verdict::with_refusals(assert, refused.get(told..).unwrap_or_default());
        }
        live.scribe.verdict.note(&result, |r| r.outcome);
        result
    }

    pub(crate) async fn clock_advance(
        &self,
        session: &Session,
        params: ClockAdvanceParams,
    ) -> EngineResult<ClockAdvanceResult> {
        let live = self.live_of(session)?;
        let _turn = live.turn.lock().await;
        let result = live.clock_advance(&params).await;
        live.scribe.verdict.note(&result, |_| Outcome::Pass);
        result
    }

    pub(crate) async fn clock_now(&self, session: &Session) -> EngineResult<ClockState> {
        let live = self.live_of(session)?;
        let _turn = live.turn.lock().await;
        let result = live.clock_now().await;
        live.scribe.verdict.note(&result, |_| Outcome::Pass);
        result
    }
}

/// Waits for the call in flight, if any, and finishes the slice.
async fn end(live: Arc<Live>) -> EngineResult<()> {
    drop(live.turn.clone().lock_owned().await);
    let mut live = live;
    // That call gives up its turn just before the slice itself.
    for _ in 0..100 {
        match Arc::try_unwrap(live) {
            Ok(live) => return live.finish().await,
            Err(shared) => live = shared,
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Err(internal("the slice was still in use when its session ended").into())
}

/// Starts everything a slice needs and waits until its services are ready
/// and have settled.
#[allow(clippy::too_many_arguments)]
async fn begin(
    root: &Path,
    store: &Store,
    session: &Session,
    mut run: RunOptions,
    slice: &str,
    test: Option<&str>,
    world: &World,
    admitted: &Admitted,
) -> EngineResult<Live> {
    // What is wrong with the tables is said before anything starts.
    let config = world::services(root)?;
    let planned = plan(&config, Some(slice), root)?;
    let probed: BTreeSet<String> = planned
        .iter()
        .filter(|p| p.service.has_probe())
        .map(|p| p.name.clone())
        .collect();
    let (tape, tape_path) = match test {
        Some(test) => gate::replayed(root, world, test)?,
        None => (None, None),
    };
    let load = probes(root, &planned)?;
    let postgres = databases(root, &config, &planned).await?;

    let started_at = run.started_at.clone();
    let (clock, mode, start_body) = match &admitted.clock {
        SessionClock::Virtual(config) => {
            let position = Arc::new(Position {
                start_ms: config.start_ms,
                now_ms: Mutex::new(config.start_ms),
            });
            run.clock = Some(Box::new(RunClock(position.clone())));
            let start = ClockBody::Start {
                mode: ClockMode::Virtual,
                wall: config.wall.clone(),
                seed: Some(config.seed),
            };
            (Some(position), ClockMode::Virtual, start)
        }
        _ => {
            let start = ClockBody::Start {
                mode: ClockMode::Real,
                wall: started_at,
                seed: None,
            };
            (None, ClockMode::Real, start)
        }
    };
    let seed = world.seed.unwrap_or(0);
    run.client = Some(SessionClient::None);
    // Just before the run's own clock starts, so the two agree.
    let started = Instant::now();
    let scribe = Arc::new(Scribe {
        writer: Box::new(store.create_run(&session.run, run)?),
        sent: Mutex::new(HashMap::new()),
        passed_through: AtomicBool::new(false),
        ready: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        lost: Mutex::new(None),
        verdict: Verdict::default(),
    });
    let writer = scribe.clone();
    let live = async {
        writer
            .writer
            .append(Stream::Clock, None, json!(start_body))?;
        if !admitted.closed.is_empty() {
            let note = world::closed_hosts(&admitted.closed, false);
            writer.writer.append(Stream::Log, None, note)?;
        }
        for name in planned
            .iter()
            .map(|p| &p.name)
            .filter(|n| !probed.contains(*n))
        {
            let what = format!("service:{name} has no probe");
            writer.writer.declare_nondeterminism(&what)?;
        }

        let (hub, events) = Hub::new(TokenKey::generate());
        let reports = Arc::new(Reports {
            rx: Mutex::new(events),
            scribe: scribe.clone(),
        });
        let pump = Task(tokio::spawn(reports.clone().pump()));
        let (url, listener) = hub
            .listen(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .map_err(|e| internal(format!("the service hub: {e}")))?;
        let now_ms = match &clock {
            Some(clock) => clock.now(),
            None => 0.0,
        };
        let hub_clock = HubClock {
            clock: mode,
            now_ms,
            seed,
        };
        let mut connecting: BTreeMap<String, _> = planned
            .iter()
            .filter(|p| p.service.has_probe())
            .map(|p| {
                (
                    p.name.clone(),
                    p.service.periodic.clone().unwrap_or_default(),
                )
            })
            .collect();
        connecting.insert(RUNNER.into(), Vec::new());
        hub.open(&session.id, hub_clock, connecting);
        let probe = ProbeAccess {
            url: url.clone(),
            token: hub.key().sign(&session.id, RUNNER),
        };

        let mut gated = world.clone();
        if admitted.world.is_none() {
            // Nothing gates a repository with no [world].
            gated.network = Some(NetworkMode::Open);
        }
        let declared = config.services.iter().flatten();
        let services = declared.map(|(name, service)| {
            let service = Service {
                port: service.port,
                in_slice: planned.iter().any(|p| p.name == *name),
            };
            (name.clone(), service)
        });
        let steps = Steps {
            session: session.id.clone(),
            hub: hub.clone(),
            reports: reports.clone(),
        };
        let gate = ServiceGate::start(
            Options {
                world: gated,
                mode: Mode::Replay,
                tape,
                tape_path,
                root: root.to_path_buf(),
                services: services.collect(),
                code: None,
                now_ms: clock.as_ref().map(|c| c.now()),
            },
            Arc::new(steps),
        )
        .await?;

        let environment = Environment {
            database_urls: match &postgres {
                Some(postgres) => names(&planned)
                    .map(|db| (db.clone(), postgres.url(db)))
                    .collect(),
                None => BTreeMap::new(),
            },
            inherited: ["NODE_OPTIONS", "PYTHONPATH"]
                .iter()
                .filter_map(|name| Some(((*name).to_owned(), std::env::var(name).ok()?)))
                .collect(),
            ..Environment::default()
        };
        let load = ProbeLoad { url, ..load };
        let environment = environment.with_probe(load, hub.key().clone(), &session.id);
        let mut starting = JoinSet::new();
        for (order, planned) in planned.iter().cloned().enumerate() {
            let callees = config.services.iter().flatten().map(|(name, _)| name);
            let environment = Environment {
                service_urls: callees
                    .filter_map(|to| Some((to.clone(), gate.url(&planned.name, to)?)))
                    .collect(),
                ..environment.clone()
            };
            let vars = environment.for_service(&planned)?;
            starting.spawn(async move { (order, start(&planned, &vars, READY_TIMEOUT).await) });
        }
        let mut running = Vec::new();
        let mut failed = None;
        while let Some(started) = starting.join_next().await {
            match started.map_err(|e| internal(format!("starting a service: {e}")))? {
                (order, Ok(service)) => running.push((order, service)),
                (_, Err(e)) => failed = failed.or(Some(e)),
            }
        }
        running.sort_by_key(|(order, _)| *order);
        let live = Live {
            session: session.id.clone(),
            scribe: scribe.clone(),
            reports,
            _pump: pump,
            hub,
            _listener: listener,
            probe,
            gate: Arc::new(gate),
            running: running.into_iter().map(|(_, service)| service).collect(),
            services: planned.iter().map(|p| p.name.clone()).collect(),
            probed,
            postgres,
            clock,
            seed,
            started,
            sending: Mutex::new(JoinSet::new()),
            sends: AtomicU64::new(0),
            refusals_told: AtomicUsize::new(0),
            turn: Arc::new(tokio::sync::Mutex::new(())),
            idle_timers: Mutex::new(BTreeMap::new()),
        };
        let ready = match failed {
            Some(e) => Err(e.into()),
            None => live.ready().await,
        };
        match ready {
            Ok(()) => Ok(live),
            Err(e) => {
                live.scribe.tool_error(&e.message);
                let _ = live.finish().await;
                Err(e)
            }
        }
    };
    let live: EngineResult<Live> = live.await;
    if live.is_err() {
        // The caller never learns this run; a second finish changes nothing.
        let _ = writer.writer.finish(RunOutcome::ToolError);
    }
    live
}

impl Live {
    /// Waits until every probe is connected and the services have settled
    /// from starting: from here on, what they do is the test's.
    async fn ready(&self) -> EngineResult<()> {
        let mut changes = self.hub.changes();
        let missing = || {
            let connected = self.hub.connected(&self.session);
            self.probed.difference(&connected).next().cloned()
        };
        let all_in = async {
            while missing().is_some() {
                let _ = changes.changed().await;
            }
        };
        if tokio::time::timeout(PROBE_GRACE, all_in).await.is_err() {
            let name = missing().unwrap_or_default();
            return Err(internal(format!(
                "service {name} is ready but its probe never connected: see its output, or run \
                 it without one (probe = false in [services.{name}])"
            ))
            .into());
        }
        self.settle().await?;
        self.scribe.ready.store(true, Ordering::SeqCst);
        self.gate.begin_faults();
        Ok(())
    }
}

/// The databases the slice's services use, each once.
fn names(planned: &[Planned]) -> impl Iterator<Item = &String> {
    let names: BTreeSet<&String> = planned
        .iter()
        .filter_map(|p| p.service.database.as_ref())
        .collect();
    names.into_iter()
}

/// Starts Postgres with the slice's databases, if it uses any.
async fn databases(
    root: &Path,
    config: &plumb_protocol::services::ServicesConfig,
    planned: &[Planned],
) -> ToolResult<Option<Postgres>> {
    if names(planned).next().is_none() {
        return Ok(None);
    }
    let postgres = Postgres::start().await?;
    for name in names(planned) {
        let database = config.databases.as_ref().and_then(|d| d.get(name));
        // `plan` has checked that it is declared.
        let Some(database) = database else { continue };
        let created = postgres
            .create(name, &root.join(&database.migrations))
            .await;
        if let Err(e) = created {
            let _ = postgres.stop().await;
            return Err(e);
        }
    }
    Ok(Some(postgres))
}

/// Where the probes the slice loads are: the paths `PLUMB_PROBE_NODE` and
/// `PLUMB_PROBE_PYTHON` give, then the repository's own copy, then the
/// source tree this Plumb was built from. One that is needed and not there
/// is a tool error that says so.
fn probes(root: &Path, planned: &[Planned]) -> ToolResult<ProbeLoad> {
    use plumb_protocol::services::Runtime;
    let built_from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let find = |runtime: Runtime, var: &str, paths: &[&str], what: &str| {
        if let Some(given) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(given));
        }
        let found = [root, &built_from]
            .iter()
            .flat_map(|dir| paths.iter().map(|p| dir.join(p)))
            .find(|p| p.exists());
        let needed = |p: &&Planned| p.service.runtime == runtime && p.service.has_probe();
        match (found, planned.iter().find(needed)) {
            (Some(path), _) => Ok(path.canonicalize().unwrap_or(path)),
            (None, None) => Ok(PathBuf::new()),
            (None, Some(service)) => Err(internal(format!(
                "service {} needs the {what}, which is not here: set {var} to it",
                service.name
            ))),
        }
    };
    Ok(ProbeLoad {
        url: String::new(),
        node: find(
            Runtime::Node,
            "PLUMB_PROBE_NODE",
            &[
                "node_modules/@plumb/probe-node/dist/probe.js",
                "probe/node/dist/probe.js",
            ],
            "Node.js probe (its built dist/probe.js)",
        )?,
        python: find(
            Runtime::Python,
            "PLUMB_PROBE_PYTHON",
            &["probe/python/src"],
            "Python probe (the directory that holds plumb_probe)",
        )?,
    })
}
