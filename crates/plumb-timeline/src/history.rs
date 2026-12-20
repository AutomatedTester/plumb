//! History predicates: what happened, or did not, over a whole run.

use plumb_protocol::{
    protocol::HistoryPredicate,
    timeline::Event,
    tool::{ToolError, ToolResult},
};

/// Evaluates `predicate` over `events`, in sequence order. Returns whether
/// it held and the sequence numbers that decided it:
///
/// - `once` holds when exactly one event matches `subject`; returns every
///   match.
/// - `never` holds when no event matches `subject`; returns every match,
///   which are the violations.
/// - `before` holds when both `subject` and `other` match an event and the
///   first `subject` match comes before the first `other` match; returns
///   those first matches, subject first, where they exist.
pub fn evaluate(
    events: &[Event],
    predicate: HistoryPredicate,
    subject: &dyn Fn(&Event) -> bool,
    other: Option<&dyn Fn(&Event) -> bool>,
) -> ToolResult<(bool, Vec<u64>)> {
    let all = |f: &dyn Fn(&Event) -> bool| -> Vec<u64> {
        events.iter().filter(|e| f(e)).map(|e| e.seq).collect()
    };
    let first = |f: &dyn Fn(&Event) -> bool| events.iter().find(|e| f(e)).map(|e| e.seq);
    match (predicate, other) {
        (HistoryPredicate::Once, None) => {
            let hits = all(subject);
            Ok((hits.len() == 1, hits))
        }
        (HistoryPredicate::Never, None) => {
            let hits = all(subject);
            Ok((hits.is_empty(), hits))
        }
        (HistoryPredicate::Before, Some(other)) => {
            let (s, o) = (first(subject), first(other));
            let holds = matches!((s, o), (Some(s), Some(o)) if s < o);
            Ok((holds, s.into_iter().chain(o).collect()))
        }
        (HistoryPredicate::Before, None) => Err(ToolError::Internal(
            "before needs another event to compare with".into(),
        )),
        (p, Some(_)) => Err(ToolError::Internal(format!(
            "{p:?} takes no other event; only before does"
        ))),
    }
}
