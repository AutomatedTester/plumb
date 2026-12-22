//! The services' nodes in the build graph, from `plumb.toml`'s
//! `[services]`, `[databases]` and `[slices]` tables (see
//! `spec/services.md`).
//!
//! - `service:<name>` stands for a service's code: the files of its `dir`,
//!   the nearest package manifest, what its modules import by relative path
//!   from elsewhere, and how it is started. It depends on its database, and
//!   on the targets its code depends on. Files outside its `dir` that it
//!   reads in another way are not seen.
//! - `database:<name>` stands for a database as each test finds it: its
//!   migrations, and its seed module with what that imports.
//! - `slice:<name>` stands for the services that run in it. Its hash is
//!   what a tape's provenance names as the `code` that answered, since an
//!   answer can depend on each of them.
//!
//! A target whose tests run in the world depends on each slice its tests
//! can name, as it does on snapshots (see [`world`](crate::world)). These
//! nodes are never built or tested themselves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use plumb_protocol::{
    services::{Database, Service, ServicesConfig},
    tool::{ToolError, ToolResult},
    world::World,
};

use crate::world::{closure, normalize, reaches, setup_module};
use crate::{files, Target, TargetKind};

/// The id prefix of a service's node.
pub const SERVICE: &str = "service:";
/// The id prefix of a database's node.
pub const DATABASE: &str = "database:";
/// The id prefix of a slice's node.
pub const SLICE: &str = "slice:";

/// Files that say what a package is and needs.
const MANIFESTS: &[&str] = &["package.json", "pyproject.toml", "Cargo.toml"];

/// The nodes of the three tables, sorted by id. `built` are the adapters'
/// targets, which a service's code can depend on. Tapes, under a directory
/// named `tapes`, are no code: they are recorded from it.
pub fn targets(
    root: &Path,
    config: &ServicesConfig,
    tapes: &str,
    built: &[Target],
) -> ToolResult<Vec<Target>> {
    let root = &normalize(root);
    let mut out = Vec::new();
    for (name, database) in config.databases.iter().flatten() {
        out.push(database_node(root, name, database, built)?);
    }
    for (name, service) in config.services.iter().flatten() {
        if let Some(wanted) = &service.database {
            if !declares(&config.databases, wanted) {
                return Err(internal(format!(
                    "plumb.toml: service {name} uses database {wanted}, which [databases] does \
                     not declare"
                )));
            }
        }
        out.push(service_node(root, name, service, tapes, built)?);
    }
    for (name, slice) in config.slices.iter().flatten() {
        for service in &slice.services {
            if !declares(&config.services, service) {
                return Err(internal(format!(
                    "plumb.toml: slice {name} runs service {service}, which [services] does not \
                     declare"
                )));
            }
        }
        let services = slice.services.iter().map(|s| format!("{SERVICE}{s}"));
        out.push(node(
            format!("{SLICE}{name}"),
            BTreeSet::new(),
            services.collect(),
            Vec::new(),
        ));
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// The slices that the tests of `target` can name, sorted.
pub fn used_by(world: &World, config: &ServicesConfig, target: &str) -> ToolResult<Vec<String>> {
    let overrides = world.overrides.iter().flatten();
    let named = overrides.filter(|o| reaches(&o.tests, target));
    let named = named.filter_map(|o| o.slice.as_ref());
    let named: BTreeSet<&String> = world.slice.iter().chain(named).collect();
    named
        .into_iter()
        .map(|name| {
            if declares(&config.slices, name) {
                return Ok(format!("{SLICE}{name}"));
            }
            Err(internal(format!(
                "plumb.toml: [world] runs tests against slice {name}, which [slices] does not \
                 declare"
            )))
        })
        .collect()
}

fn declares<T>(table: &Option<BTreeMap<String, T>>, name: &str) -> bool {
    table.as_ref().is_some_and(|t| t.contains_key(name))
}

fn service_node(
    root: &Path,
    name: &str,
    service: &Service,
    tapes: &str,
    built: &[Target],
) -> ToolResult<Target> {
    let what = format!("the directory of service {name}");
    let dir = inside(root, service.dir.as_deref().unwrap_or("."), &what)?;
    if !dir.is_dir() {
        return Err(missing(&what, service.dir.as_deref().unwrap_or(".")));
    }
    let mut inputs: BTreeSet<PathBuf> = files::walk(&dir, &[])?.into_iter().collect();
    inputs.retain(|file| {
        let within = file.strip_prefix(&dir).unwrap_or(file).parent();
        !within.is_some_and(|w| w.components().any(|c| c.as_os_str() == tapes))
    });
    let mut deps = BTreeSet::new();
    let own: Vec<PathBuf> = inputs.iter().cloned().collect();
    let mut packages = BTreeSet::new();
    for file in own {
        let (reached, imported) = closure(root, &file);
        inputs.extend(reached);
        packages.extend(imported);
    }
    let imported = packages.into_iter().map(|p| format!("npm:{p}"));
    let manifests: Vec<PathBuf> = dir
        .ancestors()
        .take_while(|d| d.starts_with(root))
        .map(|d| MANIFESTS.iter().map(|m| d.join(m)).collect::<Vec<_>>())
        .map(|all| all.into_iter().filter(|m| m.is_file()).collect())
        .find(|all: &Vec<PathBuf>| !all.is_empty())
        .unwrap_or_default();
    deps.extend(imported.filter(|id| built.iter().any(|t| t.id == *id)));
    // Its package, when it is one, says which others it needs. The package
    // it is part of is no dependency itself: its hash covers its tests and
    // their tapes as well. (Every npm package has the root's manifest.)
    for package in built {
        let has = |m: &&PathBuf| m.parent() != Some(root) && package.inputs.contains(*m);
        if let Some(manifest) = manifests.iter().find(has) {
            deps.remove(&package.id);
            if manifest.parent() == Some(&dir) {
                let others = package.deps.iter().filter(|d| **d != package.id);
                deps.extend(others.cloned());
            }
        }
    }
    inputs.extend(manifests);
    deps.extend(service.database.iter().map(|d| format!("{DATABASE}{d}")));
    // Where it listens and how Plumb asks whether it is ready change no
    // answer it gives.
    let how = Service {
        port: 1,
        ready: None,
        ..service.clone()
    };
    let how = serde_json::to_string(&how).map_err(|e| internal(e.to_string()))?;
    Ok(node(
        format!("{SERVICE}{name}"),
        inputs,
        deps,
        vec![format!("service {how}")],
    ))
}

fn database_node(
    root: &Path,
    name: &str,
    database: &Database,
    built: &[Target],
) -> ToolResult<Target> {
    let what = format!("the migrations of database {name}");
    let dir = inside(root, &database.migrations, &what)?;
    if !dir.is_dir() {
        return Err(missing(&what, &database.migrations));
    }
    let mut inputs: BTreeSet<PathBuf> = files::walk(&dir, &[])?.into_iter().collect();
    let mut deps = BTreeSet::new();
    let mut stamps = vec![format!("engine {:?}", database.engine)];
    if let Some(seed) = &database.seed {
        let what = format!("the seed module of database {name}");
        let module = inside(root, setup_module(seed), &what)?;
        if !module.is_file() {
            return Err(missing(&what, setup_module(seed)));
        }
        let (reached, packages) = closure(root, &module);
        inputs.extend(reached);
        let packages = packages.into_iter().map(|p| format!("npm:{p}"));
        deps.extend(packages.filter(|id| built.iter().any(|t| t.id == *id)));
        stamps.push(format!("seed {seed}"));
    }
    Ok(node(format!("{DATABASE}{name}"), inputs, deps, stamps))
}

fn node(
    id: String,
    inputs: BTreeSet<PathBuf>,
    deps: BTreeSet<String>,
    stamps: Vec<String>,
) -> Target {
    Target {
        id,
        kind: TargetKind::Library,
        inputs: inputs.into_iter().collect(),
        deps: deps.into_iter().collect(),
        stamps,
    }
}

/// `path` from the repository root, which it must not leave.
fn inside(root: &Path, path: &str, what: &str) -> ToolResult<PathBuf> {
    let full = normalize(&root.join(path));
    if full.starts_with(root) {
        return Ok(full);
    }
    Err(internal(format!(
        "plumb.toml: {what}, {path}, is outside the repository"
    )))
}

fn missing(what: &str, path: &str) -> ToolError {
    internal(format!("plumb.toml: {what}, {path}, does not exist"))
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}
