//! `spul-bench ci-job`: how long the slowest job of a CI run took, from what
//! GitHub says of the run and what its jobs kept about their machines.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use spul_protocol::performance::{BudgetResult, Unit};

use crate::{
    checkout, machine,
    measure::{Measure, Samples},
    report, Run,
};

#[derive(clap::Args)]
pub struct Args {
    /// What `gh api repos/OWNER/REPO/actions/runs/ID/jobs` answered.
    #[arg(long, value_name = "FILE")]
    jobs: PathBuf,
    /// Where the run's artifacts were unpacked, a directory each. One of
    /// them has the slowest job's `machine` directory.
    #[arg(long, value_name = "DIR")]
    artifacts: PathBuf,
    /// Add the result to this file, a line of JSON.
    #[arg(long, value_name = "FILE")]
    out: PathBuf,
    /// When the run that measures started, such as 2026-12-24T03:00:00Z, for
    /// results taken in several jobs. Default: now.
    #[arg(long, value_name = "TIME")]
    at: Option<String>,
    /// The checkout whose budgets to use.
    #[arg(long, default_value = ".")]
    repo: PathBuf,
}

#[derive(Debug, Deserialize)]
struct Jobs {
    total_count: usize,
    jobs: Vec<Job>,
}

#[derive(Debug, Clone, Deserialize)]
struct Job {
    name: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    head_sha: String,
    runner_name: Option<String>,
    labels: Vec<String>,
}

pub async fn run(args: Args) -> Result<u8, String> {
    let repo = checkout::dir(&args.repo)?;
    let (config, measures) = crate::read(&repo)?;
    let id = measures
        .iter()
        .find(|(_, how)| matches!(how, Measure::Ci {}))
        .map(|(id, _)| id)
        .ok_or("no budget is for a CI job")?;
    let text = std::fs::read_to_string(&args.jobs)
        .map_err(|e| format!("cannot read {}: {e}", args.jobs.display()))?;
    let jobs: Jobs =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", args.jobs.display()))?;
    let (job, took) = slowest(&jobs)?;
    let runner = job.runner_name.as_deref().unwrap_or_default();
    let run = Run {
        commit: job.head_sha.clone(),
        measured_at: crate::now(args.at)?,
        machine: machine::kept(&machine_of(&args.artifacts, runner)?)?,
    };
    let samples = Samples {
        values: vec![took],
        platform: None,
    };
    let result: BudgetResult = crate::result(id, &config.budgets[id], &samples, &run)?;
    println!("{}: {}", job.name, report::show(took, Unit::Ms));
    crate::keep(&args.out, &result)?;
    Ok(report::PASSED)
}

/// The Linux job that took longest, and its milliseconds. Mac runners are
/// scarce and slow to come, so a Mac's time would be about them.
fn slowest(jobs: &Jobs) -> Result<(&Job, f64), String> {
    if jobs.jobs.len() < jobs.total_count {
        return Err(format!(
            "only {} of the run's {} jobs are listed",
            jobs.jobs.len(),
            jobs.total_count
        ));
    }
    let mut slowest: Option<(&Job, f64)> = None;
    for job in &jobs.jobs {
        let linux = job.labels.iter().any(|label| label.starts_with("ubuntu-"));
        if !linux || job.conclusion.as_deref() != Some("success") {
            continue;
        }
        let at = |time: &Option<String>| {
            time.as_deref()
                .and_then(seconds)
                .ok_or_else(|| format!("{}: GitHub gives no time for it", job.name))
        };
        let took = (at(&job.completed_at)? - at(&job.started_at)?) as f64 * 1000.0;
        if slowest.map_or(true, |(_, most)| took > most) {
            slowest = Some((job, took));
        }
    }
    slowest.ok_or_else(|| "no Linux job of the run passed".to_owned())
}

/// The seconds since 1970 at a time as GitHub writes it, such as
/// `2026-12-23T21:55:22Z`.
pub(crate) fn seconds(time: &str) -> Option<i64> {
    let (date, clock) = time.strip_suffix('Z')?.split_once('T')?;
    let three = |text: &str, by: char| -> Option<[i64; 3]> {
        let parts: Result<Vec<i64>, _> = text.split(by).map(str::parse).collect();
        parts.ok()?.try_into().ok()
    };
    let [year, month, day] = three(date, '-')?;
    let [hour, minute, second] = three(clock, ':')?;
    // Years that begin in March end with the day a leap year adds.
    let (year, month) = match month {
        1 | 2 => (year - 1, month + 9),
        _ => (year, month - 3),
    };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    Some((days - 719_468) * 86_400 + hour * 3600 + minute * 60 + second)
}

/// The time `seconds` after 1970 began, as [`seconds`] reads it.
pub(crate) fn written(seconds: i64) -> String {
    let (days, clock) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Counted from a March, in cycles of 400 years, as in `seconds`.
    let days = days + 719_468;
    let (cycle, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (year, month) = match month {
        10 | 11 => (year + 1, month - 9),
        _ => (year, month + 3),
    };
    format!(
        "{:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        cycle * 400 + year,
        clock / 3600,
        clock / 60 % 60,
        clock % 60
    )
}

/// The `machine` directory that the job on `runner` kept.
fn machine_of(artifacts: &Path, runner: &str) -> Result<PathBuf, String> {
    std::fs::read_dir(artifacts)
        .map_err(|e| format!("cannot open {}: {e}", artifacts.display()))?
        .filter_map(|entry| Some(entry.ok()?.path().join("machine")))
        .find(|dir| {
            std::fs::read_to_string(dir.join("runner-name")).is_ok_and(|name| name.trim() == runner)
        })
        .ok_or_else(|| format!("no artifact of the run says what {runner} is"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn job(name: &str, label: &str, conclusion: &str, completed_at: &str) -> serde_json::Value {
        json!({
            "name": name, "conclusion": conclusion, "head_sha": "ab".repeat(20),
            "started_at": "2026-12-23T23:55:22Z", "completed_at": completed_at,
            "runner_name": format!("runs {name}"), "labels": [label],
        })
    }

    fn jobs(total: usize) -> Jobs {
        serde_json::from_value(json!({"total_count": total, "jobs": [
            job("quick", "ubuntu-latest", "success", "2026-12-23T23:59:22Z"),
            job("slow", "ubuntu-latest", "success", "2026-12-24T00:02:23Z"),
            job("mac", "macos-latest", "success", "2026-12-24T01:00:00Z"),
            job("skipped", "ubuntu-latest", "skipped", "2026-12-24T01:00:00Z"),
        ]}))
        .unwrap()
    }

    #[test]
    fn the_slowest_linux_job_that_ran_is_found() {
        let jobs = jobs(4);
        let (job, took) = slowest(&jobs).unwrap();
        assert_eq!((job.name.as_str(), took), ("slow", 421_000.0));
    }

    #[test]
    fn a_list_that_was_cut_short_is_refused() {
        assert!(slowest(&jobs(5)).unwrap_err().contains("4 of the run's 5"));
    }

    #[test]
    fn times_are_read_as_github_writes_them() {
        assert_eq!(seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(seconds("2026-12-24T00:00:00Z"), Some(1_798_070_400));
        assert_eq!(seconds("2024-02-29T12:00:01Z"), Some(1_709_208_001));
        assert_eq!(seconds("yesterday"), None);
    }

    #[test]
    fn a_time_written_is_read_back() {
        for time in [
            "1970-01-01T00:00:00Z",
            "2024-02-29T12:00:01Z",
            "2026-12-31T23:59:59Z",
            "2027-03-01T00:00:00Z",
        ] {
            assert_eq!(written(seconds(time).unwrap()), time);
        }
    }

    #[test]
    fn a_jobs_machine_is_found_by_its_runners_name() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["one", "two"] {
            let machine = dir.path().join(name).join("machine");
            std::fs::create_dir_all(&machine).unwrap();
            std::fs::write(machine.join("runner-name"), format!("runs {name}\n")).unwrap();
        }
        std::fs::create_dir(dir.path().join("none")).unwrap();
        let found = machine_of(dir.path(), "runs two").unwrap();
        assert!(found.ends_with("two/machine"), "{found:?}");
        assert!(machine_of(dir.path(), "runs three").is_err());
    }
}
