//! Judging a number against its limit or its base, by the rules in
//! spec/performance.md, "Judging".

use serde::Serialize;
use spul_protocol::performance::{Budget, BudgetResult, Gate};

use crate::{report::Row, stats};

/// What judging a number came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Pass,
    Fail,
    /// The samples are too noisy to say. Neither a pass nor a fail.
    Unclear,
    /// Measured, with nothing to judge it by yet.
    NotJudged,
    /// It could not be measured.
    ToolError,
}

/// How sure an answer about two sets of samples has to be: the chance that
/// noise alone puts the change past one end of its range. An unclear answer is
/// asked for again with more samples, up to three times in all, so for a change
/// right at the margin the chance is about twice this.
const DOUBT: f64 = 0.01;

/// How many times its base a number is.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Change {
    pub ratio: f64,
    /// The range the ratio is in, when there are samples enough to say.
    pub range: Option<(f64, f64)>,
}

/// The change from `base` to `ours`, whose samples were taken in pairs, one
/// of each at a time where that can be. A machine that slows down then slows
/// both of a pair, so each pair is compared with itself, and one that something interrupted counts
/// for no more than any other: this is the Hodges-Lehmann estimate over the
/// pairs' ratios, with the range that Wilcoxon's signed-rank test gives it.
pub fn change(ours: &[f64], base: &[f64]) -> Option<Change> {
    let logs: Vec<f64> = ours
        .iter()
        .zip(base)
        .filter(|(o, b)| **o > 0.0 && **b > 0.0)
        .map(|(o, b)| (o / b).ln())
        .collect();
    if logs.is_empty() {
        return None;
    }
    let mut means = Vec::new();
    for (i, a) in logs.iter().enumerate() {
        means.extend(logs[i..].iter().map(|b| (a + b) / 2.0));
    }
    means.sort_by(f64::total_cmp);
    let range = cut(logs.len()).map(|k| (means[k].exp(), means[means.len() - 1 - k].exp()));
    Some(Change {
        ratio: stats::summary(&means).0.exp(),
        range,
    })
}

/// How many of the smallest means of `n` pairs lie outside the range, and as
/// many of the largest; `None` when even the whole range leaves more than
/// `DOUBT`. A sum of ranks at most k has the chance that counting the sets of
/// the ranks 1 to n with such a sum gives.
fn cut(n: usize) -> Option<usize> {
    let most = n * (n + 1) / 2;
    let mut chance = vec![0.0; most + 1];
    chance[0] = 1.0;
    for rank in 1..=n {
        for sum in (0..=most).rev() {
            let with = if sum >= rank { chance[sum - rank] } else { 0.0 };
            chance[sum] = (chance[sum] + with) / 2.0;
        }
    }
    let mut below = 0.0;
    let outside = chance
        .iter()
        .take_while(|c| {
            below += **c;
            below <= DOUBT
        })
        .count();
    outside.checked_sub(1)
}

/// Whether a change stays within `margin`.
pub fn compared(change: Change, margin: f64) -> Answer {
    match change.range {
        Some((low, _)) if low > 1.0 + margin => Answer::Fail,
        Some((_, high)) if high <= 1.0 + margin => Answer::Pass,
        _ => Answer::Unclear,
    }
}

/// Judges a result against its budget's limit.
pub fn against_limit(budget: &Budget, result: &BudgetResult) -> Row {
    let limit = budget.limit_on(result.on());
    let answer = match limit {
        None => Answer::NotJudged,
        Some(limit) => {
            // The usual range for a median, from the middle half of its
            // samples. An exact number's samples are all the same.
            let doubt = match budget.gate {
                Gate::Exact => 0.0,
                Gate::Compared | Gate::Nightly => {
                    let half = result.spread.p75 - result.spread.p25;
                    1.57 * half / f64::from(result.samples).sqrt()
                }
            };
            if result.value - doubt > limit {
                Answer::Fail
            } else if result.value + doubt <= limit {
                Answer::Pass
            } else {
                Answer::Unclear
            }
        }
    };
    let mut row = Row::new(&result.budget, result.on(), budget, answer);
    row.number = row.show(result.value);
    row.against = match limit {
        Some(limit) => format!("limit {}", row.show(limit)),
        None => "no limit yet".to_owned(),
    };
    if budget.gate == Gate::Exact && limit.is_some_and(|limit| result.value < limit) {
        row.note = format!(
            "Lower its limit in budgets.toml to {}, so that the gain is kept.",
            result.value
        );
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n` samples about `middle`, up to 8% off it in no order, one in ten
    /// of them half as long again.
    fn noisy(middle: f64, n: usize, seed: usize) -> Vec<f64> {
        (0..n)
            .map(|i| {
                let turn = (i * 7919 + seed * 104_729) % 97;
                let off = turn as f64 / 96.0 * 0.16 - 0.08;
                let hit = if turn % 10 == 3 { 1.5 } else { 1.0 };
                middle * (1.0 + off) * hit
            })
            .collect()
    }

    fn judged(ours: &[f64], base: &[f64], margin: f64) -> Answer {
        compared(change(ours, base).unwrap(), margin)
    }

    #[test]
    fn the_same_number_measured_twice_is_no_slowdown() {
        for seed in 0..50 {
            let (ours, base) = (noisy(80.0, 24, seed), noisy(80.0, 24, seed + 50));
            assert_ne!(judged(&ours, &base, 0.1), Answer::Fail, "{seed}");
        }
    }

    #[test]
    fn a_number_well_past_the_margin_is_a_slowdown() {
        for seed in 0..50 {
            let (ours, base) = (noisy(104.0, 24, seed), noisy(80.0, 24, seed + 50));
            assert_eq!(judged(&ours, &base, 0.1), Answer::Fail, "{seed}");
        }
    }

    #[test]
    fn a_machine_that_slows_down_halfway_slows_both() {
        let base: Vec<f64> = (0..20).map(|i| if i < 10 { 80.0 } else { 160.0 }).collect();
        let ours: Vec<f64> = base.iter().map(|b| b * 1.02).collect();
        let change = change(&ours, &base).unwrap();
        assert!((change.ratio - 1.02).abs() < 1e-9, "{change:?}");
        assert_eq!(compared(change, 0.1), Answer::Pass);
    }

    #[test]
    fn too_few_or_too_noisy_samples_are_unclear() {
        assert_eq!(judged(&[200.0; 6], &[80.0; 6], 0.1), Answer::Unclear);
        assert_eq!(judged(&[200.0; 7], &[80.0; 7], 0.1), Answer::Fail);
        let wild: Vec<f64> = (0..12)
            .map(|i| if i % 2 == 0 { 40.0 } else { 160.0 })
            .collect();
        assert_eq!(judged(&wild, &[80.0; 12], 0.1), Answer::Unclear);
        assert_eq!(change(&[], &[]), None);
    }

    #[test]
    fn the_range_is_the_signed_rank_tests() {
        // From tables of the test: the critical value for 1% one-sided is 0
        // at 7 pairs, 5 at 10 and 43 at 20.
        assert_eq!(cut(6), None);
        assert_eq!([cut(7), cut(10), cut(20)], [Some(0), Some(5), Some(43)]);
    }
}
