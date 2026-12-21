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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A tap, numbered `seq`, that has been written and not yet settled.
    fn tap(traces: &mut Traces, seq: u64) {
        traces.acting();
        let (cause, _) = traces.of(seq, Stream::Action, None, &json!({"intent": "tap"}));
        assert_eq!(cause, None);
    }

    fn network(traces: &mut Traces, phase: &str, request: &str) -> Option<String> {
        let body = json!({"phase": phase, "request": request});
        traces.of(9, Stream::Network, None, &body).0
    }

    fn header(cause: &str) -> Option<String> {
        Some(trace_context(7, cause).traceparent())
    }

    #[test]
    fn a_request_carries_the_trace_its_event_names_whichever_is_asked_first() {
        let mut traces = Traces::new(7);
        tap(&mut traces, 4);
        // Written first, and sent on only once the next action started.
        assert_eq!(network(&mut traces, "request", "a"), Some("4".into()));
        traces.done();
        tap(&mut traces, 6);
        assert_eq!(traces.traceparent("a"), header("4"));
        // Sent on first.
        assert_eq!(traces.traceparent("b"), header("6"));
        traces.done();
        assert_eq!(network(&mut traces, "request", "b"), Some("6".into()));
        assert_eq!(traces.traceparent("c"), None);
        tap(&mut traces, 9);
        assert_eq!(network(&mut traces, "request", "c"), None);
    }

    #[test]
    fn a_redirect_and_every_response_belong_to_what_sent_the_request() {
        let mut traces = Traces::new(7);
        tap(&mut traces, 4);
        network(&mut traces, "request", "a");
        traces.done();
        tap(&mut traces, 6);
        // The next hop has the same id.
        assert_eq!(network(&mut traces, "request", "a"), Some("4".into()));
        assert_eq!(network(&mut traces, "response", "a"), Some("4".into()));
    }

    #[test]
    fn what_scrolling_and_aiming_lead_to_has_a_cause_before_the_action_is_written() {
        let mut traces = Traces::new(7);
        traces.acting();
        assert_eq!(network(&mut traces, "request", "a"), Some("aim-1".into()));
        assert_eq!(traces.traceparent("a"), header("aim-1"));
        traces.of(4, Stream::Action, None, &json!({"intent": "scroll"}));
        traces.done();
        traces.acting();
        assert_eq!(network(&mut traces, "request", "b"), Some("aim-2".into()));
    }

    #[test]
    fn a_clock_advances_logs_belong_to_the_advance() {
        let mut traces = Traces::new(7);
        traces.calling("clock");
        let warning = json!({"level": "warn", "text": "late"});
        let (cause, origin) = traces.of(5, Stream::Log, Some("4"), &warning);
        assert_eq!(cause.as_deref(), Some("clock-1"));
        assert_eq!(origin.trace_id, Some(trace_context(7, "clock-1").trace_id));
    }
}
