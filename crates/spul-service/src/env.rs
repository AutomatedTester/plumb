//! The environment Spul gives each service it starts (`spec/services.md`,
//! "What Spul sets in a service"): the service's own `env`, then `PORT`,
//! `DATABASE_URL`, a `SPUL_SERVICE_<NAME>_URL` for each other service,
//! and, for a service with a probe, the probe's variables and the
//! `NODE_OPTIONS` or `PYTHONPATH` that load it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use spul_protocol::services::Runtime;
use spul_protocol::tool::{ToolError, ToolResult};

use crate::plan::Planned;
use crate::token::TokenKey;

/// A name as it appears in an environment variable: upper-cased, with `-`
/// read as `_`.
pub fn env_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c == '-' {
                '_'
            } else {
                c.to_ascii_uppercase()
            }
        })
        .collect()
}

/// How probes are loaded and admitted in one session.
#[derive(Debug, Clone)]
pub struct Probes {
    pub load: ProbeLoad,
    /// Signs each service's token.
    pub key: TokenKey,
    /// The session the tokens are for.
    pub session: String,
}

/// Where the probes are, and where they connect.
#[derive(Debug, Clone)]
pub struct ProbeLoad {
    /// The daemon's WebSocket URL for service probes (`SPUL_PROBE_URL`).
    pub url: String,
    /// The Node.js probe's entry, `probe/node/dist/probe.js`.
    pub node: PathBuf,
    /// The Python probe's directory, `probe/python/src`.
    pub python: PathBuf,
}

/// What the variables are made from.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// For each service, the URL that reaches it through the world.
    pub service_urls: BTreeMap<String, String>,
    /// For each database, its URL.
    pub database_urls: BTreeMap<String, String>,
    /// How probes load; `None` loads none.
    pub probe: Option<Probes>,
    /// The values Spul's own process has for `NODE_OPTIONS` and
    /// `PYTHONPATH`, which a probe's are added to.
    pub inherited: BTreeMap<String, String>,
}

impl Environment {
    /// Loads probes from `load`, admitting each with a token `key` signs
    /// for `session`.
    pub fn with_probe(
        mut self,
        load: ProbeLoad,
        key: TokenKey,
        session: impl Into<String>,
    ) -> Self {
        self.probe = Some(Probes {
            load,
            key,
            session: session.into(),
        });
        self
    }

    /// The variables to set in `planned`, on top of Spul's own
    /// environment (less what [`crate::run::start`] removes from it). A
    /// database with no URL here is a tool error.
    pub fn for_service(&self, planned: &Planned) -> ToolResult<BTreeMap<String, String>> {
        let service = &planned.service;
        let mut vars: BTreeMap<String, String> = service.env.clone().unwrap_or_default();
        vars.insert("PORT".into(), service.port.to_string());
        if let Some(db) = &service.database {
            let url = self.database_urls.get(db).ok_or_else(|| {
                ToolError::Internal(format!(
                    "service {} needs database {db}, which has no URL",
                    planned.name
                ))
            })?;
            vars.insert("DATABASE_URL".into(), url.clone());
        }
        for (name, url) in &self.service_urls {
            if name != &planned.name {
                vars.insert(format!("SPUL_SERVICE_{}_URL", env_name(name)), url.clone());
            }
        }
        if let (true, Some(Probes { load, key, session })) = (service.has_probe(), &self.probe) {
            vars.insert("SPUL_PROBE_URL".into(), load.url.clone());
            vars.insert("SPUL_PROBE_TOKEN".into(), key.sign(session, &planned.name));
            vars.insert("SPUL_SERVICE".into(), planned.name.clone());
            match service.runtime {
                Runtime::Node => {
                    let import = load.node.to_string_lossy();
                    // On Windows, Node.js imports a file only by its URL.
                    let import = if cfg!(windows) {
                        let path = import.trim_start_matches(r"\\?\").replace('\\', "/");
                        format!("--import=file:///{}", path.replace(' ', "%20"))
                    } else {
                        format!("--import={}", node_quote(&import))
                    };
                    let options = match self
                        .inherited
                        .get("NODE_OPTIONS")
                        .filter(|v| !v.trim().is_empty())
                    {
                        Some(existing) => format!("{existing} {import}"),
                        None => import,
                    };
                    vars.insert("NODE_OPTIONS".into(), options);
                }
                Runtime::Python => {
                    let dir = load.python.to_string_lossy().into_owned();
                    let path = match self.inherited.get("PYTHONPATH").filter(|v| !v.is_empty()) {
                        Some(existing) => format!("{dir}{}{existing}", path_separator()),
                        None => dir,
                    };
                    vars.insert("PYTHONPATH".into(), path);
                }
                Runtime::Other => {}
            }
        }
        Ok(vars)
    }
}

/// `NODE_OPTIONS` splits on spaces unless a value is double-quoted.
fn node_quote(path: &str) -> String {
    if path.contains([' ', '"', '\\']) {
        format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        path.to_string()
    }
}

fn path_separator() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}
