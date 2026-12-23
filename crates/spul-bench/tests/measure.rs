//! Measuring a built `spul`, as CI and people do.

use std::path::{Path, PathBuf};

use spul_bench::{machine, measure::Samples, result, spul::Spul, Run};
use spul_protocol::{
    performance::{Budget, BudgetResult, Unit},
    validate::{errors, Schema},
};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// The binary SPUL_BIN names; none, and the test is skipped, when nothing
/// does. CI always names one.
fn spul(browser: Option<String>) -> Option<Spul> {
    match std::env::var_os("SPUL_BIN") {
        Some(binary) => Some(Spul {
            binary: binary.into(),
            browser,
        }),
        None => {
            assert!(
                std::env::var_os("SPUL_REQUIRE_BROWSER").is_none(),
                "SPUL_BIN is not set"
            );
            eprintln!("skipped: SPUL_BIN names no spul to measure");
            None
        }
    }
}

fn budget(id: &str) -> Budget {
    let (config, _) = spul_bench::read(&repo()).unwrap();
    config.budgets[id].clone()
}

fn of(id: &str, samples: &Samples) -> Result<BudgetResult, String> {
    let run = Run {
        commit: "ab".repeat(20),
        measured_at: "2026-12-24T03:00:00Z".into(),
        machine: machine::here().unwrap(),
    };
    result(id, &budget(id), samples, &run)
}

/// Takes three samples of budget `id` and gives its result, which has to be
/// one the spec allows.
async fn measured(id: &str, spul: &Spul) -> BudgetResult {
    let (_, measures) = spul_bench::read(&repo()).unwrap();
    let samples = measures[id]
        .take(spul, &repo(), budget(id).unit, 3)
        .await
        .unwrap();
    let result = of(id, &samples).unwrap();
    let problems = errors(
        Schema::Performance,
        "Result",
        &serde_json::to_value(&result).unwrap(),
    );
    assert!(problems.is_empty(), "{problems:?}");
    result
}

#[tokio::test]
async fn an_edit_in_a_sample_project_is_timed_to_its_result() {
    let Some(spul) = spul(None) else { return };
    let result = measured("edit-to-npm-result", &spul).await;
    assert_eq!((result.unit, result.samples), (Unit::Ms, 3));
    assert!(result.value > 0.0);
}

#[tokio::test]
async fn a_tap_makes_the_same_round_trips_every_time() {
    if std::env::var_os("SPUL_REQUIRE_BROWSER").is_none()
        && std::env::var_os("SPUL_CHROMEDRIVER").is_none()
    {
        eprintln!("skipped: SPUL_CHROMEDRIVER names no chromedriver");
        return;
    }
    let browser = std::env::var("SPUL_BROWSER").unwrap_or_else(|_| "chrome".into());
    let Some(spul) = spul(Some(browser.clone())) else {
        return;
    };
    let result = measured("tap-round-trips", &spul).await;
    assert!(result.value >= 1.0, "{result:?}");
    assert_eq!(result.on(), Some(browser.as_str()));
}

#[test]
fn an_exact_number_that_varies_is_an_error() {
    let samples = |values: &[f64]| Samples {
        values: values.to_vec(),
        platform: None,
    };
    assert!(of("web-probe-size", &samples(&[7.0, 7.0])).is_ok());
    let error = of("web-probe-size", &samples(&[7.0, 8.0])).unwrap_err();
    assert!(error.contains("differed"), "{error}");
}

#[test]
fn a_budget_nothing_measures_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let measures = dir.path().join(spul_bench::measure::MEASURES);
    std::fs::create_dir_all(measures.parent().unwrap()).unwrap();
    std::fs::write(measures, "[other]\nkind = \"tap\"\n").unwrap();
    std::fs::write(
        dir.path().join("budgets.toml"),
        "[budgets.mine]\nmeasures = \"It\"\nunit = \"count\"\ngate = \"exact\"\n",
    )
    .unwrap();
    let error = spul_bench::read(dir.path()).unwrap_err();
    assert!(
        error.contains("budgets.mine") && error.contains("other has no budget"),
        "{error}"
    );
}
