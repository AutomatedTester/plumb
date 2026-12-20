#![allow(dead_code)]

use std::sync::atomic::{AtomicU64, Ordering};

use plumb_timeline::{Clock, RunOptions, Store};

/// A run clock that moves forward by a fixed step on every reading.
pub struct StepClock {
    next: AtomicU64,
    step: u64,
}

impl StepClock {
    pub fn new(step: u64) -> Self {
        Self {
            next: AtomicU64::new(0),
            step,
        }
    }
}

impl Clock for StepClock {
    fn now(&self) -> u64 {
        self.next.fetch_add(self.step, Ordering::SeqCst)
    }
}

/// Options for a run on a deterministic clock that ticks 1,000 ns per event.
pub fn stepped() -> RunOptions {
    RunOptions {
        started_at: "2026-12-19T23:00:00Z".into(),
        clock: Some(Box::new(StepClock::new(1_000))),
        ..RunOptions::default()
    }
}

pub fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = Store::open(dir.path().join("timeline")).expect("open store");
    (dir, store)
}
