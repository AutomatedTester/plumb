//! First divergence (workstream P4): align a run's timeline with a
//! baseline's, event by event, and name the first event that differs in one
//! line. [`spec/diverge.md`](../../spec/diverge.md) is the contract.
//!
//! Everything here is pure over runs and events, so the engine decides
//! where they come from: [`compare`] walks two timelines, [`fit`] cuts the
//! reply to a byte budget, and [`baseline::accepted`] picks the run to
//! compare with when the caller names none.

pub mod baseline;

use plumb_protocol::{
    protocol::DivergeResult,
    timeline::{Event, Run},
    tool::ToolResult,
};

/// One side of a comparison: a run's record and its events in `seq` order.
#[derive(Debug, Clone, Copy)]
pub struct Side<'a> {
    pub run: &'a Run,
    pub events: &'a [Event],
}

/// Walks `run` against `baseline` and reports the first event that differs.
/// `bytes` is left at 0; [`fit`] sets it.
pub fn compare(_run: Side<'_>, _baseline: Side<'_>) -> DivergeResult {
    todo!()
}

/// Cuts a reply to `max_bytes`: an event body that does not fit is stored
/// with `put_blob` and replaced by its `BlobRef`. Sets `bytes` to the size
/// of the reply.
pub fn fit(
    _result: DivergeResult,
    _max_bytes: u64,
    _put_blob: &mut dyn FnMut(&[u8]) -> ToolResult<String>,
) -> ToolResult<DivergeResult> {
    todo!()
}
