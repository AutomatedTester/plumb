# The agent contract

Agents use Plumb through the same protocol as every other client: the CLI,
the live view, the TypeScript client and an MCP server are equal clients
of one set of methods. This file fixes what makes the protocol fit for an
agent: replies of a known size, errors that say what to do next, sessions
that branch and become tests, capabilities the daemon enforces, the list
of gaps a change leaves, and how MCP tools and CLI commands map onto
methods. The shapes are in [`protocol.schema.json`](protocol.schema.json);
the names below are its `$defs`.

## One method, one tool, one command

Every protocol method (`Method`) has exactly one MCP tool and exactly one
CLI command, and neither exists without a method:

- The MCP tool's name is the method's with each `.` replaced by `_`
  (`McpToolName`): `session.new` is `session_new`, `timeline.diverge` is
  `timeline_diverge`. Its input schema is the method's params definition
  (`Method`'s params `$defs` entry) and its output the result definition,
  both taken from this schema, so a new method appears in MCP, the CLI
  and the TypeScript client together.
- The CLI command is `plumb` followed by the method's name split at the
  `.`: `plumb session new`, `plumb timeline diverge`. Each top-level param
  is an option of the same name with `_` read as `-` (`--max-bytes`); an
  object or array param takes JSON. `--json` prints the method's result as
  JSON, exactly as the protocol returns it, and an error as the protocol's
  `Error`. The CLI's existing short commands (`plumb test`, `plumb build`,
  `plumb diverge`) stay as shortcuts for people.
- Large results (frames, trees, timelines) are MCP resources behind the
  protocol's handles, not inline text.

`Method::mcp_tool` and `Method::cli_command` in Rust, and `mcpToolName`
and `cliCommand` in `client/ts`, give the names; a test checks every
method maps to a distinct tool and command and back.

## Bounded replies

Every method whose reply can grow (`BoundedMethods`) takes `max_bytes`,
65536 when absent, and its reply never exceeds it. The reply reports its
size in `bytes`. Where it had to cut, it leaves a smaller form in place
(a subtree to its depth, the first events, the first items) and lists a
`Handle` for each part it left out in `handles`. `handle.read`
(`HandleReadParams`, `HandleReadResult`) returns a part by its handle, in
the shape it would have had in place, bounded and cut the same way. A
handle lasts as long as the run or session it came from; an unknown one
fails with `not_found`, whose next call is the method that gave it.

## Actionable errors

Every error (`Error`) says what kind of failure it is and lists the valid
next calls (`NextCall`), each with the params that would work where Plumb
can tell and a one-line `why`. A locator that matched several elements
lists them as `candidates`; any other value that named nothing (a test, a
run, a service, a capability) lists the values that would have as
`choices`, closest first. A tool error is never a pass or a fail.

## Capabilities

`session.new` takes the capabilities to grant (`Capability`): without
`capabilities`, all are granted, as before. With it, only those are, the
reply lists them, and a call that needs another fails with
`capability_denied` naming it. The daemon enforces them, whichever client
asked, so an MCP session has exactly the protocol's capabilities:

| Capability | Lets the session |
| --- | --- |
| `pass_through` | reach the real network through declared pass-through hosts |
| `record` | record tapes |
| `real_clock` | run on a real clock |
| `promote` | write test code with `session.promote` |
| `fork` | branch sessions from its runs with `session.fork` |

## Forking and promoting

`session.fork` (`SessionForkParams`) branches a new session from a point in
a run (a `seq`): the daemon restores the nearest snapshot at or before it
and replays the run's actions up to it, in the run's world, then hands the
session over. A forked session never has more capabilities than the
session that made the run.

`session.promote` (`SessionPromoteParams`) writes a session's actions and
assertions as a test in `client/ts` style: elements by role and name only,
no sleeps, opening with a comment that links the session's run. It needs
`promote`, and a session that used pass-through network cannot be
promoted, since its test could not replay.

## Gaps

`graph.gaps` (`GraphGapsParams`, `GraphGapsResult`) lists what a change
leaves untested, against a base commit:

- `run`: tests the change reaches in the graph, cheapest first;
- `unexercised`: new elements or transitions on affected screens that no
  test drives;
- `unverified`: changed code whose output can be corrupted on purpose
  without any selected test failing;
- `blocked`: tests not run because a contract or test they depend on
  failed first.

Each `GapFinding` has a stable id, the graph node it is about, a one-line
report and the next calls that act on it, such as `session.fork` from the
nearest snapshot for an unexercised element.

## Changing it

A method, its tool and its command change together in a contract pull
request, with the schema, the Rust types in `crates/plumb-protocol` and the
TypeScript types in `client/ts`.
