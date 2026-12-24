//! `spul-bench nightly`: judges what a night's measuring on trunk found
//! against the limits.

use std::{collections::BTreeMap, path::PathBuf};

use spul_protocol::performance::{BudgetResult, BudgetsConfig};

use crate::{
    checkout,
    report::{self, Row},
    verdict,
};

#[derive(clap::Args)]
pub struct Args {
    /// The files `spul-bench measure --out` and `spul-bench ci-job --out`
    /// wrote. A budget that none of them has a result for could not be
    /// measured.
    #[arg(required = true)]
    results: Vec<PathBuf>,
    /// The checkout whose budgets to judge by.
    #[arg(long, default_value = ".")]
    repo: PathBuf,
    /// Also add the report to this file, as a Markdown table.
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,
}

pub fn run(args: Args) -> Result<u8, String> {
    let (config, _) = crate::read(&checkout::dir(&args.repo)?)?;
    let mut results = Vec::new();
    for path in &args.results {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        for line in text.lines() {
            let result: BudgetResult = serde_json::from_str(line)
                .map_err(|e| format!("{} has a line that is no result: {e}", path.display()))?;
            results.push(result);
        }
    }
    let rows = judge(&config, &results)?;
    report::give(
        "Speed on trunk against the limits",
        &rows,
        args.report.as_deref(),
    )
}

/// A row for each place each budget is measured in.
fn judge(config: &BudgetsConfig, results: &[BudgetResult]) -> Result<Vec<Row>, String> {
    let mut by_place = BTreeMap::new();
    for result in results {
        let label = report::label(&result.budget, result.on());
        if by_place.insert(label.clone(), result).is_some() {
            return Err(format!("two results for {label}"));
        }
    }
    let mut rows = Vec::new();
    for (id, budget) in &config.budgets {
        for place in crate::places(budget, None, false) {
            let place = place.as_deref();
            rows.push(match by_place.remove(&report::label(id, place)) {
                Some(result) => verdict::against_limit(budget, result),
                None => {
                    let why = "No result: the job that measures it says why.";
                    Row::tool_error(id, place, budget, why)
                }
            });
        }
    }
    match by_place.keys().next() {
        Some(label) => Err(format!(
            "a result for {label}, which budgets.toml does not have"
        )),
        None => Ok(rows),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::verdict::Answer;

    fn config(text: &str) -> BudgetsConfig {
        toml::from_str(text).unwrap()
    }

    fn result(budget: &str, value: f64, off: f64) -> BudgetResult {
        serde_json::from_value(json!({
            "budget": budget, "value": value, "unit": "ms", "samples": 16,
            "spread": {"p25": value - off, "p75": value + off},
            "commit": "ab".repeat(20), "measured_at": "2026-12-24T03:00:00Z",
            "machine": {
                "runner": "github-hosted", "processor": "a", "cores": 4,
                "memory_bytes": 1, "os": "Ubuntu", "arch": "x86_64",
            },
        }))
        .unwrap()
    }

    const ONE: &str =
        "[budgets.a]\nmeasures = \"A\"\nunit = \"ms\"\ngate = \"nightly\"\nlimit = 100\n";

    fn answer(value: f64, off: f64) -> Answer {
        judge(&config(ONE), &[result("a", value, off)]).unwrap()[0].answer
    }

    #[test]
    fn a_number_is_judged_by_its_limit_and_noise_near_it_is_unclear() {
        assert_eq!(answer(90.0, 5.0), Answer::Pass);
        assert_eq!(answer(100.0, 0.0), Answer::Pass);
        assert_eq!(answer(110.0, 5.0), Answer::Fail);
        assert_eq!(answer(99.0, 5.0), Answer::Unclear);
        assert_eq!(answer(101.0, 5.0), Answer::Unclear);
    }

    #[test]
    fn a_budget_with_no_result_is_a_tool_error() {
        let rows = judge(&config(ONE), &[]).unwrap();
        assert_eq!(rows[0].answer, Answer::ToolError);
    }

    #[test]
    fn a_result_nobody_asked_for_and_a_second_one_are_refused() {
        let strange = judge(&config(ONE), &[result("b", 1.0, 0.0)]).unwrap_err();
        assert!(strange.contains("b, which budgets.toml"), "{strange}");
        let twice = [result("a", 1.0, 0.0), result("a", 2.0, 0.0)];
        assert!(judge(&config(ONE), &twice)
            .unwrap_err()
            .contains("two results"));
    }
}
