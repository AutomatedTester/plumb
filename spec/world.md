# The world contract

A test's world is everything outside the app's code that can change what
it does: the network, the clock, randomness, the device and the browser's
stored state. Phase 2 controls it. The shapes are in
[`world.schema.json`](world.schema.json) (the `[world]` table and tapes),
[`timeline.schema.json`](timeline.schema.json) (network and clock events)
and [`protocol.schema.json`](protocol.schema.json) (clock and snapshot
methods); the names below are their `$defs`.

## The `[world]` table

`plumb.toml`'s `[world]` table (`World`) declares the world. Zero config
is still the default: with no `[world]` table nothing is controlled, as in
phase 1, and every run declares its nondeterminism. With the table, every
field has a default that controls its part of the world:

| Field | Default | Means |
| --- | --- | --- |
| `network` | `gated` | Every request is answered by a fixture, a tape or a pass-through host. |
| `fixtures` | none | Canned answers, by name. |
| `tapes.dir` | `tapes` | Where a package keeps its tapes. |
| `pass_through` | none | Hosts that reach the real network. |
| `polls` | none | Requests that are periodic work. |
| `clock.mode` | `virtual` | Time moves only on `clock.advance`. |
| `clock.start` | `2000-01-01T00:00:00Z` | The virtual clock's first wall time. |
| `seed` | `0` | The seed for `Math.random` and `crypto.getRandomValues`. |
| `device` | the browser's | Locale, time zone and viewport. |
| `snapshots` | none | Named snapshots and the setup functions that build them. |
| `snapshot` | none | The snapshot each test starts from. |
| `overrides` | none | Per-test changes. |

Times are RFC 3339 strings. In TOML, quote them: a bare TOML datetime is
not a string and is rejected.

### Answering a request

With `network = "gated"`, the network layer answers each request in this
order:

1. A fixture whose `match` fits. `method`, when given, compares without
   regard to case. `url` is a glob over the whole URL, where `*` matches any
   run of characters (including `/` and `?`) and nothing else is special.
   When several fixtures fit, the one whose glob has the most characters
   that are not `*` wins; a tie is a tool error.
2. The test's tape, in replay: the first entry not yet used with the same
   method and URL.
3. A `pass_through` host: the request goes to the real network, and the run
   declares it as nondeterminism.
4. Otherwise the request is refused. It is recorded as a `refused` network
   event naming its method and URL, and the test fails with that name. A
   refused request is the app's failure, never a hang and never a tool
   error.

`polls` declares periodic work: settling never waits for a matching
request, and divergence does not count them. A poll still needs an answer
from the list above.

### Tapes

A test's tape is `<package>/<tapes.dir>/<suite>/<test>.json`, where
`<package>` is the directory of the package that owns the test (such as
`e2e`), `<suite>` is the suite file's name without its extension, and
`<test>` is the test's name with each character outside `A-Za-z0-9._-`
replaced by `-`. The build graph hashes tapes as their package's inputs, so
a re-recorded tape is reviewed with the test change that needed it.

A tape (`Tape`) lists its exchanges in the order they were recorded. A body
is UTF-8 text unless `encoding` is `base64`. Record mode runs the test once
with every request passed through and writes the tape. The nightly drift job
replays each tape's requests against the real source and reports a response
whose shape changed.

### Overrides

`overrides` is a list of per-test changes (`WorldOverride`). Each applies to
the tests whose names match its `tests` glob, in the order listed, on top of
the table: a later value wins field by field, `fixtures` merge by name, and
`pass_through` and `polls` replace the list. `network` and `snapshots` hold
for the whole repository and cannot be overridden.

### Snapshots

`snapshots` names each snapshot and its setup function: a module path
relative to `plumb.toml`, then optionally `#` and an export name (the
default export when absent). The setup function builds the browser state
(cookies, storage and IndexedDB) from an empty user context. The build graph
hashes the module and what it imports, and the snapshot's id is derived from
that hash, so a changed setup function re-runs exactly the tests that start
from it.

A snapshot's key (`SnapshotKey` in `protocol.schema.json`) is its name, its
`setup` as written in `[world]`, and `inputs`: the dependency hash the build
graph gives the setup function together with the test's device settings.
Its id is `sha256:` and the hex SHA-256 of the UTF-8 text

```
plumb.snapshot.v1\n<name>\n<setup>\n<inputs>
```

with no newline at the end. For example, the key
`{"name": "two-runs-one-failed", "setup": "e2e/snapshots/runs.ts#twoRunsOneFailed", "inputs": "sha256:abab…ab"}`
(`ab` 32 times) has the id
`sha256:036a6c215f2fcce01f7c205e7807e42b41f08ec68c0caaa88c6829cc0cfef6fa`.
`snapshot.save` stores the session's browser state under that id;
`snapshot.restore` puts it back into a fresh user context before the app
opens, and answers `not_found` (next: `snapshot.save`) for an id nothing
has saved. Phase 2 snapshots browser state only; server state comes from
tapes.

## Changing it

The `[world]` table, the tape format and the event bodies change only in a
contract pull request, with the schema, the Rust types in
`crates/plumb-protocol` and the TypeScript types in `client/ts` together.
