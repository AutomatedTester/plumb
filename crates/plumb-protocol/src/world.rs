//! The world a test runs in: the `[world]` table of `plumb.toml` and the
//! tape file format. Mirrors `spec/world.schema.json`; see `spec/world.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub use crate::timeline::ClockMode;

/// The `[world]` table of `plumb.toml`. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct World {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixtures: Option<BTreeMap<String, Fixture>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tapes: Option<TapesDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_through: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polls: Option<Vec<RequestMatch>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshots: Option<BTreeMap<String, SnapshotDecl>>,
    /// The snapshot each test starts from: a key of `snapshots`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// Applied in order: a later override wins field by field, and
    /// fixtures merge by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Vec<WorldOverride>>,
}

/// Changes for the tests whose names match the glob in `tests`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldOverride {
    pub tests: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixtures: Option<BTreeMap<String, Fixture>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tapes: Option<TapesDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_through: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polls: Option<Vec<RequestMatch>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
}

/// Whether the network is gated (the default) or open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    Gated,
    Open,
}

/// Which requests a fixture answers or a poll covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestMatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// A URL glob: `*` matches any run of characters.
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    #[serde(rename = "match")]
    pub matches: RequestMatch,
    pub response: FixtureResponse,
}

/// At most one of `body`, `json` and `file`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Any JSON value, `null` included.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub json: Option<Value>,
    /// A path relative to the directory of `plumb.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// Keeps a present `null` as `Some(Value::Null)`.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapesDecl {
    /// Defaults to `tapes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockDecl {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ClockMode>,
    /// RFC 3339; defaults to 2000-01-01T00:00:00Z.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_pixel_ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotDecl {
    /// A module path relative to `plumb.toml`, optionally `#export`.
    pub setup: String,
}

/// One test's recorded traffic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tape {
    /// Always 1.
    pub version: u32,
    pub test: String,
    pub recorded_at: String,
    pub entries: Vec<TapeEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeEntry {
    pub request: TapeRequest,
    pub response: TapeResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeRequest {
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<TapeHeaders>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<BodyEncoding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeResponse {
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<TapeHeaders>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<BodyEncoding>,
}

/// How a tape body is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyEncoding {
    Utf8,
    Base64,
}

/// A tape's headers, by lower-case name.
pub type TapeHeaders = BTreeMap<String, HeaderValue>;

/// One header value, or each value of a header sent more than once (such
/// as `set-cookie`), in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HeaderValue {
    One(String),
    Many(Vec<String>),
}

/// The wall time a virtual clock starts at when `[world]` gives none.
pub const DEFAULT_CLOCK_START: &str = "2000-01-01T00:00:00Z";

/// A snapshot's `inputs`: the setup function's dependency hash folded
/// with the test's device, clock and seed, since each can change what the
/// setup function stores. `sha256:<hex>` of the lines
/// `plumb.snapshot-inputs.v1`, `setup=<hash>`, `locale=..`, `timezone=..`,
/// `viewport=<w>x<h>[@<dpr>]`, `clock=<mode>@<start>` and `seed=<n>`,
/// joined by newlines, with absent device fields empty and the clock and
/// seed at their defaults. See `spec/world.md`.
pub fn snapshot_inputs(
    setup_hash: &str,
    device: Option<&Device>,
    clock: Option<&ClockDecl>,
    seed: Option<u32>,
) -> String {
    use sha2::{Digest, Sha256};
    let device = device.cloned().unwrap_or_default();
    let viewport = device.viewport.map_or(String::new(), |v| {
        let dpr = v
            .device_pixel_ratio
            .map_or(String::new(), |d| format!("@{d}"));
        format!("{}x{}{dpr}", v.width, v.height)
    });
    let clock = clock.cloned().unwrap_or_default();
    let mode = match clock.mode.unwrap_or(ClockMode::Virtual) {
        ClockMode::Virtual => "virtual",
        ClockMode::Real => "real",
    };
    let start = clock.start.as_deref().unwrap_or(DEFAULT_CLOCK_START);
    let text = [
        "plumb.snapshot-inputs.v1".to_string(),
        format!("setup={setup_hash}"),
        format!("locale={}", device.locale.unwrap_or_default()),
        format!("timezone={}", device.timezone.unwrap_or_default()),
        format!("viewport={viewport}"),
        format!("clock={mode}@{start}"),
        format!("seed={}", seed.unwrap_or(0)),
    ]
    .join("\n");
    let hex: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}
