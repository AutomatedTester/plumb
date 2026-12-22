// What Plumb ships for the agents of a project that uses it, mirroring
// spec/skills.schema.json. See spec/skills.md.
import type { Capability, Method } from "./protocol.ts";

/** The lines that open and close the block plumb init manages in AGENTS.md
 * and CLAUDE.md. Each is a whole line. */
export const BLOCK_MARKERS = ["<!-- plumb:begin -->", "<!-- plumb:end -->"] as const;

/** The front matter of a skill's source, skills/<name>/SKILL.md. */
export interface SkillHeader {
  /** The skill's name, its folder's and its MCP prompt's. */
  name: string;
  /** What it does and when to use it, on one line. */
  description: string;
}

/** One subagent's source, skills/subagents/<name>.toml. */
export interface Subagent {
  name: string;
  /** What it does and when to start it, on one line. */
  description: string;
  /** Its instructions, with references as in a skill. */
  prompt: string;
  /** The skills it is given, written out for MCP after the prompt. */
  skills: string[];
  /** The protocol methods its host lets it call. */
  methods: Method[];
  /** The most any of its sessions may be granted. */
  capabilities: Capability[];
  /** Whether an agent may start it, or only a person who asks for it. */
  started_by: "agent" | "person";
  /** Whether its daemon records tapes, which needs record. */
  record_tapes?: boolean;
}
