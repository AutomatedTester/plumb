//! Measures how fast Spul is, for the budgets in `budgets.toml`
//! (spec/performance.md). It drives a built `spul` as any client does, so it
//! can measure one built from another commit.

pub mod machine;
pub mod measure;
pub mod samples;
pub mod spul;
pub mod stats;

use std::{collections::BTreeMap, path::Path};

use measure::{Measure, Samples};
use spul_protocol::performance::{Budget, BudgetResult, BudgetsConfig, Gate, Machine};

/// Which commit was measured, when and on what: the same for every result of
/// a run.
#[derive(Debug, Clone)]
pub struct Run {
    pub commit: String,
    pub measured_at: String,
    pub machine: Machine,
}

/// Reads `budgets.toml` and `measures.toml`, refusing any that has a budget
/// nothing measures or a measurement for no budget.
pub fn read(repo: &Path) -> Result<(BudgetsConfig, BTreeMap<String, Measure>), String> {
    let text = std::fs::read_to_string(repo.join("budgets.toml"))
        .map_err(|e| format!("cannot read budgets.toml: {e}"))?;
    let config: BudgetsConfig = toml::from_str(&text).map_err(|e| format!("budgets.toml: {e}"))?;
    let measures = measure::read(repo)?;
    let mut problems = config.problems();
    for id in config
        .budgets
        .keys()
        .filter(|id| !measures.contains_key(*id))
    {
        problems.push(format!(
            "budgets.{id}: {} does not say how to measure it",
            measure::MEASURES
        ));
    }
    for id in measures
        .keys()
        .filter(|id| !config.budgets.contains_key(*id))
    {
        problems.push(format!("{}: {id} has no budget", measure::MEASURES));
    }
    if problems.is_empty() {
        Ok((config, measures))
    } else {
        Err(problems.join("\n"))
    }
}

/// The result `samples` of `budget` come to. An exact number whose samples
/// differ is an error of the measurement.
pub fn result(
    id: &str,
    budget: &Budget,
    samples: &Samples,
    run: &Run,
) -> Result<BudgetResult, String> {
    let values = &samples.values;
    if values.is_empty() {
        return Err("no samples were taken".to_owned());
    }
    if budget.gate == Gate::Exact && values.iter().any(|v| *v != values[0]) {
        return Err(format!(
            "an exact number differed from sample to sample: {values:?}"
        ));
    }
    let result_on = samples.platform.is_some();
    if result_on != budget.on.is_some() {
        return Err("on in budgets.toml and where it was measured differ".to_owned());
    }
    let (value, spread) = stats::summary(values);
    Ok(BudgetResult {
        budget: id.to_owned(),
        value,
        unit: budget.unit,
        samples: values.len() as u32,
        spread,
        commit: run.commit.clone(),
        measured_at: run.measured_at.clone(),
        machine: run.machine.clone(),
        platform: samples.platform.clone(),
    })
}
