//! Following a difference's trace: which of its events differ between the
//! two runs, which of them the report starts from, and which are behind it
//! (`spec/diverge.md`, "Following the cause").

use std::collections::BTreeSet;

use plumb_protocol::{
    protocol::DivergenceKind,
    timeline::{Event, Stream},
};
use serde_json::Value;

use crate::Key;

/// The most causes a reply lists.
pub(crate) const MAX_CAUSES: usize = 32;

/// The service an event happened in, when it happened in one.
pub(crate) fn service(e: &Event) -> Option<&str> {
    e.origin.as_ref()?.process.strip_prefix("service:")
}

pub(crate) fn trace(e: &Event) -> Option<&str> {
    e.origin.as_ref()?.trace_id.as_deref()
}

/// One run's events that take part, with what each compares by.
pub(crate) struct Compared<'a> {
    pub events: &'a [&'a Event],
    pub keys: &'a [Key],
    pub texts: &'a [String],
    /// Tree events that are not compared.
    pub skipped: &'a dyn Fn(&Event) -> bool,
}

impl<'a> Compared<'a> {
    /// The run's traces, in the order their first events come.
    fn traces(&self) -> Vec<&'a str> {
        let mut seen = BTreeSet::new();
        let ids = self.events.iter().filter_map(|e| trace(e));
        ids.filter(|id| seen.insert(*id)).collect()
    }

    /// The compared events of `trace`, as positions in `events`.
    fn of_trace(&self, id: Option<&str>) -> Vec<usize> {
        let Some(id) = id else { return vec![] };
        (0..self.events.len())
            .filter(|&i| trace(self.events[i]) == Some(id) && !(self.skipped)(self.events[i]))
            .collect()
    }
}

/// An event that differs, by its position in this run's events, the
/// baseline's, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Differing {
    pub run: Option<usize>,
    pub baseline: Option<usize>,
}

impl Differing {
    pub fn kind(self) -> DivergenceKind {
        match (self.run, self.baseline) {
            (Some(_), Some(_)) => DivergenceKind::Changed,
            (Some(_), None) => DivergenceKind::Extra,
            _ => DivergenceKind::Missing,
        }
    }
}

/// What an event is about: two events that differ but share it are one
/// change. `closely` tells apart what `!closely` only groups by kind.
fn subject(key: &Key, closely: bool) -> String {
    let (stream, process, body) = key;
    let field = |name: &str| body.get(name).and_then(Value::as_str).unwrap_or_default();
    let mut parts = vec![
        format!("{stream:?}"),
        process.clone().unwrap_or_default(),
        field("kind").to_string(),
    ];
    match stream {
        Stream::Network => {
            // A request pairs with a request, and its end with an end,
            // whether that was a response or a failure.
            parts.push((field("phase") == "request").to_string());
            if closely {
                parts.push(field("method").into());
                parts.push(field("url").into());
            }
        }
        Stream::Service => {
            let ended = matches!(field("phase"), "finished" | "failed");
            let phase = if ended { "ended" } else { field("phase") };
            parts.push(phase.into());
            if closely {
                for name in ["method", "path", "database", "statement", "queue", "job"] {
                    parts.push(field(name).into());
                }
            }
        }
        _ => {}
    }
    parts.join("\n")
}

/// The report's event and the ones behind it.
pub(crate) struct Followed {
    pub lead: Differing,
    /// From the nearest cause to the deepest.
    pub causes: Vec<Differing>,
}

/// Follows the trace of `found`, the first difference, when it happened in
/// a service. `None` when there is no trace to follow, or nothing the test
/// saw differs in it: the first difference is then reported itself.
pub(crate) fn follow(a: &Compared, b: &Compared, found: Differing) -> Option<Followed> {
    let (side, at) = match (found.run, found.baseline) {
        (Some(i), _) => (a, i),
        (None, Some(j)) => (b, j),
        (None, None) => return None,
    };
    let event = side.events[at];
    service(event)?;
    let id = trace(event)?;
    // All before the first difference matched, so the trace is at the same
    // place in both runs.
    let place = side.traces().iter().position(|t| *t == id)?;
    let (ta, tb) = (
        a.of_trace(a.traces().get(place).copied()),
        b.of_trace(b.traces().get(place).copied()),
    );

    // Each event's pair in the other run, in three rounds.
    let mut pair_a: Vec<Option<usize>> = vec![None; ta.len()];
    let mut pair_b: Vec<Option<usize>> = vec![None; tb.len()];
    let mut equal = vec![false; ta.len()];
    let mut round = |pa: &[String], pb: &[String], same: bool| {
        for i in 0..ta.len() {
            if pair_a[i].is_some() {
                continue;
            }
            if let Some(j) = (0..tb.len()).find(|&j| pair_b[j].is_none() && pa[i] == pb[j]) {
                pair_a[i] = Some(j);
                pair_b[j] = Some(i);
                equal[i] = same;
            }
        }
    };
    let texts = |c: &Compared, t: &[usize]| t.iter().map(|&i| c.texts[i].clone()).collect();
    let subjects = |c: &Compared, t: &[usize], closely| -> Vec<String> {
        t.iter().map(|&i| subject(&c.keys[i], closely)).collect()
    };
    let (xa, xb): (Vec<String>, Vec<String>) = (texts(a, &ta), texts(b, &tb));
    round(&xa, &xb, true);
    for closely in [true, false] {
        round(
            &subjects(a, &ta, closely),
            &subjects(b, &tb, closely),
            false,
        );
    }

    // In this run's order; what only the baseline has comes just after the
    // nearest event before it that has a pair.
    let mut differing: Vec<((usize, usize), Differing)> = vec![];
    for (i, pair) in pair_a.iter().enumerate() {
        if !equal[i] {
            let d = Differing {
                run: Some(ta[i]),
                baseline: pair.map(|j| tb[j]),
            };
            differing.push(((i + 1, 0), d));
        }
    }
    let mut after = 0;
    for (j, pair) in pair_b.iter().enumerate() {
        match pair {
            Some(i) => after = i + 1,
            None => {
                let d = Differing {
                    run: None,
                    baseline: Some(tb[j]),
                };
                differing.push(((after, j + 1), d));
            }
        }
    }
    differing.sort_by_key(|(place, _)| *place);
    let differing: Vec<Differing> = differing.into_iter().map(|(_, d)| d).collect();

    let event = |d: &Differing| match (d.run, d.baseline) {
        (Some(i), _) => a.events[i],
        (None, j) => b.events[j.unwrap_or_default()],
    };
    let lead = differing
        .iter()
        .position(|d| event(d).stream == Stream::Tree)
        .or_else(|| differing.iter().position(|d| service(event(d)).is_none()))?;
    let mut causes: Vec<Differing> = differing[..lead].iter().rev().copied().collect();
    if causes.len() > MAX_CAUSES {
        let half = MAX_CAUSES / 2;
        causes.drain(half..causes.len() - half);
    }
    Some(Followed {
        lead: differing[lead],
        causes,
    })
}
