//! `component.mount` (`spec/components.md`): which component a call
//! names, and its harness page, built by the build driver's
//! `component:<name>` node and rebuilt whenever that node's hash moves.
//!
//! The page is served by the session's gated world: each file it serves
//! becomes a fixture, answering `GET` at its path, so the
//! page opens on the app's origin and its relative fetches meet the app's
//! fixtures and tapes.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use spul_build::{
    components::{page_dir, page_url, Components, Page, PREFIX},
    driver::Driver,
};
use spul_daemon::engine::EngineResult;
use spul_protocol::{
    protocol::{BuildRunParams, Choice, Error, ErrorKind, ItemOutcome},
    tool::ToolError,
    world::{Fixture, FixtureResponse, RequestMatch},
};

/// A component's built harness page.
pub(crate) struct Built {
    pub name: String,
    /// The hash of the component's node the page was built at.
    pub hash: String,
    pub page: Page,
    /// The page's directory, from the repository root.
    pub dir: PathBuf,
}

impl Built {
    /// One fixture per file the page serves, named by its path: a fixture
    /// of the same name from an earlier build is replaced. What Spul puts
    /// under a path of its own is served on any origin, since a project can
    /// load its code from another host. What the project keeps at the root of
    /// its app is served on the page's `origin` only.
    pub(crate) fn fixtures(&self, origin: &str) -> Vec<(String, Fixture)> {
        let own = page_url(&self.name);
        self.page
            .files
            .iter()
            .map(|(path, served)| {
                let file = self.dir.join(&served.file);
                let origin = if path.contains(&own) { "*" } else { origin };
                let fixture = Fixture {
                    matches: RequestMatch {
                        method: Some("GET".into()),
                        url: format!("{origin}{path}"),
                    },
                    response: FixtureResponse {
                        headers: Some(BTreeMap::from([
                            ("content-type".into(), served.content_type.clone()),
                            // A rebuilt page must never come from a cache.
                            ("cache-control".into(), "no-store".to_string()),
                        ])),
                        file: Some(file.to_string_lossy().replace('\\', "/")),
                        ..Default::default()
                    },
                };
                (path.clone(), fixture)
            })
            .collect()
    }
}

/// The harness pages an engine has built, by component, with the hash
/// each was built at.
pub(crate) struct Pages {
    root: PathBuf,
    built: Mutex<HashMap<String, String>>,
}

impl Pages {
    pub(crate) fn new(root: &Path) -> Pages {
        Pages {
            root: root.to_path_buf(),
            built: Mutex::new(HashMap::new()),
        }
    }

    /// Takes the page on disk as component `name`'s, built at its node's
    /// hash now, as after a build the driver just ran. Blocks.
    pub(crate) fn adopt(&self, driver: &Driver, name: &str) {
        let id = format!("{PREFIX}{name}");
        let Ok(graph) = driver.graph() else { return };
        let Some(node) = graph.node_of(&id) else {
            return;
        };
        if Page::read(&page_dir(&self.root, name)).is_ok() {
            self.built
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(name.to_string(), node.hash.clone());
        }
    }

    /// Component `name`'s harness page, built now unless it already was
    /// at the node's current hash. Blocks: call it off the async threads.
    pub(crate) fn get(&self, driver: &Driver, name: &str) -> EngineResult<Built> {
        let declared = Components::new(&self.root).config()?;
        if !declared.contains_key(name) {
            let mut e = Error::new(
                ErrorKind::NotFound,
                if declared.is_empty() {
                    format!("no component {name:?}: spul.toml has no [components] table")
                } else {
                    format!("no component {name:?} in spul.toml's [components] table")
                },
            );
            e.data.choices = Some(closest(name, declared.into_keys().collect()));
            return Err(e);
        }
        let id = format!("{PREFIX}{name}");
        let graph = driver.graph()?;
        let hash = graph
            .node_of(&id)
            .ok_or_else(|| {
                ToolError::Internal(format!(
                    "the build graph has no node {id}: the build driver does not read [components]"
                ))
            })?
            .hash
            .clone();
        let dir = page_dir(&self.root, name);
        let mut built = self.built.lock().unwrap_or_else(|e| e.into_inner());
        if built.get(name) != Some(&hash) || Page::read(&dir).is_err() {
            built.remove(name);
            let report = driver.build(&BuildRunParams {
                targets: Some(vec![id]),
                ..BuildRunParams::default()
            })?;
            if let Some(failed) = report.items.iter().find(|i| i.outcome != ItemOutcome::Pass) {
                return Err(ToolError::Internal(format!(
                    "the harness page of component {name} did not build: {}",
                    failed.reason.as_deref().unwrap_or("no reason given")
                ))
                .into());
            }
            built.insert(name.to_string(), hash.clone());
        }
        let page = Page::read(&dir)?;
        let dir = dir
            .strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .unwrap_or(dir);
        Ok(Built {
            name: name.to_string(),
            hash,
            page,
            dir,
        })
    }
}

/// `names` as an error's choices for `name`, the closest first.
pub(crate) fn closest(name: &str, mut names: Vec<String>) -> Vec<Choice> {
    names.sort_by_key(|n| distance(n, name));
    names
        .into_iter()
        .map(|value| Choice {
            value,
            detail: None,
        })
        .collect()
}

/// The edit distance between two names, to list the closest first.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (prev + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// Runs [`Pages::get`] off the async threads.
pub(crate) async fn built(
    pages: Arc<Pages>,
    driver: Arc<Driver>,
    name: String,
) -> EngineResult<Built> {
    tokio::task::spawn_blocking(move || pages.get(&driver, &name))
        .await
        .unwrap_or_else(|e| Err(ToolError::Internal(format!("build driver panicked: {e}")).into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_closest_first() {
        assert_eq!(distance("badge", "badges"), 1);
        assert_eq!(distance("badge", "badge"), 0);
        assert_eq!(distance("", "abc"), 3);
    }
}
