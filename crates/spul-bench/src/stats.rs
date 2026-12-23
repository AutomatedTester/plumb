//! What a list of samples comes to.

use spul_protocol::performance::Spread;

/// The quantile `p` of sorted samples: at rank `(n - 1) * p`, interpolated
/// between the samples around it (spec/performance.md, "Results").
fn quantile(sorted: &[f64], p: f64) -> f64 {
    let rank = (sorted.len() - 1) as f64 * p;
    let (low, high) = (sorted[rank.floor() as usize], sorted[rank.ceil() as usize]);
    low + (high - low) * rank.fract()
}

/// The median and the middle half of `samples`, of which there is at least
/// one.
pub fn summary(samples: &[f64]) -> (f64, Spread) {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let spread = Spread {
        p25: quantile(&sorted, 0.25),
        p75: quantile(&sorted, 0.75),
    };
    (quantile(&sorted, 0.5), spread)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_median_and_the_middle_half_are_interpolated() {
        let (median, spread) = summary(&[4.0, 1.0, 3.0, 2.0]);
        assert_eq!(median, 2.5);
        assert_eq!((spread.p25, spread.p75), (1.75, 3.25));
    }

    #[test]
    fn one_sample_is_its_own_spread() {
        let (median, spread) = summary(&[7.0]);
        assert_eq!((median, spread.p25, spread.p75), (7.0, 7.0, 7.0));
    }
}
