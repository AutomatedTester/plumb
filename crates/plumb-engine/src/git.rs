//! What `graph.gaps` asks of the repository's git: which commit a revision
//! names, and how the working tree differs from it.

use std::{path::Path, process::Command};

use plumb_build::impact::Edits;
use plumb_protocol::tool::{ToolError, ToolResult};

/// `git <args>` at `root`: its output, or `None` when it failed.
fn git(root: &Path, args: &[&str]) -> ToolResult<Option<Vec<u8>>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| ToolError::Internal(format!("run git: {e}")))?;
    Ok(out.status.success().then_some(out.stdout))
}

/// The commit `name` (a hash, a branch, a tag) names, in full; `None` when
/// it names none.
pub(crate) fn resolve(root: &Path, name: &str) -> ToolResult<Option<String>> {
    let commit = format!("{name}^{{commit}}");
    let args = ["rev-parse", "--verify", "-q", "--end-of-options", &commit];
    let out = git(root, &args)?;
    Ok(out
        .map(|o| String::from_utf8_lossy(&o).trim().to_owned())
        .filter(|id| !id.is_empty()))
}

/// The repository's branches and tags.
pub(crate) fn names(root: &Path) -> Vec<String> {
    let args = ["for-each-ref", "--format=%(refname:short)"];
    let out = git(root, &args).ok().flatten().unwrap_or_default();
    String::from_utf8_lossy(&out)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// How the working tree at `root` differs from `base`, a full commit id:
/// committed, staged, unstaged and untracked changes alike, less what
/// `.gitignore` leaves out.
pub(crate) fn edits(root: &Path, base: &str) -> ToolResult<Edits> {
    let must = |args: &[&str]| {
        git(root, args)?
            .ok_or_else(|| ToolError::Internal(format!("git {} failed", args.join(" "))))
    };
    // A rename is a removal and an addition: both places changed.
    let changed = must(&[
        "diff",
        "--name-only",
        "--no-renames",
        "--relative",
        "-z",
        base,
        "--",
    ])?;
    let untracked = must(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    let files = [changed, untracked]
        .iter()
        .flat_map(|out| out.split(|b| *b == 0))
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned().into())
        .collect();
    let config = git(root, &["show", &format!("{base}:./plumb.toml")])?
        .map(|text| String::from_utf8_lossy(&text).into_owned());
    Ok(Edits { files, config })
}
