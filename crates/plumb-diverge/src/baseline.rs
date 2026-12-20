//! The accepted baseline: the last passing run of the same test at the
//! nearest ancestor commit of the run's commit, never chosen by branch name.

use plumb_protocol::{timeline::Run, tool::ToolResult};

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
    _run: &Run,
    _runs: &'a [Run],
    _ancestry: &dyn Ancestry,
) -> ToolResult<Option<&'a Run>> {
    todo!()
}

/// [`Ancestry`] from a git repository, by running `git`.
#[derive(Debug, Clone)]
pub struct Git {
    root: std::path::PathBuf,
}

impl Git {
    /// The repository at (or above) `root`.
    pub fn new(root: impl Into<std::path::PathBuf>) -> Git {
        Git { root: root.into() }
    }
}

impl Ancestry for Git {
    fn distance(&self, _ancestor: &str, _commit: &str) -> ToolResult<Option<u64>> {
        todo!("ancestry in {}", self.root.display())
    }
}
