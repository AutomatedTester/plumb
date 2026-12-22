//! What `graph.gaps` asks of the repository's git: which commit a revision
//! names, how the working tree differs from it, and what lies behind it.

use std::{cell::RefCell, collections::HashMap, path::Path, process::Command};

use plumb_build::impact::Edits;
use plumb_diverge::baseline::Ancestry;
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
        // `^trunk` verifies too, as a commit to leave out.
        .filter(|id| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())))
}

/// The history behind one commit, read in one go, so how far back many
/// commits lie costs git nothing more.
pub(crate) struct History {
    /// Each commit's place in `parents`.
    at: HashMap<String, usize>,
    parents: Vec<Vec<usize>>,
    distances: RefCell<HashMap<usize, u64>>,
}

impl History {
    /// The history behind `commit`, a full commit id, itself included.
    pub(crate) fn behind(root: &Path, commit: &str) -> ToolResult<History> {
        let out = git(root, &["rev-list", "--parents", commit, "--"])?
            .ok_or_else(|| ToolError::Internal(format!("git rev-list {commit} failed")))?;
        let text = String::from_utf8_lossy(&out);
        let lines: Vec<Vec<&str>> = text.lines().map(|l| l.split(' ').collect()).collect();
        let at: HashMap<String, usize> = lines
            .iter()
            .enumerate()
            .map(|(i, ids)| (ids[0].to_owned(), i))
            .collect();
        let parents = lines
            .iter()
            .map(|ids| {
                ids[1..]
                    .iter()
                    .filter_map(|p| at.get(*p).copied())
                    .collect()
            })
            .collect();
        Ok(History {
            at,
            parents,
            distances: RefCell::default(),
        })
    }

    /// How many commits `ancestor` lies behind, as `git rev-list --count
    /// <ancestor>..<commit>` counts them; `None` when it is not behind it.
    pub(crate) fn back_to(&self, ancestor: &str) -> Option<u64> {
        let from = *self.at.get(ancestor)?;
        if let Some(known) = self.distances.borrow().get(&from) {
            return Some(*known);
        }
        let mut seen = vec![false; self.parents.len()];
        seen[from] = true;
        let (mut todo, mut shared) = (vec![from], 0);
        while let Some(i) = todo.pop() {
            shared += 1;
            for &p in &self.parents[i] {
                if !std::mem::replace(&mut seen[p], true) {
                    todo.push(p);
                }
            }
        }
        let distance = self.parents.len() as u64 - shared;
        self.distances.borrow_mut().insert(from, distance);
        Some(distance)
    }
}

/// Distances to the commit whose history this is; any other is not known.
impl Ancestry for History {
    fn distance(&self, ancestor: &str, commit: &str) -> ToolResult<Option<u64>> {
        // git lists the commit asked about first.
        Ok((self.at.get(commit) == Some(&0))
            .then(|| self.back_to(ancestor))
            .flatten())
    }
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

/// Where the file at `path` in the working tree at `root` differs from
/// `base`: the first and last line of each change, from 1. Where lines only
/// went, the last is the line before them and the first the line after. A file `base` does not have changed
/// throughout.
pub(crate) fn changed_lines(
    root: &Path,
    base: &str,
    path: &str,
) -> ToolResult<Vec<(usize, usize)>> {
    let had = git(root, &["cat-file", "-e", &format!("{base}:./{path}")])?;
    if had.is_none() {
        return Ok(vec![(1, usize::MAX)]);
    }
    let args = [
        // Not a pattern: a path can hold `[id]`.
        "--literal-pathspecs",
        "diff",
        "--text",
        "-U0",
        "--no-color",
        "--no-ext-diff",
        "--no-renames",
        "--relative",
        base,
        "--",
        path,
    ];
    let out = git(root, &args)?
        .ok_or_else(|| ToolError::Internal(format!("git diff {base} {path} failed")))?;
    Ok(hunks(&String::from_utf8_lossy(&out)))
}

/// Where the lines a diff without context adds are, and where it takes some
/// away and adds none. Code that became comments counts as taken away, if
/// each line did: not what someone put between `/*` and `*/` lines.
fn hunks(diff: &str) -> Vec<(usize, usize)> {
    // `@@ -12,3 +14,2 @@`: two lines from 14.
    let hunk = |line: &str| {
        let new = line.strip_prefix("@@ ")?.split(' ').nth(1)?;
        let new = new.strip_prefix('+')?;
        let (start, count) = new.split_once(',').unwrap_or((new, "1"));
        Some((start.parse::<usize>().ok()?, count.parse::<usize>().ok()?))
    };
    let is_code = |line: &str| {
        let line = line.trim();
        let comment = ["#", "//", "/*", "*", "<!--"];
        !line.is_empty() && !comment.iter().any(|c| line.starts_with(c))
    };
    let mut out = Vec::new();
    let mut lines = diff.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((start, count)) = hunk(line) else {
            continue;
        };
        let (mut had, mut has) = (false, false);
        let (mut old_end, mut new_end) = (End::default(), End::default());
        while let Some(line) = lines.next_if(|l| hunk(l).is_none()) {
            if let Some(old) = line.strip_prefix('-') {
                had |= is_code(old);
                old_end.add(old);
            } else if let Some(new) = line.strip_prefix('+') {
                has |= is_code(new);
                new_end.add(new);
            }
        }
        if count > 0 {
            out.push((start, start + count - 1));
        }
        // Git gives the line before when none is left.
        let (before, after) = match count {
            0 => (start, start + 1),
            _ => (start - 1, start + count),
        };
        // Code that became a comment went as well.
        if count == 0 || had && !has {
            out.push((after, before));
        }
        // What a decorator was on comes next.
        if old_end.decorates && !new_end.decorates {
            out.push((after, after));
        }
    }
    out
}

/// Whether some lines end with a decorator, so what it is on comes after.
#[derive(Default)]
struct End {
    decorates: bool,
    /// Its brackets that are still open.
    open: isize,
}

impl End {
    fn add(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let goes_on = self.decorates && self.open > 0;
        if !goes_on {
            self.open = 0;
        }
        for c in line.chars() {
            self.open += match c {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
        }
        // `@Input() name = 1` is on what comes with it.
        let alone = self.open > 0 || line.ends_with(')') || !line.contains(char::is_whitespace);
        self.decorates = (goes_on || line.starts_with('@')) && alone;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_made_a_comment_went() {
        assert_eq!(
            hunks("--- a\n+++ b\n@@ -3 +3,2 @@ f\n-a\n+b\n+c\n"),
            [(3, 4)]
        );
        assert_eq!(hunks("@@ -3,2 +2,0 @@\n-a\n-b\n"), [(3, 2)]);
        assert_eq!(
            hunks("@@ -3 +3 @@\n-  a();\n+  // a();\n"),
            [(3, 3), (4, 2)]
        );
        assert_eq!(hunks("@@ -3 +3 @@\n-# one\n+# two\n"), [(3, 3)]);
        assert_eq!(hunks("@@ -3 +2,0 @@\n-@cached\n"), [(3, 2), (3, 3)]);
        assert_eq!(
            hunks("@@ -3 +3 @@\n-@cached\n+@kept\n@@ -9 +9 @@\n-a\n+b\n"),
            [(3, 3), (9, 9)]
        );
        let gone = |lines: &str| hunks(&format!("@@ -3,2 +2,0 @@\n{lines}")).len() == 2;
        assert!(gone("-@cached(\n-  5,\n-)\n"));
        assert!(!gone("-@cached\n-def f():\n-    pass\n"));
        assert!(!gone("-@Input() name = 1;\n"));
        let moved = "@@ -1,2 +1 @@\n-import a\n-@cached\n+import b\n";
        assert_eq!(hunks(moved), [(1, 1), (2, 2)]);
    }
}
