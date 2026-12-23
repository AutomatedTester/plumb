//! `spul-bench`: measures Spul against its budgets.
//!
//! Exit codes: 0 every number was measured, 2 the request was wrong, 3 a
//! number could not be measured.

use std::{io::Write, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use spul_bench::{
    machine,
    measure::{Dirs, Kept},
    spul::Spul,
    Run,
};
use spul_protocol::performance::{BudgetResult, Unit};
use tokio::signal::unix::{signal, Signal, SignalKind};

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
        /// The Spul checkout whose budgets, measurements and samples to use.
        #[arg(long, default_value = ".")]
        repo: PathBuf,
        /// The Spul checkout to measure, such as one of an earlier commit.
        /// Default: --repo's.
        #[arg(long, value_name = "DIR")]
        of: Option<PathBuf>,
        /// The spul to measure, a release build of that checkout. Default:
        /// its target/release/spul.
        #[arg(long, value_name = "FILE")]
        spul: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let mut signals = Signals::new();
    // Dropping the work puts an edited file back and stops the daemon.
    let code = tokio::select! {
        done = measure(Cli::parse().command) => done.unwrap_or_else(|e| {
            eprintln!("spul-bench: {e}");
            BAD_REQUEST
        }),
        code = signals.next() => code,
    };
    ExitCode::from(code)
}

/// The signals that stop a program, listened for from when it is made.
struct Signals([(Signal, u8); 3]);

impl Signals {
    fn new() -> Self {
        let of = |kind, code| {
            let signal = signal(kind).expect("a signal can be listened for");
            (signal, code)
        };
        Self([
            of(SignalKind::interrupt(), 130),
            of(SignalKind::terminate(), 143),
            of(SignalKind::hangup(), 129),
        ])
    }

    /// Waits for one, and gives the exit code of a program it stopped.
    async fn next(&mut self) -> u8 {
        let [(int, a), (term, b), (hup, c)] = &mut self.0;
        tokio::select! {
            _ = int.recv() => *a,
            _ = term.recv() => *b,
            _ = hup.recv() => *c,
        }
    }
}

fn dir(path: PathBuf) -> Result<PathBuf, String> {
    path.canonicalize()
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

async fn measure(command: Command) -> Result<u8, String> {
    let Command::Measure {
        budgets: ids,
        on,
        samples,
        out,
        repo,
        of,
        spul,
    } = command;
    let ours = dir(repo)?;
    let tested = of.map_or_else(|| Ok(ours.clone()), dir)?;
    let dirs = Dirs {
        ours: &ours,
        tested: &tested,
    };
    let binary = spul.unwrap_or_else(|| tested.join("target/release/spul"));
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
    let (config, measures) = spul_bench::read(&ours)?;
    if let Some(unknown) = ids.iter().find(|id| !config.budgets.contains_key(*id)) {
        let known: Vec<&str> = config.budgets.keys().map(String::as_str).collect();
        return Err(format!(
            "no budget is named {unknown}; there are {}",
            known.join(", ")
        ));
    }
    let run = Run {
        commit: git(&tested, &["rev-parse", "HEAD"]).await?,
        measured_at: said("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"], &ours).await?,
        machine: machine::here()?,
    };
    let mut kept = Kept::default();
    let mut code = 0;
    let mut measured_any = false;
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
            measured_any = true;
            let label = match &place {
                Some(place) => format!("{id} on {place}"),
                None => id.clone(),
            };
            let spul = Spul {
                binary: binary.clone(),
                checkout: tested.clone(),
                browser: place,
            };
            let how = &measures[id];
            let n = samples.unwrap_or_else(|| how.usual_samples());
            let measured = how
                .take(&spul, dirs, &mut kept, budget.unit, n)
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
    if !measured_any {
        return Err("no budget that was asked for is measured there".to_owned());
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
