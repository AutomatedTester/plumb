//! Which services a slice runs, checked against the tables: a slice or
//! service that names a service or database not declared is a tool error,
//! as are two names that read the same in an environment variable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use spul_protocol::services::{DatabaseEngine, Service, ServicesConfig};
use spul_protocol::tool::{ToolError, ToolResult};

use crate::env::env_name;

/// One service the slice runs: its name, its table and its directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub name: String,
    pub service: Service,
    /// `dir` resolved against the directory of `spul.toml`.
    pub dir: PathBuf,
}

fn bad(message: String) -> ToolError {
    ToolError::Internal(message)
}

/// The services `slice` runs, in the slice's order, or every declared
/// service, by name, when `slice` is `None`. `root` is the directory of
/// `spul.toml`.
pub fn plan(config: &ServicesConfig, slice: Option<&str>, root: &Path) -> ToolResult<Vec<Planned>> {
    let empty = BTreeMap::new();
    let services = config.services.as_ref().unwrap_or(&empty);
    let databases = config.databases.as_ref();
    check(config)?;
    let names: Vec<String> = match slice {
        None => services.keys().cloned().collect(),
        Some(name) => {
            let slices = config.slices.as_ref();
            let slice = slices
                .and_then(|s| s.get(name))
                .ok_or_else(|| bad(format!("no slice called {name} in [slices]")))?;
            slice.services.clone()
        }
    };
    names
        .into_iter()
        .map(|name| {
            let service = services
                .get(&name)
                .ok_or_else(|| bad(format!("no service called {name} in [services]")))?;
            for db in service.databases() {
                let Some(database) = databases.and_then(|d| d.get(db)) else {
                    return Err(bad(format!(
                        "service {name} names database {db}, which [databases] does not declare"
                    )));
                };
                if database.engine == DatabaseEngine::Redis {
                    return Err(ToolError::NotImplemented("a Redis database"));
                }
                if database.variable.is_some() {
                    return Err(ToolError::NotImplemented("a database's variable"));
                }
            }
            if service.databases().len() > 1 {
                return Err(ToolError::NotImplemented(
                    "a service with several databases",
                ));
            }
            if service.workers.is_some() {
                return Err(ToolError::NotImplemented("a service's workers"));
            }
            let dir = match &service.dir {
                Some(dir) => root.join(dir),
                None => root.to_path_buf(),
            };
            Ok(Planned {
                name,
                service: service.clone(),
                dir,
            })
        })
        .collect()
}

/// The variables Spul sets, besides every `SPUL_` name, and those that
/// would undo them.
const RESERVED: [&str; 31] = [
    "PORT",
    "DATABASE_URL",
    "NODE_OPTIONS",
    "PYTHONPATH",
    "RUBYOPT",
    "RUBYLIB",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
    "NODE_USE_ENV_PROXY",
    "NODE_EXTRA_CA_CERTS",
    "SSL_CERT_FILE",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_PROTOCOL",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL",
    "OTEL_TRACES_EXPORTER",
    "OTEL_TRACES_SAMPLER",
    "OTEL_TRACES_SAMPLER_ARG",
    "OTEL_SDK_DISABLED",
    "OTEL_BSP_SCHEDULE_DELAY",
    "OTEL_BSP_MAX_EXPORT_BATCH_SIZE",
    "OTEL_METRICS_EXPORTER",
    "OTEL_LOGS_EXPORTER",
];

/// A name of a service, slice or database: lower-case letters, digits, `_`
/// and `-`, starting with a letter, and not `browser` or `spul`, which
/// name Spul's own processes.
fn check_name(name: &str) -> ToolResult<()> {
    let mut chars = name.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && name != "browser"
        && name != "spul";
    if ok {
        Ok(())
    } else {
        Err(bad(format!("{name:?} cannot name a service, slice or database: use a-z, 0-9, _ and -, starting with a letter, and not browser or spul")))
    }
}

/// Checks what the schema checks too, for tables read without it, and what
/// it cannot: names that collide once upper-cased,
/// slices naming undeclared services, and `probe = true` on a runtime with
/// no probe.
fn check(config: &ServicesConfig) -> ToolResult<()> {
    let empty = BTreeMap::new();
    let services = config.services.as_ref().unwrap_or(&empty);
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    let names = services
        .keys()
        .chain(config.slices.iter().flat_map(|s| s.keys()))
        .chain(config.databases.iter().flat_map(|d| d.keys()));
    for name in names {
        check_name(name)?;
    }
    for (name, service) in services {
        for var in service.env.iter().flat_map(|e| e.keys()) {
            if RESERVED.contains(&var.as_str()) || var.starts_with("SPUL_") {
                return Err(bad(format!(
                    "service {name}: env cannot set {var}, which is Spul's to set"
                )));
            }
        }
        if let Some(ready) = &service.ready {
            if !ready.starts_with('/') || ready.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(bad(format!(
                    "service {name}: ready must be one path starting with /, not {ready:?}"
                )));
            }
        }
        if let Some(other) = seen.insert(env_name(name), name) {
            return Err(bad(format!(
                "services {other} and {name} have the same environment name, SPUL_SERVICE_{}_URL",
                env_name(name)
            )));
        }
        if service.probe == Some(true) && !service.runtime.has_probe() {
            return Err(bad(format!(
                "service {name}: runtime other has no probe to load"
            )));
        }
        if service.start.is_empty() {
            return Err(bad(format!("service {name} has no start command")));
        }
    }
    for (slice, s) in config.slices.iter().flatten() {
        for name in &s.services {
            if !services.contains_key(name) {
                return Err(bad(format!(
                    "slice {slice} names service {name}, which [services] does not declare"
                )));
            }
        }
    }
    Ok(())
}
