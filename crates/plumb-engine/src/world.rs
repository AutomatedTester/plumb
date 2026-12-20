//! The `[world]` table of `plumb.toml` (see `spec/world.md`), as the engine
//! reads it at startup. Today only the clock and the seed are used; the
//! network, device and snapshots are read but not yet applied.

use std::path::Path;

use plumb_act::wall_ms;
use plumb_protocol::{
    timeline::ClockMode,
    tool::{ToolError, ToolResult},
    world::{World, DEFAULT_CLOCK_START},
};
use serde::Deserialize;

/// `plumb.toml`, for the tables the engine reads. Other tables belong to
/// other parts of Plumb (`[build]` to the build driver) and are ignored.
#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    world: Option<World>,
}

/// The `[world]` table of the repository at `root`, or `None` when there
/// is no `plumb.toml` or it has no `[world]`. A `plumb.toml` that cannot be
/// read, or a `[world]` that does not match `spec/world.schema.json`, is a
/// tool error.
pub fn load(root: &Path) -> ToolResult<Option<World>> {
    let path = root.join("plumb.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ToolError::Internal(format!(
                "cannot read {}: {e}",
                path.display()
            )))
        }
    };
    let config: Config =
        toml::from_str(&text).map_err(|e| ToolError::Internal(format!("bad plumb.toml: {e}")))?;
    Ok(config.world)
}

/// A virtual clock as `[world]` declares it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ClockConfig {
    /// `clock.start`, as written.
    pub wall: String,
    /// `clock.start` as a `Date.now` value.
    pub start_ms: f64,
    pub seed: u32,
}

/// The virtual clock `world` runs sessions on, or `None` when time is
/// real: there is no `[world]`, or its `clock.mode` is `real`. A
/// `clock.start` that is not an RFC 3339 time is a tool error.
///
/// Overrides are not applied: a session does not know which test it runs.
pub(crate) fn clock(world: Option<&World>) -> ToolResult<Option<ClockConfig>> {
    let Some(world) = world else {
        return Ok(None);
    };
    let decl = world.clock.clone().unwrap_or_default();
    if decl.mode == Some(ClockMode::Real) {
        return Ok(None);
    }
    let wall = decl
        .start
        .unwrap_or_else(|| DEFAULT_CLOCK_START.to_string());
    let start_ms = wall_ms(&wall).ok_or_else(|| {
        ToolError::Internal(format!(
            "plumb.toml: [world] clock.start {wall:?} is not an RFC 3339 time, such as {DEFAULT_CLOCK_START}"
        ))
    })?;
    Ok(Some(ClockConfig {
        wall,
        start_ms,
        seed: world.seed.unwrap_or(0),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(toml: &str) -> World {
        toml::from_str::<Config>(toml).unwrap().world.unwrap()
    }

    #[test]
    fn a_world_with_no_clock_runs_a_virtual_one_from_the_defaults() {
        let clock = clock(Some(&world("[world]\n"))).unwrap().unwrap();
        assert_eq!(clock.wall, DEFAULT_CLOCK_START);
        assert_eq!(clock.start_ms, 946_684_800_000.0);
        assert_eq!(clock.seed, 0);
    }

    #[test]
    fn a_real_clock_or_no_world_is_not_virtual() {
        assert_eq!(clock(None).unwrap(), None);
        let real = world("[world]\nclock = { mode = \"real\" }\n");
        assert_eq!(clock(Some(&real)).unwrap(), None);
    }

    #[test]
    fn no_plumb_toml_means_no_world() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        std::fs::write(dir.path().join("plumb.toml"), "[build]\n").unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
    }
}
