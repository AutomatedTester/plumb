//! Which files of a JavaScript package its own tools write. They are not
//! what it is made of: were they in its hash, building it would change it.
//!
//! They are the directories its framework is known to write, and the
//! directories its `.gitignore` files name, which hold whatever else its
//! configuration has a tool write (`/build`, `/out/`, `src/generated`): what is
//! in one is on no other machine until something makes it there. Ignored
//! *files* count as part of the package, since `.env.local` changes a build,
//! but for those known to be written.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::files;
use crate::world::normalize;

/// What frameworks and their tools write at the top of a package, beside
/// [`files::SKIP_DIRS`].
const DIRS: &[&str] = &[
    ".angular",
    ".astro",
    ".cache",
    ".next",
    ".nitro",
    ".nuxt",
    ".output",
    ".parcel-cache",
    ".react-router",
    ".svelte-kit",
    ".turbo",
    ".vercel",
    ".vite",
    "coverage",
    "storybook-static",
];

/// Files that tools write among the sources. Next.js writes `next-env.d.ts`
/// again, not the same, each time it goes from building to serving.
const FILES: &[&str] = &[".eslintcache", "next-env.d.ts"];

/// What tools write in a package that is not its build's result, from its
/// top: they change without a build, and are no loss when they go.
const KEPT_BY_TOOLS: &[&str] = &[
    ".angular/cache",
    ".cache",
    ".next/cache",
    ".next/dev",
    ".turbo",
    ".vite",
    "coverage",
];

/// Whether `path` in the package at `dir` is a tool's cache or its report.
pub(crate) fn is_cache(dir: &Path, path: &Path) -> bool {
    KEPT_BY_TOOLS.iter().any(|c| path == dir.join(c))
}

/// What is written in one package.
#[derive(Debug, Default)]
pub(crate) struct Written {
    /// Directories by name, anywhere in the package.
    names: BTreeSet<String>,
    /// Directories by path.
    paths: BTreeSet<PathBuf>,
}

impl Written {
    /// Of the package at `dir`, in the repository at `root`.
    pub(crate) fn of(root: &Path, dir: &Path) -> Written {
        let (root, dir) = (normalize(root), normalize(dir));
        let known = files::SKIP_DIRS.iter().chain(DIRS);
        let mut written = Written {
            names: BTreeSet::new(),
            paths: known.map(|d| dir.join(d)).collect(),
        };
        // The outermost first, as a nearer one can take back what it says.
        let above: Vec<&Path> = dir
            .ancestors()
            .take_while(|d| d.starts_with(&root))
            .collect();
        for at in above.into_iter().rev() {
            let text = std::fs::read_to_string(at.join(".gitignore")).unwrap_or_default();
            text.lines().for_each(|line| written.ignore(at, line));
        }
        // Packages in it count, by their installer's record of them.
        written.names.remove("node_modules");
        written.paths.remove(&dir.join("node_modules"));
        written
    }

    /// Reads one line of the `.gitignore` in `at`: a name or a path, but not
    /// a pattern.
    fn ignore(&mut self, at: &Path, line: &str) {
        let line = line.trim();
        let (keep, line) = match line.strip_prefix('!') {
            Some(line) => (true, line),
            None => (false, line),
        };
        let name = line.strip_suffix("/*").unwrap_or(line);
        let name = name.trim_end_matches('/');
        if name.is_empty() || name.starts_with('#') || name.contains(['*', '?', '[', '\\']) {
            return;
        }
        if name.contains('/') {
            let path = normalize(&at.join(name.trim_start_matches('/')));
            if keep {
                self.paths.remove(&path);
            } else {
                self.paths.insert(path);
            }
        } else if keep {
            self.names.remove(name);
        } else {
            self.names.insert(name.to_string());
        }
    }

    /// Whether `path`, a directory, is written.
    pub(crate) fn is_dir(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.names.contains(name.as_ref()) || self.paths.contains(&normalize(path))
    }

    /// Whether `path`, a file, is written, going by its name alone.
    pub(crate) fn is_file(path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        FILES.contains(&name.as_ref()) || name.ends_with(".tsbuildinfo")
    }

    /// Whether `path`, in the package at `dir`, is in a directory that is
    /// written, or is one.
    pub(crate) fn holds(&self, dir: &Path, path: &Path) -> bool {
        let dir = normalize(dir);
        let within = path.ancestors().take_while(|p| *p != dir);
        path.starts_with(&dir) && within.into_iter().any(|p| self.is_dir(p))
    }
}
