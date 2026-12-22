//! What Plumb ships for the agents of a project that uses it, mirroring
//! `spec/skills.schema.json`. See `spec/skills.md`.

use serde::{Deserialize, Serialize};

use crate::protocol::{Capability, Method};

/// The lines that open and close the block `plumb init` manages in
/// `AGENTS.md` and `CLAUDE.md`. Each is a whole line.
pub const BLOCK_MARKERS: [&str; 2] = ["<!-- plumb:begin -->", "<!-- plumb:end -->"];

/// The front matter of a skill's source, `skills/<name>/SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillHeader {
    /// The skill's name, its folder's and its MCP prompt's.
    pub name: String,
    /// What it does and when to use it, on one line.
    pub description: String,
}

/// One subagent's source, `skills/subagents/<name>.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subagent {
    pub name: String,
    /// What it does and when to start it, on one line.
    pub description: String,
    /// Its instructions, with references as in a skill.
    pub prompt: String,
    /// The skills it is given, written out for MCP after the prompt.
    pub skills: Vec<String>,
    /// The protocol methods its host lets it call.
    pub methods: Vec<Method>,
    /// The most any of its sessions may be granted.
    pub capabilities: Vec<Capability>,
    pub started_by: StartedBy,
    /// Whether its daemon records tapes, which needs `record`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_tapes: Option<bool>,
}

/// Who may start a subagent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartedBy {
    /// An agent, on its own.
    Agent,
    /// Only a person who asks for it.
    Person,
}
