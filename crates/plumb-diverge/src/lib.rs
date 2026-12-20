//! First divergence (workstream P4): align a run's timeline with a
//! baseline's, event by event, and name the first event that differs in one
//! line. `spec/diverge.md` is the contract.
//!
//! Everything here is pure over runs and events, so the engine decides
//! where they come from: [`compare`] walks two timelines, [`fit`] cuts the
//! reply to a byte budget, and [`baseline::accepted`] picks the run to
//! compare with when the caller names none.

pub mod baseline;
mod line;

use plumb_protocol::{
    protocol::{
        DivergeOutcome, DivergeResult, Divergence, DivergenceFrames, DivergenceKind, FrameRef,
        Nondeterminism,
    },
    timeline::{Event, Run, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use serde_json::{json, Value};

/// One side of a comparison: a run's record and its events in `seq` order.
#[derive(Debug, Clone, Copy)]
pub struct Side<'a> {
    pub run: &'a Run,
    pub events: &'a [Event],
}

/// Fields of a network body that differ between any two runs.
const NETWORK_NOISE: [&str; 3] = ["request", "duration_ms", "from_cache"];

/// Whether an event takes part in the comparison: frames are evidence,
/// declared polls are periodic, and escaped clocks are reported as
/// nondeterminism.
fn takes_part(e: &Event) -> bool {
    match e.stream {
        Stream::Frame => false,
        Stream::Network => e.body.get("periodic") != Some(&Value::Bool(true)),
        Stream::Clock => e.body.get("kind").and_then(Value::as_str) != Some("escaped"),
        _ => true,
    }
}

/// What two events must share to match: their stream and their body without
/// the fields that differ between any two runs. `seq`, `t`, `run` and
/// `cause` are never part of it.
fn key(e: &Event) -> (Stream, Value) {
    let mut body = e.body.clone();
    if e.stream == Stream::Network {
        if let Some(obj) = body.as_object_mut() {
            for field in NETWORK_NOISE {
                obj.remove(field);
            }
        }
    }
    (e.stream, body)
}

/// Walks `run` against `baseline` and reports the first event that differs.
/// `bytes` is left at 0; [`fit`] sets it.
pub fn compare(run: Side<'_>, baseline: Side<'_>) -> DivergeResult {
    let a: Vec<&Event> = run.events.iter().filter(|e| takes_part(e)).collect();
    let b: Vec<&Event> = baseline.events.iter().filter(|e| takes_part(e)).collect();
    let ka: Vec<_> = a.iter().map(|e| key(e)).collect();
    let kb: Vec<_> = b.iter().map(|e| key(e)).collect();
    let n = ka.iter().zip(&kb).take_while(|(x, y)| x == y).count();
    let same_inputs = matches!(
        (&run.run.dep_hash, &baseline.run.dep_hash),
        (Some(x), Some(y)) if x == y
    );
    let mut result = DivergeResult {
        run: run.run.id.clone(),
        baseline: baseline.run.id.clone(),
        outcome: DivergeOutcome::Same,
        aligned: n as u64,
        same_inputs,
        first: None,
        nondeterminism: None,
        bytes: 0,
    };
    if n == a.len() && n == b.len() {
        return result;
    }

    // Both walks resume together at (i, j): both ended, or the events there
    // match.
    let resumes = |i: usize, j: usize| {
        (i == ka.len() && j == kb.len()) || (i < ka.len() && j < kb.len() && ka[i] == kb[j])
    };
    let kind = if n == a.len() {
        DivergenceKind::Missing
    } else if n == b.len() {
        DivergenceKind::Extra
    } else if resumes(n + 1, n + 1) {
        DivergenceKind::Changed
    } else if resumes(n + 1, n) {
        DivergenceKind::Extra
    } else if resumes(n, n + 1) {
        DivergenceKind::Missing
    } else {
        DivergenceKind::Changed
    };
    let event = (kind != DivergenceKind::Missing).then(|| a[n].clone());
    let counterpart = (kind != DivergenceKind::Extra).then(|| b[n].clone());

    // Where the difference sits in each run: at its event, or, where the
    // run has none, just before its next event (or at its end).
    let here = |side: &[&Event], own: &Option<Event>| match own {
        Some(e) => e.seq,
        None => side.get(n).map_or(u64::MAX, |e| e.seq),
    };
    let (run_at, base_at) = (here(&a, &event), here(&b, &counterpart));
    let (before, after) = frames_around(run.events, run_at);
    let (baseline_before, baseline_after) = frames_around(baseline.events, base_at);

    let line = line::report(
        kind,
        &run.run.id,
        &baseline.run.id,
        event.as_ref(),
        counterpart.as_ref(),
    );
    let outcomes_differ = matches!(
        (run.run.outcome, baseline.run.outcome),
        (RunOutcome::Pass, RunOutcome::Fail) | (RunOutcome::Fail, RunOutcome::Pass)
    );
    if same_inputs && outcomes_differ {
        result.nondeterminism = Some(Nondeterminism {
            escaped: escaped(
                [event.as_ref(), counterpart.as_ref()],
                run.events,
                baseline.events,
            ),
        });
    }
    result.outcome = DivergeOutcome::Diverged;
    result.first = Some(Divergence {
        kind,
        line,
        event,
        counterpart,
        frames: DivergenceFrames {
            before,
            after,
            baseline_before,
            baseline_after,
        },
    });
    result
}

/// The frame events just before and just after `seq`.
fn frames_around(events: &[Event], seq: u64) -> (Option<FrameRef>, Option<FrameRef>) {
    let frame = |e: &Event| {
        let blob = e.body.get("blob")?.as_str()?;
        (e.stream == Stream::Frame).then(|| FrameRef {
            run: e.run.clone(),
            seq: e.seq,
            blob: blob.to_string(),
        })
    };
    let before = events.iter().rev().filter(|e| e.seq < seq).find_map(frame);
    let after = events.iter().filter(|e| e.seq > seq).find_map(frame);
    (before, after)
}

/// The dependency that escaped, where Plumb can tell: the differing
/// request when it was not answered by a fixture or a tape, then an escaped
/// clock source, then a pass-through request, in either run.
fn escaped(differing: [Option<&Event>; 2], run: &[Event], baseline: &[Event]) -> Option<String> {
    let network = |e: &Event| {
        Some(format!(
            "network {} {}",
            e.body.get("method")?.as_str()?,
            e.body.get("url")?.as_str()?
        ))
    };
    let answered_by = |e: &Event| {
        e.body
            .get("answered_by")
            .and_then(|a| a.get("kind"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let controlled = |e: &Event| matches!(answered_by(e).as_deref(), Some("fixture" | "tape"));
    let from_differing = differing
        .into_iter()
        .flatten()
        .filter(|e| e.stream == Stream::Network && !controlled(e))
        .find_map(network);
    let both = || run.iter().chain(baseline);
    from_differing
        .or_else(|| {
            both().find_map(|e| {
                let clock = e.stream == Stream::Clock
                    && e.body.get("kind").and_then(Value::as_str) == Some("escaped");
                clock
                    .then(|| {
                        e.body
                            .get("api")?
                            .as_str()
                            .map(|api| format!("clock {api}"))
                    })
                    .flatten()
            })
        })
        .or_else(|| {
            both()
                .filter(|e| {
                    e.stream == Stream::Network && answered_by(e).as_deref() == Some("pass_through")
                })
                .find_map(network)
        })
}

fn size(result: &DivergeResult) -> ToolResult<u64> {
    serde_json::to_vec(result)
        .map(|v| v.len() as u64)
        .map_err(|e| ToolError::Internal(format!("measure divergence: {e}")))
}

/// Sets `bytes` to the size of the reply that carries it. The number's own
/// digits count, so settle on a value that measures itself.
fn measured(mut result: DivergeResult) -> ToolResult<DivergeResult> {
    for _ in 0..4 {
        let bytes = size(&result)?;
        if bytes == result.bytes {
            break;
        }
        result.bytes = bytes;
    }
    Ok(result)
}

/// Cuts a reply to `max_bytes`: an event body that does not fit is stored
/// with `put_blob`, which returns its hash, and replaced by its `BlobRef`,
/// this run's event first. Sets `bytes` to the size of the reply.
pub fn fit(
    result: DivergeResult,
    max_bytes: u64,
    put_blob: &mut dyn FnMut(&[u8]) -> ToolResult<String>,
) -> ToolResult<DivergeResult> {
    let mut result = measured(result)?;
    for pick in [0, 1] {
        if result.bytes <= max_bytes {
            break;
        }
        let Some(first) = result.first.as_mut() else {
            break;
        };
        let slot = if pick == 0 {
            first.event.as_mut()
        } else {
            first.counterpart.as_mut()
        };
        let Some(event) = slot else { continue };
        if event.body.get("blob").is_some() {
            continue;
        }
        let bytes = serde_json::to_vec(&event.body)
            .map_err(|e| ToolError::Internal(format!("encode event body: {e}")))?;
        let hash = put_blob(&bytes)?;
        event.body = json!({"blob": hash, "media_type": "application/json"});
        result = measured(result)?;
    }
    Ok(result)
}
