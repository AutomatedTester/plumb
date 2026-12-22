//! Plumb's MCP server: every protocol method as one MCP tool, served over
//! stdio (newline-delimited JSON-RPC 2.0).
//!
//! The server only forwards. Each tool call becomes one protocol call on a
//! [`Backend`], normally a daemon, which validates params, enforces
//! capabilities and cuts replies to their byte budget. The tools come from
//! `spec/protocol.schema.json` (see [`schema`]), so a new method appears
//! here with no change to this crate. What a bounded reply cut is an MCP
//! resource behind its handle, `plumb://handle/<handle>`, read through
//! `handle.read`. The skills Plumb ships are its prompts. See `spec/agents.md`, "One method, one tool, one command".

pub mod schema;
mod server;

pub use server::{serve, Backend, HANDLE_URI};
