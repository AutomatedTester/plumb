//! What the nightly run is told, from the outside: a CI run's slowest job
//! becomes a result, and results are judged against the limits.

use std::{
    path::Path,
    process::{Command, Output},
};

use serde_json::{json, Value};
use spul_protocol::validate::{errors, Schema};

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A checkout with one budget, ten minutes for a CI job, that blocks.
fn checkout() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("budgets.toml"),
        "[budgets.job]\nmeasures = \"A\"\nunit = \"ms\"\ngate = \"nightly\"\nlimit = 600000\n",
    );
    write(
        &dir.path().join("crates/spul-bench/measures.toml"),
        "[job]\nkind = \"ci\"\n",
    );
    dir
}

fn bench(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_spul-bench"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

/// The result of a run whose slowest Linux job took until `completed`, and
/// the nightly's exit code and report for it.
fn night(completed: &str) -> (Value, Option<i32>, String) {
    let repo = checkout();
    let dir = repo.path();
    let job = |name: &str, label: &str, completed: &str| {
        json!({
            "name": name, "conclusion": "success", "head_sha": "cd".repeat(20),
            "started_at": "2026-12-23T22:00:00Z", "completed_at": completed,
            "runner_name": format!("runner of {name}"), "labels": [label],
        })
    };
    let jobs = json!({"total_count": 3, "jobs": [
        job("quick", "ubuntu-latest", "2026-12-23T22:01:00Z"),
        job("slow", "ubuntu-latest", completed),
        job("mac", "macos-latest", "2026-12-23T23:00:00Z"),
    ]});
    write(&dir.join("jobs.json"), &jobs.to_string());
    for (file, text) in [
        ("runner-name", "runner of slow\n"),
        ("runner-environment", "github-hosted\n"),
        ("cpuinfo", "model name\t: A processor\n"),
        ("meminfo", "MemTotal: 16379472 kB\n"),
        ("os-release", "PRETTY_NAME=\"Ubuntu 24.04.3 LTS\"\n"),
        ("cores", "4\n"),
        ("arch", "x86_64\n"),
    ] {
        write(&dir.join("artifacts/slow-logs/machine").join(file), text);
    }
    let args = ["--jobs", "jobs.json", "--artifacts", "artifacts"];
    let read = bench(
        dir,
        &[
            &["ci-job"],
            &args[..],
            &["--at", "2026-12-24T02:23:00Z", "--out", "found.jsonl"],
        ]
        .concat(),
    );
    assert!(read.status.success(), "{read:?}");
    let found = std::fs::read_to_string(dir.join("found.jsonl")).unwrap();
    let judged = bench(dir, &["nightly", "found.jsonl", "--report", "report.md"]);
    (
        serde_json::from_str(&found).unwrap(),
        judged.status.code(),
        std::fs::read_to_string(dir.join("report.md")).unwrap(),
    )
}

#[test]
fn a_ci_job_within_its_limit_passes_and_its_result_names_its_machine() {
    let (result, code, report) = night("2026-12-23T22:08:00Z");
    let problems = errors(Schema::Performance, "Result", &result);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(result["value"], 480_000.0);
    assert_eq!(result["measured_at"], "2026-12-24T02:23:00Z");
    assert_eq!(result["commit"], "cd".repeat(20));
    assert_eq!(result["machine"]["processor"], "A processor");
    assert_eq!(code, Some(0), "{report}");
    assert!(report.contains("| job | pass | 8.0 min |"), "{report}");
}

#[test]
fn a_ci_job_over_its_limit_fails_the_night() {
    let (_, code, report) = night("2026-12-23T22:12:00Z");
    assert_eq!(code, Some(1), "{report}");
    assert!(report.contains("| job | FAIL | 12.0 min |"), "{report}");
}

#[test]
fn a_night_with_no_result_for_a_budget_that_blocks_is_a_tool_error() {
    let repo = checkout();
    write(&repo.path().join("empty.jsonl"), "");
    let judged = bench(repo.path(), &["nightly", "empty.jsonl"]);
    assert_eq!(judged.status.code(), Some(3), "{judged:?}");
}
