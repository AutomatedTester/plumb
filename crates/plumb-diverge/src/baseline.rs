//! The accepted baseline: the last passing run of the same test at the
//! nearest ancestor commit of the run's commit, never chosen by branch name.

use std::{collections::HashMap, path::PathBuf, process::Command};

use plumb_protocol::{
    timeline::{Run, RunOutcome},
    tool::{ToolError, ToolResult},
};

/// Commit ancestry, as the repository's history has it.
pub trait Ancestry {
    /// How many commits `commit` is ahead of `ancestor`: 0 when they are the
    /// same commit, `None` when `ancestor` is not an ancestor of `commit` or
    /// either is unknown.
    fn distance(&self, ancestor: &str, commit: &str) -> ToolResult<Option<u64>>;
}

/// The accepted baseline for `run` among `runs`, or `None` when the run has
/// no test or commit, or no run qualifies.
pub fn accepted<'a>(
    run: &Run,
    runs: &'a [Run],
    ancestry: &dyn Ancestry,
) -> ToolResult<Option<&'a Run>> {
    let (Some(test), Some(commit)) = (&run.test, &run.commit) else {
        return Ok(None);
    };
    // Many runs share a commit: ask the history about each commit once.
    let mut distances: HashMap<&str, Option<u64>> = HashMap::new();
    let mut best: Option<(u64, &Run)> = None;
    for candidate in runs {
        let Some(at) = candidate.commit.as_deref() else {
            continue;
        };
        if candidate.id == run.id
            || candidate.outcome != RunOutcome::Pass
            || candidate.test.as_ref() != Some(test)
        {
            continue;
        }
        let distance = match distances.get(at) {
            Some(d) => *d,
            None => {
                let d = ancestry.distance(at, commit)?;
                distances.insert(at, d);
                d
            }
        };
        let Some(distance) = distance else { continue };
        // Nearest commit first; then the last run there, by start time and
        // then by id.
        let better = best.map_or(true, |(d, b)| {
            (
                distance,
                std::cmp::Reverse((&candidate.started_at, &candidate.id)),
            ) < (d, std::cmp::Reverse((&b.started_at, &b.id)))
        });
        if better {
            best = Some((distance, candidate));
        }
    }
    Ok(best.map(|(_, r)| r))
}

/// [`Ancestry`] from a git repository, by running `git`.
#[derive(Debug, Clone)]
pub struct Git {
    root: PathBuf,
}

impl Git {
    /// The repository at (or above) `root`.
    pub fn new(root: impl Into<PathBuf>) -> Git {
        Git { root: root.into() }
    }
}

impl Ancestry for Git {
    fn distance(&self, ancestor: &str, commit: &str) -> ToolResult<Option<u64>> {
        // An option or a range is not a commit; never hand one to git.
        let plain = |c: &str| !c.is_empty() && c.bytes().all(|b| b.is_ascii_hexdigit());
        if !plain(ancestor) || !plain(commit) {
            return Ok(None);
        }
        let git = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(&self.root)
                .args(args)
                .output()
                .map_err(|e| ToolError::Internal(format!("run git: {e}")))
        };
        let is_ancestor = git(&["merge-base", "--is-ancestor", ancestor, commit])?;
        // 1: not an ancestor; 128: a commit this repository does not have.
        if !is_ancestor.status.success() {
            return Ok(None);
        }
        let count = git(&["rev-list", "--count", &format!("{ancestor}..{commit}")])?;
        if !count.status.success() {
            return Err(ToolError::Internal(format!(
                "git rev-list: {}",
                String::from_utf8_lossy(&count.stderr).trim()
            )));
        }
        String::from_utf8_lossy(&count.stdout)
            .trim()
            .parse()
            .map(Some)
            .map_err(|e| ToolError::Internal(format!("git rev-list count: {e}")))
    }
}
