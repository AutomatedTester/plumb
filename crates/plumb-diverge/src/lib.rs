//! First divergence: align a run's timeline with a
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
/// nondeterminism. A body stored whole as a blob cannot be looked into, so
/// it always takes part and compares by its hash.
fn takes_part(e: &Event) -> bool {
    match e.stream {
        Stream::Frame => false,
        Stream::Network => e.body.get("periodic") != Some(&Value::Bool(true)),
        Stream::Clock => e.body.get("kind").and_then(Value::as_str) != Some("escaped"),
        _ => true,
    }
}

/// What two events must share to match: their stream and their body without
/// the fields that differ between any two runs, including a real clock's
/// start time, and with the run's own app origin in network URLs read as
/// [`APP`]. `seq`, `t`, `run` and `cause` are never part of it.
pub(crate) fn key(e: &Event, origin: Option<&str>) -> (Stream, Value) {
    let mut body = e.body.clone();
    if let Some(obj) = body.as_object_mut() {
        match e.stream {
            Stream::Network => {
                for field in NETWORK_NOISE {
                    obj.remove(field);
                }
                if let (Some(origin), Some(Value::String(url))) = (origin, obj.get_mut("url")) {
                    if let Some(rest) = url.strip_prefix(origin) {
                        if rest.is_empty() || rest.starts_with(['/', '?', '#']) {
                            *url = format!("{APP}{rest}");
                        }
                    }
                }
            }
            // A real clock starts at whatever the wall time was; a virtual
            // one is pinned, so its start still counts.
            Stream::Clock if obj.get("mode") == Some(&json!("real")) => {
                obj.remove("wall");
            }
            _ => {}
        }
    }
    (e.stream, body)
}

/// How a run's app origin reads in a compared URL, as in tapes.
pub const APP: &str = "{app}";

/// A run's app origin: the origin of its first request, which is the page
/// its first `app.open` loaded.
fn app_origin(events: &[&Event]) -> Option<String> {
    let url = events
        .iter()
        .filter(|e| e.stream == Stream::Network)
        .find_map(|e| e.body.get("url")?.as_str())?;
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// Whether a run's clock is virtual, by its first `clock` `start` event.
fn on_virtual_clock(events: &[&Event]) -> bool {
    events
        .iter()
        .find(|e| e.stream == Stream::Clock && e.body.get("kind") == Some(&json!("start")))
        .is_some_and(|e| e.body.get("mode") == Some(&json!("virtual")))
}

/// Splits events into units compared as a whole: on a virtual clock,
/// network events in a row with the same `t` and `cause` are one unit,
/// since their order is the browser's; every other event is its own.
fn units(events: &[&Event], group: bool) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = vec![];
    for (i, e) in events.iter().enumerate() {
        let joins = group
            && e.stream == Stream::Network
            && e.cause.is_some()
            && out.last().is_some_and(|u| {
                let prev = events[u.end - 1];
                prev.stream == Stream::Network && prev.t == e.t && prev.cause == e.cause
            });
        match out.last_mut() {
            Some(u) if joins => u.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// Pairs the events of two units, each with an equal one, in `seq` order.
/// Returns the unmatched positions on each side.
fn pair_up<K: PartialEq>(a: &[K], b: &[K]) -> (Vec<usize>, Vec<usize>) {
    let mut used = vec![false; b.len()];
    let mut left = vec![];
    for (i, x) in a.iter().enumerate() {
        match (0..b.len()).find(|&j| !used[j] && b[j] == *x) {
            Some(j) => used[j] = true,
            None => left.push(i),
        }
    }
    let right = (0..b.len()).filter(|&j| !used[j]).collect();
    (left, right)
}

/// `events` by reference, in `seq` order.
fn in_order(events: &[Event]) -> Vec<&Event> {
    let mut v: Vec<&Event> = events.iter().collect();
    v.sort_by_key(|e| e.seq);
    v
}

/// How far past the first mismatch the walk looks for the two timelines to
/// line up again, to tell inserted or dropped events from changed ones.
const LOOKAHEAD: usize = 8;

/// Walks `run` against `baseline` and reports the first event that differs.
/// `bytes` is left at 0; [`fit`] sets it.
///
/// On a virtual clock, network events in a row with the same `t` and
/// `cause` are compared as one group, in any order (see `spec/diverge.md`).
///
/// At the first mismatch, the difference is `changed` when the timelines
/// line up again just after it; `extra` when this run's next few events
/// (up to [`LOOKAHEAD`]) lead back to the baseline's, as when it made a
/// request the baseline never made; `missing` when the baseline's do; and
/// `changed` otherwise. In a group, it is the first event left unmatched.
pub fn compare(run: Side<'_>, baseline: Side<'_>) -> DivergeResult {
    let (all_a, all_b) = (in_order(run.events), in_order(baseline.events));
    let a: Vec<&Event> = all_a.iter().copied().filter(|e| takes_part(e)).collect();
    let b: Vec<&Event> = all_b.iter().copied().filter(|e| takes_part(e)).collect();
    let (oa, ob) = (app_origin(&all_a), app_origin(&all_b));
    let ka: Vec<_> = a.iter().map(|e| key(e, oa.as_deref())).collect();
    let kb: Vec<_> = b.iter().map(|e| key(e, ob.as_deref())).collect();
    let group = on_virtual_clock(&all_a) && on_virtual_clock(&all_b);
    let (ua, ub) = (units(&a, group), units(&b, group));
    // Two units match when their events pair up, in any order.
    let same = |i: usize, j: usize| {
        let (x, y) = (&ka[ua[i].clone()], &kb[ub[j].clone()]);
        x.len() == y.len() && pair_up(x, y) == (vec![], vec![])
    };
    let n = (0..ua.len().min(ub.len()))
        .take_while(|&i| same(i, i))
        .count();
    let same_inputs = matches!(
        (&run.run.dep_hash, &baseline.run.dep_hash),
        (Some(x), Some(y)) if x == y
    );
    let mut result = DivergeResult {
        run: run.run.id.clone(),
        baseline: baseline.run.id.clone(),
        outcome: DivergeOutcome::Same,
        aligned: ua[..n].iter().map(|u| u.len() as u64).sum(),
        same_inputs,
        first: None,
        nondeterminism: None,
        bytes: 0,
    };
    if n == ua.len() && n == ub.len() {
        return result;
    }

    // Both walks resume together at units (i, j): both ended, or the
    // units there match.
    let resumes = |i: usize, j: usize| {
        (i == ua.len() && j == ub.len()) || (i < ua.len() && j < ub.len() && same(i, j))
    };
    let unit_kind = if n == ua.len() {
        DivergenceKind::Missing
    } else if n == ub.len() {
        DivergenceKind::Extra
    } else if resumes(n + 1, n + 1) {
        DivergenceKind::Changed
    } else {
        (1..=LOOKAHEAD)
            .find_map(|k| {
                if resumes(n + k, n) {
                    Some(DivergenceKind::Extra)
                } else if resumes(n, n + k) {
                    Some(DivergenceKind::Missing)
                } else {
                    None
                }
            })
            .unwrap_or(DivergenceKind::Changed)
    };
    // The differing event in each run, as positions in `a` and `b`.
    let (kind, at_a, at_b) = match unit_kind {
        DivergenceKind::Extra => (unit_kind, Some(ua[n].start), None),
        DivergenceKind::Missing => (unit_kind, None, Some(ub[n].start)),
        DivergenceKind::Changed => {
            let (ra, rb) = (ua[n].clone(), ub[n].clone());
            let (left, right) = pair_up(&ka[ra.clone()], &kb[rb.clone()]);
            result.aligned += (ra.len() - left.len()) as u64;
            let (x, y) = (
                left.first().map(|i| ra.start + i),
                right.first().map(|j| rb.start + j),
            );
            let kind = match (x, y) {
                (Some(_), Some(_)) => DivergenceKind::Changed,
                (Some(_), None) => DivergenceKind::Extra,
                _ => DivergenceKind::Missing,
            };
            (kind, x, y)
        }
    };
    let event = at_a.map(|i| a[i].clone());
    let counterpart = at_b.map(|j| b[j].clone());

    // Where the difference sits in each run: at its event, or, where the
    // run has none, just before its next unit (or at its end).
    let here = |side: &[&Event], units: &[std::ops::Range<usize>], own: Option<usize>| match own {
        Some(i) => side[i].seq,
        None => units.get(n).map_or(u64::MAX, |u| side[u.start].seq),
    };
    let (run_at, base_at) = (here(&a, &ua, at_a), here(&b, &ub, at_b));
    let (before, after) = frames_around(&all_a, run_at);
    let (baseline_before, baseline_after) = frames_around(&all_b, base_at);

    let line = line::report(
        kind,
        &run.run.id,
        &baseline.run.id,
        event.as_ref().zip(at_a.map(|i| &ka[i].1)),
        counterpart.as_ref().zip(at_b.map(|j| &kb[j].1)),
    );
    let outcomes_differ = matches!(
        (run.run.outcome, baseline.run.outcome),
        (RunOutcome::Pass, RunOutcome::Fail) | (RunOutcome::Fail, RunOutcome::Pass)
    );
    if same_inputs && outcomes_differ {
        result.nondeterminism = Some(Nondeterminism {
            escaped: escaped([event.as_ref(), counterpart.as_ref()], &all_a, &all_b),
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

/// The frame events just before and just after `seq`, of events in `seq`
/// order.
fn frames_around(events: &[&Event], seq: u64) -> (Option<FrameRef>, Option<FrameRef>) {
    let frame = |e: &Event| {
        let blob = e.body.get("blob")?.as_str()?;
        (e.stream == Stream::Frame).then(|| FrameRef {
            run: e.run.clone(),
            seq: e.seq,
            blob: blob.to_string(),
        })
    };
    let before = events
        .iter()
        .rev()
        .filter(|e| e.seq < seq)
        .find_map(|e| frame(e));
    let after = events.iter().filter(|e| e.seq > seq).find_map(|e| frame(e));
    (before, after)
}

/// The dependency that escaped, where Plumb can tell: the differing
/// request when it was not answered by a fixture or a tape, then an escaped
/// clock source, then a pass-through request, in either run.
///
/// A refused request counts: the world refused it in one run and not the
/// other, so what the run asked for escaped its declarations.
fn escaped(differing: [Option<&Event>; 2], run: &[&Event], baseline: &[&Event]) -> Option<String> {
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
    let both = || run.iter().chain(baseline).copied();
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

/// A body no bigger than this gains nothing from becoming a `BlobRef`.
const SMALL_BODY: usize = 160;

/// Cuts a reply to `max_bytes`: an event body that does not fit is stored
/// with `put_blob`, which returns its hash, and replaced by its `BlobRef`,
/// the larger body first, until the reply fits. No event names such a blob,
/// so the store prunes it once it is older than its window: fetch it soon. Sets `bytes` to the size of
/// the reply. This is best effort: a reply whose bodies are already blob
/// refs is returned as it is, even over the budget.
pub fn fit(
    result: DivergeResult,
    max_bytes: u64,
    put_blob: &mut dyn FnMut(&[u8]) -> ToolResult<String>,
) -> ToolResult<DivergeResult> {
    let mut result = measured(result)?;
    while result.bytes > max_bytes {
        let Some(first) = result.first.as_mut() else {
            break;
        };
        let mut bodies: Vec<(Vec<u8>, &mut Event)> = vec![];
        for event in [first.event.as_mut(), first.counterpart.as_mut()]
            .into_iter()
            .flatten()
        {
            if event.body.get("blob").is_some() {
                continue;
            }
            let bytes = serde_json::to_vec(&event.body)
                .map_err(|e| ToolError::Internal(format!("encode event body: {e}")))?;
            if bytes.len() > SMALL_BODY {
                bodies.push((bytes, event));
            }
        }
        // On a tie, this run's event goes first (max_by_key keeps the last).
        let Some((bytes, event)) = bodies.into_iter().rev().max_by_key(|(b, _)| b.len()) else {
            break;
        };
        let hash = put_blob(&bytes)?;
        event.body = json!({"blob": hash, "media_type": "application/json"});
        result = measured(result)?;
    }
    Ok(result)
}
