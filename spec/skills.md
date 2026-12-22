# The skills contract

Plumb ships instructions for the agents of a project that uses it: skills,
subagents, and a block in the project's AGENTS.md. This file fixes how their
sources are written, what they turn into, and what `plumb init` may touch.
The shapes are in [`skills.schema.json`](skills.schema.json); the names below
are its `$defs`. The protocol they teach is in [`agents.md`](agents.md).

## What there is

The sources live in `skills/`, and the `plumb` binary carries them:

| Source | What it is | What it becomes |
| --- | --- | --- |
| `skills/<name>/SKILL.md` | A skill, in the [Agent Skills](https://agentskills.io/specification.md) format | A skill folder, and an MCP prompt |
| `skills/subagents/<name>.toml` | A subagent (`Subagent`) | A subagent file, for a host that can hold it to its capabilities |
| `skills/agents-block.md` | The rules every agent in the project follows | The block in AGENTS.md |

| Skill | An agent uses it when |
| --- | --- |
| `plumb-run-tests` | it runs any test, or meets a tool error |
| `plumb-read-divergence` | a test went red, or its run changed on the same inputs |
| `plumb-close-gap` | a change leaves something no test checks |
| `plumb-refresh-tapes` | a tape is missing or stale, or a request was refused |
| `plumb-test-component` | a change touches one UI component |
| `plumb-probe-service` | a service in a slice runs without a probe |

A skill's source is front matter (`SkillHeader`: `name` and `description`,
each on a line of its own) and a Markdown body. The name is the folder's.
Rendered, the whole file is at most 150 lines, and the block with its
markers at most 40.

## References

A source never writes the name of a method, param, field or value of the
protocol itself. It writes a reference, which is checked against
[`protocol.schema.json`](protocol.schema.json) and written out for one of two
targets: `cli`, for an agent with a shell, or `mcp`, for one with
`plumb mcp`'s tools.

| Reference | On `cli` | On `mcp` |
| --- | --- | --- |
| `{{tool session.fork}}` | `plumb session fork` | `session_fork` |
| `{{param session.fork seq}}` | `--seq` | `seq` |
| `{{call session.fork {"run": "r-1", "seq": 41}}}` | `plumb session fork --run r-1 --seq 41` | `session_fork {"run":"r-1","seq":41}` |
| `{{field timeline.diverge first.causes}}` | `first.causes` | `first.causes` |
| `{{value Capability fork}}` | `fork` | `fork` |
| `{{command tapes check}}` | `plumb tapes check` | `plumb tapes check` |
| `{{skill plumb-close-gap}}` | `plumb-close-gap` | `plumb-close-gap` |

- `tool` names a method, and `param` one of its top-level params.
- `call` is a whole call. Its params are JSON that must be valid against the
  method's params definition. On `cli` each is an option, in the order
  written, quoted for a shell where it needs it.
- `field` is a path into the method's result, through objects and through
  the items of arrays.
- `value` is a value of an enum in the protocol's `$defs`, such as
  `ErrorKind` or `GapList`.
- `command` is a command of the CLI that is no method, with any of its
  options (`{{command gaps --unverified}}`). It is checked against the
  CLI's own definition and reads the same on both targets, so on `mcp` it
  is something to tell a person.
- `skill` names another skill in `skills/`.

A part for one target only stands between a line that is just `{{only cli}}`
or `{{only mcp}}` and a line that is just `{{end}}`. They do not nest.

Every other `{{` is an error. So is a name written out where a reference
belongs, so that renaming one in the schema fails the build until each skill
that uses it is changed:

- anywhere: a method (`session.fork`), its tool (`session_fork`) or its
  command (`plumb session fork`);
- as the whole of a code span: a param, or a value of `Capability`,
  `ErrorKind` or `GapList`;
- in a code span or a block of shell: any other command that starts with
  `plumb`.

A fenced block in a programming language (such as `ts`, `python` or `toml`)
is that language's code, where `session.end()` is the client's, and is not
checked.

## Skill files and prompts

A skill folder is written for `cli`, since every agent that reads one has a
shell. Its front matter gains `license`, and `metadata` with
`generated-by: plumb`, which marks the file as Plumb's.

`plumb mcp` serves every skill as an MCP prompt, written for `mcp`: the
prompt's name is the skill's, its description the skill's, it takes no
arguments, and `prompts/get` answers with the body as one user message. An
unknown name is JSON-RPC's invalid params (-32602). The server declares the
`prompts` capability without `listChanged`.

## Subagents

| Subagent | Job | `capabilities` | `started_by` |
| --- | --- | --- | --- |
| `plumb-flake-investigator` | Say why a run changed on the same inputs | `fork` | `agent` |
| `plumb-gap-closer` | Turn what a change left untested into promoted tests | `fork`, `promote` | `agent` |
| `plumb-tape-refresher` | Record again the tapes a person asked for | `record`, `pass_through` | `person` |

A subagent is held twice. Its host allows it only the tools of its `methods`
and reading files: no shell, no editing, and no tool of another MCP server.
And its `plumb mcp` runs its own daemon under a ceiling of its
`capabilities`, so a host that ignores the first list still cannot have a
session do more. For this `plumb mcp` takes two options of `plumb up`:

- `--capabilities LIST`: the most any session may be granted;
- `--record-tapes`: the daemon records tapes, for a subagent with
  `record_tapes`.

Both are about the daemon `plumb mcp` starts, so either one together with
`--daemon` is a bad request (exit code 2). The MCP server itself still only
forwards.

The rendered file names that server after the subagent, never `plumb`: a
host may let a subagent inherit a server the project already has, and under
the same name the uncapped one could win. It carries its skills written out
for `mcp` rather than naming the skill files, which are for a shell.

A subagent is written only for a host whose subagent files can start an MCP
server of their own. On any other it would run with its parent's
server and no ceiling, so `plumb init` leaves it out and says so.

Two limits. The ceiling holds sessions, not the code a test script or a
build runs: `test.run` and `build.run` start the project's own commands, as
the user, and a suite that starts a daemon of its own is not under this one.
A subagent has them in `methods` only where its job needs them. And
`started_by` is an instruction in the description, which no daemon can
enforce.

A world on a real clock or an open network needs more than `fork` (see
"Capabilities" in [`agents.md`](agents.md)). There the first two subagents
are answered with `capability_denied`, which they report and do not work
around.

## `plumb init`

`plumb init` writes these into the repository it runs in:

| `--agents` | Written | By default |
| --- | --- | --- |
| `agents` | The block in `AGENTS.md`, skills in `.agents/skills/` | always |
| `claude` | Skills in `.claude/skills/`, subagents in `.claude/agents/`, and a pointer in `CLAUDE.md` if that file exists | where `.claude/` exists |

`--agents` takes a comma-separated list and replaces the default. The block
in `AGENTS.md` is written whichever is chosen.

- The block is the lines from `<!-- plumb:begin -->` to `<!-- plumb:end -->`
  (`BlockMarkers`), each a whole line. A file without one has it added at the
  end; a file with one has only that block replaced. Every byte outside the
  markers stays as it was. The block's lines end as the file's do.
- A file with one marker and not the other, with the two out of order, or
  with more than one pair, is left alone and is an error (exit code 2). So
  is anything else that would lose a person's work: Plumb writes over a
  skill or subagent file only if it is marked as Plumb's, and otherwise
  names it. Nothing is written when there is any such error.
- The pointer in `CLAUDE.md` is a block with the same markers holding
  `@AGENTS.md`. It is left out where the file already has that line, or is a
  link to `AGENTS.md`.
- Running it again changes nothing. After an upgrade it rewrites what
  changed, and removes skills and subagents marked as Plumb's that Plumb no
  longer ships.
- `--check` writes nothing, lists what would change and exits 1 if anything
  would.

## Changing it

The reference forms, the shapes, the options and what `plumb init` may touch
change only in a contract pull request, with the schema, the Rust types in
`crates/plumb-protocol` and the TypeScript types in `client/ts` together. A
skill's words are not part of the contract.
