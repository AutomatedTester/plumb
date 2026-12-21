//! Which action a session's events come from (`spec/services.md`, "One
//! causal timeline"): the cause and the origin written on each event of a
//! browser session, and the `traceparent` its requests carry while an
//! action is under way.

use std::collections::HashMap;

use plumb_protocol::timeline::{trace_context, Origin, Stream};
use plumb_world::network::Tracer;
use serde_json::Value;

/// What a session is doing now.
enum Doing {
    /// Nothing that starts a trace.
    Nothing,
    /// A call whose action event, not yet written, will be the cause.
    Acting,
    /// The action, or other call, that events now come from.
    Cause(String),
}

/// The causes of one session's events. The session's writer asks it about
/// each event under its own lock, so events are numbered in the order they
/// are asked about.
pub(crate) struct Traces {
    /// The world's seed.
    seed: u32,
    doing: Doing,
    /// What each network request came from, so that its response does too,
    /// however late it is.
    requests: HashMap<String, Option<String>>,
    /// Puts the trace on the browser's requests, once its network is gated.
    tracer: Option<Tracer>,
    /// How many calls of each kind that name their own cause were made.
    calls: HashMap<&'static str, u64>,
}

impl Traces {
    pub(crate) fn new(seed: u32) -> Traces {
        Traces {
            seed,
            doing: Doing::Nothing,
            requests: HashMap::new(),
            tracer: None,
            calls: HashMap::new(),
        }
    }

    pub(crate) fn set_tracer(&mut self, tracer: Tracer) {
        self.tracer = Some(tracer);
        self.trace_requests();
    }

    /// A call starts whose action event becomes the cause of what follows.
    pub(crate) fn acting(&mut self) {
        self.set(Doing::Acting);
    }

    /// A call that writes no action event starts: what follows comes from
    /// `<kind>-<n>`, the run's `n`th such call.
    pub(crate) fn calling(&mut self, kind: &'static str) {
        let n = self.calls.entry(kind).or_default();
        *n += 1;
        let cause = format!("{kind}-{n}");
        self.set(Doing::Cause(cause));
    }

    /// The call has settled: what follows comes from none.
    pub(crate) fn done(&mut self) {
        self.set(Doing::Nothing);
    }

    fn set(&mut self, doing: Doing) {
        self.doing = doing;
        self.trace_requests();
    }

    fn trace_requests(&self) {
        if let Some(tracer) = &self.tracer {
            tracer.set(match &self.doing {
                Doing::Cause(cause) => Some(trace_context(self.seed, cause).traceparent()),
                _ => None,
            });
        }
    }

    /// The cause and origin of the event numbered `seq`, given the ones its
    /// writer named.
    pub(crate) fn of(
        &mut self,
        seq: u64,
        stream: Stream,
        cause: Option<&str>,
        body: &Value,
    ) -> (Option<String>, Origin) {
        let own = body["source"] == "plumb" || body.get("tool_error").is_some();
        let process = match stream {
            Stream::Action | Stream::Tree | Stream::Network | Stream::Log if !own => "browser",
            _ => "plumb",
        };
        if stream == Stream::Action && matches!(self.doing, Doing::Acting) {
            // The action starts the trace its number names.
            let cause = seq.to_string();
            let origin = self.origin(process, Some(&cause), true);
            self.set(Doing::Cause(cause));
            return (None, origin);
        }
        let now = match &self.doing {
            Doing::Cause(cause) => Some(cause.clone()),
            _ => None,
        };
        let cause = match stream {
            Stream::Network => {
                let id = body["request"].as_str().unwrap_or_default();
                let named = cause.map(str::to_owned);
                if body["phase"] == "request" {
                    let from = named.or(now);
                    self.requests.insert(id.to_owned(), from.clone());
                    from
                } else {
                    named.or_else(|| self.requests.get(id).cloned().unwrap_or(now))
                }
            }
            Stream::Tree | Stream::Log if cause.is_none() => now,
            _ => cause.map(str::to_owned),
        };
        // A request belongs to the action's own span, which is the parent
        // its `traceparent` names.
        let origin = self.origin(process, cause.as_deref(), stream == Stream::Network);
        (cause, origin)
    }

    fn origin(&self, process: &str, cause: Option<&str>, span: bool) -> Origin {
        let trace = cause.map(|c| trace_context(self.seed, c));
        Origin {
            process: process.to_owned(),
            span_id: trace.as_ref().filter(|_| span).map(|t| t.span_id.clone()),
            trace_id: trace.map(|t| t.trace_id),
            parent_span_id: None,
        }
    }
}
