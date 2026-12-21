//! The `[components]` table of `plumb.toml`, mirroring
//! `spec/components.schema.json`. See `spec/components.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The table, as it sits in `plumb.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<BTreeMap<String, Component>>,
}

/// One component that `component.mount` can mount alone in a harness page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    /// The file that exports it, relative to `plumb.toml`.
    pub module: String,
    /// The export's name; `default` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<String>,
    /// A module whose `mount(root, component, props)` mounts it.
    pub harness: String,
    /// Stylesheets the harness page loads before mounting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css: Option<Vec<String>>,
    /// The test files that mount it; they run as the component's node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<Vec<String>>,
}

impl Component {
    /// The name of the export to mount.
    pub fn export_name(&self) -> &str {
        self.export.as_deref().unwrap_or("default")
    }
}
