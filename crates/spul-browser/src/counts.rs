//! What this process has asked of browsers since it started. Whoever wants
//! to know what one piece of work asked reads them before and after it.

use std::sync::atomic::{AtomicU64, Ordering};

static ROUND_TRIPS: AtomicU64 = AtomicU64::new(0);
static STARTS: AtomicU64 = AtomicU64::new(0);

/// Commands sent to a browser over BiDi whose answer Spul asked for. Those of
/// a client that speaks classic WebDriver through Spul are not among them.
pub fn round_trips() -> u64 {
    ROUND_TRIPS.load(Ordering::Relaxed)
}

/// Browsers started, each with its driver where it has one.
pub fn browser_starts() -> u64 {
    STARTS.load(Ordering::Relaxed)
}

pub(crate) fn sent() {
    ROUND_TRIPS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn started() {
    STARTS.fetch_add(1, Ordering::Relaxed);
}
