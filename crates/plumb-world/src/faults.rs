//! The faults a test's world declares (`spec/world.md`, "Faults"): which of
//! them a call meets, and the order held responses go out in.

use plumb_protocol::{
    timeline::{FaultKind, FaultRef},
    world::{Fault, FaultMatch},
};
use sha2::{Digest, Sha256};

use crate::glob;

/// How a fault ends a call before it reaches its receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The two sides cannot reach each other.
    Unreachable,
    /// The connection was reset.
    Dropped,
}

impl std::fmt::Display for Ending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Ending::Unreachable => "unreachable",
            Ending::Dropped => "connection reset",
        })
    }
}

/// What the declared faults do to one call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// Every fault applied, in list order.
    pub refs: Vec<FaultRef>,
    pub ending: Option<Ending>,
    /// How much later its response comes, in ms.
    pub latency_ms: u64,
    /// The index of the `reorder` that then holds its response.
    pub reorder: Option<usize>,
}

/// One test's faults, and how many calls each `drop` has dropped.
#[derive(Debug)]
pub struct Faults {
    list: Vec<Fault>,
    dropped: Vec<u64>,
}

impl Faults {
    pub fn new(list: Vec<Fault>) -> Self {
        Faults {
            dropped: vec![0; list.len()],
            list,
        }
    }

    /// The faults a call from `from` to `to` meets. Counts it against each
    /// `drop` that ends it.
    pub fn apply(&mut self, from: &str, to: &str, method: &str, url: &str) -> Applied {
        let meets = |m: &FaultMatch| {
            m.from.as_deref().map_or(true, |f| f == from)
                && m.method
                    .as_deref()
                    .map_or(true, |m| m.eq_ignore_ascii_case(method))
                && glob::matches(&m.url, url)
        };
        let mut applied = Applied::default();
        for (index, fault) in self.list.iter().enumerate() {
            let (kind, ending) = match fault {
                Fault::Partition { between: [a, b] }
                    if (a == from && b == to) || (b == from && a == to) =>
                {
                    (FaultKind::Partition, Some(Ending::Unreachable))
                }
                Fault::Drop { matches, times }
                    if meets(matches) && times.map_or(true, |t| self.dropped[index] < t) =>
                {
                    self.dropped[index] += 1;
                    (FaultKind::Drop, Some(Ending::Dropped))
                }
                Fault::Latency { matches, ms } if meets(matches) => {
                    applied.latency_ms = applied.latency_ms.saturating_add(*ms);
                    (FaultKind::Latency, None)
                }
                // One hold is enough to give it a place in an order.
                Fault::Reorder { matches, .. } if applied.reorder.is_none() && meets(matches) => {
                    applied.reorder = Some(index);
                    (FaultKind::Reorder, None)
                }
                _ => continue,
            };
            let fault = FaultRef {
                kind,
                index: index as u64,
            };
            if ending.is_some() {
                // It never got as far as an answer to hold.
                return Applied {
                    refs: vec![fault],
                    ending,
                    ..Applied::default()
                };
            }
            applied.refs.push(fault);
        }
        applied
    }

    /// How many responses the `reorder` at `index` holds at once.
    pub fn window(&self, index: usize) -> usize {
        match self.list.get(index) {
            Some(Fault::Reorder { window, .. }) => usize::try_from(*window).unwrap_or(usize::MAX),
            _ => 1,
        }
        .max(1)
    }
}

/// Where a held response falls among those held with it: an order drawn
/// from the seed and from what each call asked, so it does not depend on
/// which of them happened to come first. `round` tells apart the batches one
/// `reorder` holds.
pub fn draw(seed: u32, index: usize, round: u64, call: &str) -> [u8; 32] {
    Sha256::digest(format!("plumb.reorder.v1\n{seed}\n{index}\n{round}\n{call}").as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn faults(list: serde_json::Value) -> Faults {
        Faults::new(serde_json::from_value(list).unwrap())
    }

    fn quote(f: &mut Faults, from: &str) -> Applied {
        f.apply(from, "pricing", "POST", "http://pricing/quote")
    }

    #[test]
    fn a_partition_ends_calls_both_ways_and_no_others() {
        let mut f = faults(json!([{"kind": "partition", "between": ["cart", "pricing"]}]));
        let ended = quote(&mut f, "cart");
        assert_eq!(ended.ending, Some(Ending::Unreachable));
        assert_eq!(ended.refs.len(), 1);
        let back = f.apply("pricing", "cart", "GET", "http://cart/");
        assert_eq!(back.ending, Some(Ending::Unreachable));
        assert_eq!(quote(&mut f, "mail"), Applied::default());
    }

    #[test]
    fn a_drop_counts_the_calls_it_drops() {
        let mut f = faults(json!([
            {"kind": "drop", "times": 2, "match": {"method": "post", "url": "http://pricing/*"}}
        ]));
        let other = f.apply("cart", "pricing", "GET", "http://pricing/quote");
        assert_eq!(other, Applied::default(), "another method");
        assert_eq!(quote(&mut f, "cart").ending, Some(Ending::Dropped));
        assert_eq!(quote(&mut f, "cart").ending, Some(Ending::Dropped));
        assert_eq!(quote(&mut f, "cart"), Applied::default());
    }

    #[test]
    fn delays_add_up_and_an_ending_leaves_no_other_fault() {
        let any = json!({"url": "*"});
        let list = json!([
            {"kind": "latency", "ms": 100, "match": any},
            {"kind": "reorder", "window": 2, "match": any},
            {"kind": "latency", "ms": 50, "match": {"url": "*", "from": "cart"}},
            {"kind": "drop", "match": {"url": "*", "from": "web"}},
        ]);
        let mut f = faults(list);
        let slow = quote(&mut f, "cart");
        assert_eq!((slow.latency_ms, slow.reorder), (150, Some(1)));
        let indexes: Vec<u64> = slow.refs.iter().map(|r| r.index).collect();
        assert_eq!(indexes, [0, 1, 2]);
        let dropped = quote(&mut f, "web");
        assert_eq!((dropped.latency_ms, dropped.reorder), (0, None));
        assert_eq!(dropped.refs[0].index, 3);
        assert_eq!(f.window(1), 2);
    }

    #[test]
    fn an_order_follows_the_seed_and_the_calls_alone() {
        let order = |seed: u32, calls: [&str; 3]| {
            let mut calls = calls.to_vec();
            calls.sort_by_key(|c| draw(seed, 0, 0, c));
            calls.join("")
        };
        assert_eq!(order(1, ["a", "b", "c"]), order(1, ["c", "a", "b"]));
        let orders: std::collections::BTreeSet<String> =
            (0..20).map(|seed| order(seed, ["a", "b", "c"])).collect();
        assert!(orders.len() > 2, "{orders:?}");
    }
}
