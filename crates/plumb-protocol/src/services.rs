//! The `[services]`, `[slices]` and `[databases]` tables of `plumb.toml`,
//! mirroring `spec/services.schema.json`. See `spec/services.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The three tables, as they sit side by side in `plumb.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServicesConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub services: Option<BTreeMap<String, Service>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slices: Option<BTreeMap<String, Slice>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub databases: Option<BTreeMap<String, Database>>,
}

/// One service: how Plumb starts it, what it runs on and what it needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// The program and its arguments, run without a shell in `dir`.
    pub start: Vec<String>,
    /// Relative to `plumb.toml`; its directory when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    pub runtime: Runtime,
    /// The port it listens on (1 or more); Plumb also sets `PORT`.
    pub port: u16,
    /// A path Plumb polls with `GET` until it answers 2xx, for a service
    /// without a probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// A key of `[databases]`; Plumb sets `DATABASE_URL`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// Whether Plumb loads its service probe; see [`Service::has_probe`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodic: Option<Vec<PeriodicWork>>,
}

impl Service {
    /// Whether Plumb loads a probe into it: never when its runtime has no
    /// probe, otherwise unless `probe` is false.
    pub fn has_probe(&self) -> bool {
        self.runtime.has_probe() && self.probe.unwrap_or(true)
    }
}

/// What a service runs on, which says which probe Plumb loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    /// Node.js, probed through `--import`.
    Node,
    /// Python, probed through a `.pth` hook.
    Python,
    /// Anything else, with no probe yet.
    Other,
}

impl Runtime {
    pub fn has_probe(self) -> bool {
        !matches!(self, Runtime::Other)
    }
}

/// Work a service does on a schedule. Settling never waits for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeriodicWork {
    /// The name the probe reports it under.
    pub name: String,
    /// How often it runs, on the world's clock.
    pub every_ms: u64,
}

/// Services that run for real in a test. Calls to any other service are
/// answered by the world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slice {
    pub services: Vec<String>,
}

/// A database Plumb runs for the services that name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    pub engine: DatabaseEngine,
    /// A directory of files applied in name order, relative to `plumb.toml`.
    pub migrations: String,
    /// The function that fills it after the migrations: a module path
    /// relative to `plumb.toml`, optionally `#name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseEngine {
    Postgres,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_has_a_probe_unless_its_runtime_has_none_or_it_says_so() {
        let mut service = Service {
            start: vec!["node".into(), "s.js".into()],
            dir: None,
            runtime: Runtime::Node,
            port: 4001,
            ready: None,
            env: None,
            database: None,
            probe: None,
            periodic: None,
        };
        assert!(service.has_probe());
        service.probe = Some(false);
        assert!(!service.has_probe());
        service.probe = None;
        service.runtime = Runtime::Other;
        assert!(!service.has_probe());
        service.probe = Some(true);
        assert!(!service.has_probe(), "other has no probe to load");
    }
}
