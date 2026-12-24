# Spul's own end-to-end tests

Spul climbs its own adoption ladder on its live view:

| Rung | Here | What it is |
| --- | --- | --- |
| 1: Record | `rung1/` | A stock WebdriverIO suite in BiDi mode: CSS selectors and WebdriverIO's own waits, no Spul code. Setting `SPUL_WEBDRIVER_URL=http://host:port` to Spul's WebDriver endpoint points it at Spul (the BiDi WebSocket comes from the session), so Spul records it. No probe, so its runs are declared nondeterministic, and the no-sleep lint does not apply. |
| 2: Probe | `suite/` | The same behaviour through `@spul/client`, by role and name only, with no sleeps, waits, retries or polling. |
| 3: Network tapes | `tapes/`, root `spul.toml` | With a real daemon the network is gated: the live view's code comes from `[world]` fixtures, and everything it fetches from each test's tape, so no live view server runs (see "Tapes"). |
| 4: Clock and data | root `spul.toml`, `snapshots/` | Each test runs under a virtual clock and a fixed seed, and a test that names a snapshot starts from that saved browser state instead of an empty browser (see "Snapshots"). |
| 5: Impact graph | `crates/spul-build` | Change-aware reruns of both. |

The live view also shows a run's controlled world: `suite/world.e2e.ts`
checks it on the `runs-gated` fixture run.

```
rung1/*.rung1.ts   rung 1: a stock WebdriverIO BiDi suite of the live view
suite/*.e2e.ts     rung 2: runs, events, tree and frame, network log, the world (what answered each request, the clock)
src/liveview.ts    the live view described by meaning (roles and names)
src/harness.ts     starts the daemon the suite talks to; one session per test, built from its snapshot when it names one
snapshots/*.ts     setup functions that build the browser state a test starts from
src/sim.ts         a simulated daemon over testdata/timelines, the suite's default target
src/lint.ts        the no-sleep lint; also requires each suite file's `// @live` header
src/outcome.ts     tells tool errors apart from the app's failures
src/stages.ts      the stages `npm test` runs, every one even after a failure
src/run-suite.ts   runs a suite's files for the npm scripts, whichever shell npm uses
```

## Running

```sh
npm test -w e2e                              # lint, unit tests, suite (simulated, mock and, with SPUL_BIN, a real daemon)
npm run e2e -w e2e                           # the suite only, simulated
CHROME_BIN=/path/to/chrome npm run rung1 -w e2e   # rung 1, straight to Chrome (npm test needs the browser SPUL_BROWSER names, Chrome by default)
SPUL_BROWSER=firefox SPUL_FIREFOX=/path/to/firefox SPUL_GECKODRIVER=/path/to/geckodriver npm run rung1 -w e2e   # rung 1 on Firefox
SPUL_E2E_DAEMON=mock SPUL_BIN=target/debug/spul npm run e2e -w e2e
SPUL_BIN=$PWD/target/debug/spul npm run e2e:spul -w e2e   # a real daemon in real Chrome (needs SPUL_CHROMEDRIVER),
                                             # or Firefox with SPUL_BROWSER=firefox (see CONTRIBUTING.md);
                                             # its runs land in target/spul/timelines
SPUL_RECORD_TAPES=1 SPUL_BIN=$PWD/target/debug/spul npm run e2e:spul -w e2e   # re-record e2e/tapes
SPUL_E2E_DAEMON=ws://127.0.0.1:7777 SPUL_LIVEVIEW_URL=http://127.0.0.1:7778/ npm run e2e -w e2e
node e2e/src/lint.ts e2e/suite               # the lint on its own
```

`npm test` runs every stage (lint, unit tests and the simulated suite, the
mock daemon, a real daemon, rung 1) even when an earlier one fails, then
fails if any did and names them. A live view broken early still reaches the
real daemon, whose failing tests name their first divergence.

`SPUL_E2E_DAEMON` picks what the suite talks to:

| Value | What answers | What a pass means |
| --- | --- | --- |
| `sim` (default) | `src/sim.ts`: renders the live view over `testdata/timelines` and resolves locators against its semantic outline | The live view behaves as the tests say |
| `mock` | The Rust mock protocol server (needs `SPUL_BIN`) | Every call the suite makes is well formed; the mock's answers are canned |
| `spul` | The daemon whose `test.run` runs the suite, when it is the spul at `SPUL_BIN`, or else `$SPUL_BIN up`, started in this repository (`src/daemon.ts`). Either way the root `spul.toml`'s `[world]` applies and runs land in `target/spul/timelines` (needs `SPUL_CHROMEDRIVER`) | The real thing: Spul drives Chrome over BiDi and settles on its probes. The live view's code comes from `liveview/dist` through the `[world]` fixtures, and the timelines it reads from each test's tape in `tapes/`, so no live view server runs |
| `ws://...` | A running daemon | The real thing, in Chromium |

Each suite file's header declares its one live dependency: the daemon.

### Tapes

With `spul`, the network is gated: the live view's page and scripts are
answered by fixtures from the built `liveview/dist`, and everything it
fetches (`index.json`, run files, blobs) by the test's tape,
`tapes/<test>.json`. The tapes name the live view's origin `{app}`, so they
replay wherever the view opens; the suite opens it at `http://liveview.test/`,
which nothing serves. A request no fixture or tape answers fails the test
with its name.

When the live view starts fetching something new, or `testdata/timelines`
changes, re-record: with `SPUL_RECORD_TAPES=1` the suite's daemon records
(`spec/agents.md`, "Capabilities"), the harness serves `testdata/timelines`
from a local live view server, and each test's session writes its tape when
it ends. Suite files run one at a time then, since each starts a daemon of its own when run by hand, and
a recording daemon forgets the snapshots an earlier recording saved. Review
the tape changes with the change that needed them.

### Snapshots

A test can start from a snapshot of browser state instead of an empty
browser: the root `spul.toml` names the snapshot and its setup function in
`[world.snapshots.<name>]`, and gives a test it with `snapshot = "<name>"`
in a `[[world.overrides]]` entry. The setup function, in `snapshots/`, takes
the session and the live view's URL and builds the state through the view,
as a person would. The first time a test needs a snapshot nothing has saved,
the harness runs the setup function in that session, saves the snapshot and
ends the session; the test then runs in a new session that Spul restores
from it before the view opens. Later runs restore it straight away, until
the setup module, what it imports, or the world's device, clock or seed
changes. Snapshots built while recording tapes are kept apart from replayed
ones, since the view runs at another origin. The simulated daemon reads the
same tables from `spul.toml` and keeps each session's storage itself.

Suite files take `test` from `src/harness.ts`, not `node:test`. A tool error
(`SpulToolError`, or a daemon error of kind `tool_error`, `not_implemented`,
`not_idle` or `capability_denied`) is neither a pass nor a fail, so the harness
reports it as a TODO naming the tool error. A `capability_denied` error means
the session was set up without what the test needs, not that the app failed.
Locator errors (`not_found`, `ambiguous`) are the live view's, and fail the
test.

The no-sleep lint covers the suite, the setup functions in `snapshots/` and
the helpers every suite file imports (`src/liveview.ts`, `src/harness.ts`).
