//! The `[world]` table of `plumb.toml` (see `spec/world.md`), as the engine
//! reads it at startup, and the world each session's test runs in: the
//! table with the overrides that name the test applied. The clock, the seed
//! and the device are used. The network is read but not yet applied, and
//! so is `snapshot`: a client restores the snapshot a test starts from
//! with `snapshot.restore`.

use std::{collections::BTreeMap, path::Path};

use plumb_act::wall_ms;
use plumb_protocol::{
    services::Service,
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
/// is no `plumb.toml` or it has no `[world]`.
///
/// A `[world]` that does not match `spec/world.schema.json` is a tool
/// error. A `plumb.toml` that is not TOML at all is one only if it seems to
/// have a `[world]` table: otherwise the engine starts as it would without
/// one, and the build driver reports the file when it reads its own table.
pub fn load(root: &Path) -> ToolResult<Option<World>> {
    let path = root.join("plumb.toml");
    let text = match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ToolError::Internal(format!(
                "cannot read {}: {e}",
                path.display()
            )))
        }
    };
    let table: toml::Table = match toml::from_str(&text) {
        Ok(table) => table,
        Err(_) if !mentions_world(&text) => return Ok(None),
        Err(e) => return Err(ToolError::Internal(format!("bad plumb.toml: {e}"))),
    };
    if !table.contains_key("world") {
        return Ok(None);
    }
    let config: Config = table
        .try_into()
        .map_err(|e| ToolError::Internal(format!("bad plumb.toml: [world]: {e}")))?;
    Ok(config.world)
}

/// Each service's declared periodic work, by name, from the `[services]`
/// table of the repository at `root`. Best effort: a table that cannot be
/// read declares none here, and is reported where its services start.
pub(crate) fn periodic_work(root: &Path) -> BTreeMap<String, Vec<String>> {
    #[derive(Deserialize)]
    struct Declared {
        #[serde(default)]
        services: BTreeMap<String, Service>,
    }
    let declared = std::fs::read_to_string(root.join("plumb.toml"))
        .ok()
        .and_then(|text| toml::from_str::<Declared>(&text).ok());
    let services = declared.map(|d| d.services).unwrap_or_default();
    services
        .into_iter()
        .filter_map(|(name, s)| Some((name, s.periodic?.into_iter().map(|p| p.name).collect())))
        .collect()
}

/// Whether TOML text that did not parse has a line that opens `[world]` or
/// one of its subtables, or sets a `world` key.
fn mentions_world(text: &str) -> bool {
    text.lines().map(str::trim_start).any(|line| {
        let key = match line.strip_prefix('[') {
            Some(rest) => rest.trim_start_matches('[').trim_start(),
            None => line,
        };
        key.strip_prefix("world")
            .is_some_and(|rest| rest.trim_start().starts_with([']', '.', '=']))
    })
}

/// The clock sessions run on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SessionClock {
    /// No `[world]`: time is real and the run records no clock events.
    Unset,
    /// `[world]` with `clock.mode = "real"`: time is real, and the run says
    /// so in its first clock event.
    Real,
    Virtual(ClockConfig),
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

/// The clock `world` runs sessions on: virtual unless there is no
/// `[world]` or its `clock.mode` is `real`. A `clock.start` that is not an
/// RFC 3339 time is a tool error.
///
/// Overrides are not applied here: see [`for_session`].
pub(crate) fn clock(world: Option<&World>) -> ToolResult<SessionClock> {
    let Some(world) = world else {
        return Ok(SessionClock::Unset);
    };
    let decl = world.clock.clone().unwrap_or_default();
    if decl.mode == Some(ClockMode::Real) {
        return Ok(SessionClock::Real);
    }
    let wall = decl
        .start
        .unwrap_or_else(|| DEFAULT_CLOCK_START.to_string());
    let start_ms = start_ms(&wall)?;
    Ok(SessionClock::Virtual(ClockConfig {
        wall,
        start_ms,
        seed: world.seed.unwrap_or(0),
    }))
}

/// A `clock.start` as a `Date.now` value, or a tool error naming it.
fn start_ms(wall: &str) -> ToolResult<f64> {
    wall_ms(wall).ok_or_else(|| {
        ToolError::Internal(format!(
            "plumb.toml: [world] clock.start {wall:?} is not an RFC 3339 time, such as {DEFAULT_CLOCK_START}"
        ))
    })
}

/// Checks what of `world` would otherwise fail only when a session starts:
/// its clock, its clock start even under a real clock, and each override's
/// clock start.
pub(crate) fn check(world: Option<&World>) -> ToolResult<()> {
    clock(world)?;
    // A real clock's start is unused, but an override that turns the clock
    // virtual for some tests starts it there.
    if let Some(start) = world.and_then(|w| w.clock.as_ref()?.start.as_deref()) {
        start_ms(start)?;
    }
    let overrides = world
        .and_then(|w| w.overrides.as_deref())
        .unwrap_or_default();
    for start in overrides
        .iter()
        .filter_map(|o| o.clock.as_ref()?.start.as_deref())
    {
        start_ms(start)?;
    }
    Ok(())
}

/// The world a session runs in: `world` with the overrides whose `tests`
/// glob matches the session's test applied, or none of them when the
/// session names no test.
pub(crate) fn for_session(world: Option<&World>, test: Option<&str>) -> Option<World> {
    let world = world?;
    Some(match test {
        Some(test) => plumb_world::overrides::for_test(world, test),
        None => World {
            overrides: None,
            ..world.clone()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(toml: &str) -> World {
        toml::from_str::<Config>(toml).unwrap().world.unwrap()
    }

    #[test]
    fn a_world_with_no_clock_runs_a_virtual_one_from_the_defaults() {
        let SessionClock::Virtual(clock) = clock(Some(&world("[world]\n"))).unwrap() else {
            panic!("a [world] with no clock is not virtual");
        };
        assert_eq!(clock.wall, DEFAULT_CLOCK_START);
        assert_eq!(clock.start_ms, 946_684_800_000.0);
        assert_eq!(clock.seed, 0);
    }

    #[test]
    fn a_real_clock_or_no_world_is_not_virtual() {
        assert_eq!(clock(None).unwrap(), SessionClock::Unset);
        let real = world("[world]\nclock = { mode = \"real\" }\n");
        assert_eq!(clock(Some(&real)).unwrap(), SessionClock::Real);
    }

    #[test]
    fn no_plumb_toml_means_no_world() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        std::fs::write(dir.path().join("plumb.toml"), "[build]\n").unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
    }

    #[test]
    fn a_plumb_toml_that_does_not_parse_stops_the_engine_only_if_it_has_a_world() {
        let dir = tempfile::tempdir().unwrap();
        let toml = dir.path().join("plumb.toml");
        std::fs::write(&toml, "[build\n").unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        std::fs::write(&toml, "[worldly]\n[build\n").unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        for text in [
            "[build\n[world]\n",
            "[world.fixtures.a]\nx = \n",
            "[[ world.overrides ]]\n=\n",
            "world = {\n",
        ] {
            std::fs::write(&toml, text).unwrap();
            assert!(load(dir.path()).is_err(), "{text:?}");
        }
    }

    #[test]
    fn a_world_that_does_not_match_the_schema_stops_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("plumb.toml"), "[world]\nclok = 1\n").unwrap();
        let err = load(dir.path()).unwrap_err();
        assert!(err.to_string().contains("clok"), "{err}");
    }
}
