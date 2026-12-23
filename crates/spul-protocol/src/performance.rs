//! Spul's own speed budgets and the numbers measured against them, mirroring
//! `spec/performance.schema.json`. See `spec/performance.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::protocol::{Platform, PlatformName};

/// The whole of `budgets.toml`: each budget by id.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetsConfig {
    pub budgets: BTreeMap<String, Budget>,
}

impl BudgetsConfig {
    /// What is wrong with the file that its schema cannot say, a line each.
    /// Whatever reads the file refuses it when there is any.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (id, budget) in &self.budgets {
            let Some(Limit::ByPlace(limits)) = &budget.limit else {
                continue;
            };
            let on = budget.on.as_deref().unwrap_or_default();
            for place in limits.keys().filter(|place| !on.contains(place)) {
                problems.push(format!(
                    "budgets.{id}: limit names {place}, which is not in on"
                ));
            }
        }
        problems
    }
}

/// One number Spul keeps to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    /// What the number is, for a person.
    pub measures: String,
    /// The sample project it is measured on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<String>,
    /// The places it is measured: a browser, or a platform other than the
    /// web. Absent when no app runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Vec<String>>,
    pub unit: Unit,
    pub gate: Gate,
    /// Absent until a first measurement sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Limit>,
    /// How far above its base a compared number may be, as a share of it. One
    /// that blocks has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<f64>,
    /// Whether a miss fails CI; true when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<bool>,
}

impl Budget {
    /// The most the number may be when measured on `place`, or with no app
    /// for `None`. `None` when no limit is set there, or it is not measured
    /// there.
    pub fn limit_on(&self, place: Option<&str>) -> Option<f64> {
        let measured = match (&self.on, place) {
            (Some(on), Some(place)) => on.iter().any(|p| p == place),
            (on, place) => on.is_none() && place.is_none(),
        };
        if !measured {
            return None;
        }
        match self.limit.as_ref()? {
            Limit::Everywhere(limit) => Some(*limit),
            Limit::ByPlace(limits) => limits.get(place?).copied(),
        }
    }

    /// Whether a miss fails CI, rather than only being reported.
    pub fn blocks(&self) -> bool {
        self.blocks.unwrap_or(true)
    }
}

/// What a number counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Ms,
    Bytes,
    Count,
}

impl Unit {
    pub const ALL: [Unit; 3] = [Unit::Ms, Unit::Bytes, Unit::Count];
}

/// How a budget is judged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gate {
    /// A pull request fails when its number is over the limit.
    Exact,
    /// A pull request fails when its number is above its base's, measured on
    /// the same machine, by more than the margin.
    Compared,
    /// Only the nightly run judges it.
    Nightly,
}

impl Gate {
    pub const ALL: [Gate; 3] = [Gate::Exact, Gate::Compared, Gate::Nightly];
}

/// The most a number may be, itself included.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Limit {
    /// The same wherever it is measured.
    Everywhere(f64),
    /// One for each place in the budget's `on`.
    ByPlace(BTreeMap<String, f64>),
}

/// One number, measured: `Result` in the schema.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetResult {
    /// The budget's id.
    pub budget: String,
    /// The median of the samples.
    pub value: f64,
    pub unit: Unit,
    /// How many samples were taken.
    pub samples: u32,
    pub spread: Spread,
    /// The full name of the commit that was measured.
    pub commit: String,
    /// When the run that measured it started, in RFC 3339.
    pub measured_at: String,
    pub machine: Machine,
    /// Where the app under test ran; absent when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
}

impl BudgetResult {
    /// The place it was measured, as its budget's `on` names it.
    pub fn on(&self) -> Option<&str> {
        let platform = self.platform.as_ref()?;
        match platform.name {
            PlatformName::Web => platform.browser.as_deref(),
            PlatformName::Android => Some("android"),
            PlatformName::Ios => Some("ios"),
        }
    }
}

/// The middle half of the samples, in the result's unit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spread {
    pub p25: f64,
    pub p75: f64,
}

/// The machine that measured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    /// Whose it is, such as `github-hosted`. Never a person's or a host's
    /// name, because results are published.
    pub runner: String,
    /// The processor's model, as the system names it.
    pub processor: String,
    /// The logical processors Spul can use.
    pub cores: u32,
    pub memory_bytes: u64,
    /// The operating system, with its version.
    pub os: String,
    pub arch: Arch,
}

/// A processor's architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Arch {
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "aarch64")]
    Aarch64,
}
