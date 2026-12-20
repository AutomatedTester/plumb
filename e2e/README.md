# Plumb's own end-to-end tests

Tests of the live view, driven through `@plumb/client`, using role-and-name
locators only and no sleeps, waits, retries or polling.

```
suite/*.e2e.ts     the suite: runs, events, tree and frame, network log
src/liveview.ts    the live view described by meaning (roles and names)
src/harness.ts     starts the daemon the suite talks to; one session per test
src/sim.ts         a simulated daemon over testdata/timelines (until W8)
src/lint.ts        the no-sleep lint; also requires each suite file's `// @live` header
src/outcome.ts     tells tool errors apart from the app's failures
```

## Running

```sh
npm test -w e2e                              # lint, unit tests, suite (simulated and mock)
npm run e2e -w e2e                           # the suite only, simulated
PLUMB_E2E_DAEMON=mock PLUMB_BIN=target/debug/plumb npm run e2e -w e2e
PLUMB_E2E_DAEMON=ws://127.0.0.1:7777 PLUMB_LIVEVIEW_URL=http://127.0.0.1:7778/ npm run e2e -w e2e
node e2e/src/lint.ts e2e/suite               # the lint on its own
```

`PLUMB_E2E_DAEMON` picks what the suite talks to:

| Value | What answers | What a pass means |
| --- | --- | --- |
| `sim` (default) | `src/sim.ts`: renders the live view over `testdata/timelines` and resolves locators against its semantic outline | The live view behaves as the tests say |
| `mock` | The Rust mock protocol server (needs `PLUMB_BIN`) | Every call the suite makes is well formed; the mock's answers are canned |
| `ws://...` | A running daemon (integration, W8) | The real thing, in Chromium |

Each suite file's header declares its one live dependency: the daemon.

Suite files take `test` from `src/harness.ts`, not `node:test`. A tool error
(`PlumbToolError`, or a daemon error of kind `tool_error`, `not_implemented` or
`not_idle`) is neither a pass nor a fail, so the harness reports it as a TODO
naming the tool error. Locator errors (`not_found`, `ambiguous`) are the live
view's, and fail the test.

The no-sleep lint covers the suite and the helpers every suite file imports
(`src/liveview.ts`, `src/harness.ts`).
