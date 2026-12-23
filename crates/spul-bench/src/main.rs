//! `spul-bench`: measures Spul against its budgets.
//!
//! Exit codes: 0 every number was measured, 2 the request was wrong, 3 a
//! number could not be measured.

use std::{io::Write, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use spul_bench::{machine, spul::Spul, Run};
use spul_protocol::performance::{BudgetResult, Unit};

const BAD_REQUEST: u8 = 2;
const TOOL_ERROR: u8 = 3;

#[derive(Parser)]
#[command(
    name = "spul-bench",
    about = "Measures how fast Spul is, for the budgets it keeps to"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Measure budgets and print each number with its spread.
    Measure {
        /// Budget ids from budgets.toml. Empty means every one.
        budgets: Vec<String>,
        /// Only on these places, comma-separated, such as chrome. Budgets
        /// that open no app are then left out.
        #[arg(long, value_delimiter = ',')]
        on: Option<Vec<String>>,
        /// How many samples to take of each number, instead of its usual.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        samples: Option<u32>,
        /// Also add each result to this file, a line of JSON each.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// The Spul repository to measure.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// The spul to measure, a release build of that repository. Default:
        /// its target/release/spul.
        #[arg(long, value_name = "FILE")]
        spul: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let Command::Measure {
        budgets,
        on,
        samples,
        out,
        repo,
        spul,
    } = Cli::parse().command;
    let work = measure(budgets, on, samples, out, repo, spul);
    // Dropping the work puts an edited file back and stops the daemon.
    let code = tokio::select! {
        done = work => done.unwrap_or_else(|e| {
            eprintln!("spul-bench: {e}");
            BAD_REQUEST
        }),
        _ = tokio::signal::ctrl_c() => 130,
    };
    ExitCode::from(code)
}

async fn measure(
    ids: Vec<String>,
    on: Option<Vec<String>>,
    samples: Option<u32>,
    out: Option<PathBuf>,
    repo: PathBuf,
    spul: Option<PathBuf>,
) -> Result<u8, String> {
    let repo = repo
        .canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", repo.display()))?;
    let binary = spul.unwrap_or_else(|| repo.join("target/release/spul"));
    let binary = binary.canonicalize().map_err(|e| {
        format!(
            "no spul at {}: {e}; build it with --release",
            binary.display()
        )
    })?;
    if binary.ends_with("debug/spul") {
        return Err(
            "a debug build is slower than what people run: build spul with --release".into(),
        );
    }
    let (config, measures) = spul_bench::read(&repo)?;
    if let Some(unknown) = ids.iter().find(|id| !config.budgets.contains_key(*id)) {
        let known: Vec<&str> = config.budgets.keys().map(String::as_str).collect();
        return Err(format!(
            "no budget is named {unknown}; there are {}",
            known.join(", ")
        ));
    }
    let run = Run {
        commit: git(&repo, &["rev-parse", "HEAD"]).await?,
        measured_at: said("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"], &repo).await?,
        machine: machine::here()?,
    };
    let mut code = 0;
    for (id, budget) in &config.budgets {
        if !ids.is_empty() && !ids.contains(id) {
            continue;
        }
        let places: Vec<Option<String>> = match (&budget.on, &on) {
            (Some(places), None) => places.iter().cloned().map(Some).collect(),
            (Some(places), Some(only)) => places
                .iter()
                .filter(|p| only.contains(p))
                .cloned()
                .map(Some)
                .collect(),
            (None, None) => vec![None],
            (None, Some(_)) => vec![],
        };
        for place in places {
            let label = match &place {
                Some(place) => format!("{id} on {place}"),
                None => id.clone(),
            };
            let spul = Spul {
                binary: binary.clone(),
                browser: place,
            };
            let how = &measures[id];
            let n = samples.unwrap_or_else(|| how.usual_samples());
            let measured = how
                .take(&spul, &repo, budget.unit, n)
                .await
                .and_then(|samples| spul_bench::result(id, budget, &samples, &run));
            match measured {
                Ok(result) => {
                    let limit = budget.limit_on(spul.browser.as_deref());
                    println!("{label:<40} {}", line(&result, limit));
                    if let Some(out) = &out {
                        append(out, &result)?;
                    }
                }
                Err(e) => {
                    println!("{label:<40} tool_error: {e}");
                    code = TOOL_ERROR;
                }
            }
        }
    }
    Ok(code)
}

/// A result for a person: its value, spread and samples, and its limit.
fn line(result: &BudgetResult, limit: Option<f64>) -> String {
    let show = |n: f64| match result.unit {
        Unit::Ms => format!("{n:.0} ms"),
        Unit::Bytes => format!("{n:.0} bytes"),
        Unit::Count => format!("{n}"),
    };
    let limit = limit.map_or("no limit yet".to_owned(), |l| format!("limit {}", show(l)));
    format!(
        "{} ({} to {}, {} samples, {limit})",
        show(result.value),
        show(result.spread.p25),
        show(result.spread.p75),
        result.samples
    )
}

fn append(out: &PathBuf, result: &BudgetResult) -> Result<(), String> {
    let line = serde_json::to_string(result).expect("results always serialize");
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out)
        .and_then(|mut file| writeln!(file, "{line}"))
        .map_err(|e| format!("cannot write {}: {e}", out.display()))
}

async fn git(repo: &PathBuf, args: &[&str]) -> Result<String, String> {
    said("git", args, repo).await
}

/// What a command prints, in `dir`.
async fn said(command: &str, args: &[&str], dir: &PathBuf) -> Result<String, String> {
    let out = tokio::process::Command::new(command)
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .map_err(|e| format!("cannot run {command}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{command} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
