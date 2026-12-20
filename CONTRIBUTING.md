# Contributing to Plumb

## Test first

Every behaviour lands with its test written first. A typical change is two
commits: `test: ...` adds a failing test, then `feat: ...` or `fix: ...`
makes it pass. Reviewers check that the test fails without the change.

## The spec is the source of truth

`spec/protocol.schema.json` and `spec/timeline.schema.json` define every
message. To change the protocol:

1. Change the schema and add or update an example in `spec/examples/`
   (and a rejected one in `spec/examples/invalid/` where it helps).
2. Run the tests: the Rust round-trip tests and the TypeScript schema tests
   fail until the types in `crates/plumb-protocol` and `client/ts` match.
3. Update the types.

Contract changes go in their own small pull request, because every
workstream builds on them.

## Running everything

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build -p plumb

npm ci
npm run typecheck
npm run build
PLUMB_BIN=$PWD/target/debug/plumb npm test
```

Or let Plumb do it, as CI does: build `plumb` with cargo, then

```sh
PLUMB_BIN=$PWD/target/debug/plumb ./target/debug/plumb ci
```

`plumb ci` builds every Cargo and npm target, runs every test, and records
the run as a timeline under `target/plumb/timelines`. `plumb test --affected`
skips tests whose dependency hash has not changed since they last passed,
and `plumb query <run>` prints a run's events. `plumb view` serves the live
view of those runs (including runs still going) at http://127.0.0.1:7778/;
build it first with `npm run build -w liveview`.

With `PLUMB_CHROMEDRIVER` set (see the browser tests), the daemon also runs
browser sessions in real Chrome over WebDriver BiDi, and
`PLUMB_BIN=$PWD/target/debug/plumb npm run e2e:plumb -w e2e` runs the e2e
suite through it.

### Browser tests

The `plumb-browser` tests drive a real headless Chrome through chromedriver,
whose major version must match Chrome's. They look for `chromedriver` on
`PATH`, or take `PLUMB_CHROMEDRIVER`, `PLUMB_CHROME` and `PLUMB_CHROME_ARGS`
(for example `--no-sandbox` in a container). Without a chromedriver they
skip, except in CI, where `PLUMB_REQUIRE_BROWSER=1` makes them fail instead.
The WebdriverIO check also needs `npm ci --prefix crates/plumb-browser/tests/wdio`.

## Who owns what

| Path | Workstream |
| --- | --- |
| `spec/`, `crates/plumb-protocol` | W0 (contracts) |
| `crates/plumb-daemon`, `crates/plumb` | W1 daemon, protocol server, CLI |
| `crates/plumb-timeline` | W2 timeline store and queries |
| `crates/plumb-browser` | W3 browser driver and BiDi endpoint |
| `crates/plumb-semantic`, `probe/web` (tree) | W4 semantic model for web |
| `crates/plumb-act`, `probe/web` (idle) | W5 settling, actions, assertions |
| `crates/plumb-build` | W6 build driver and hashed graph |
| `liveview`, `client/ts`, `e2e`, `testdata` | W7 live view, client, e2e suite |
| `crates/plumb-engine`, `.github/workflows` | W8 integration: the wired engine and CI |

Stubs answer with a `not_implemented` tool error until their workstream
replaces them. A tool error is never a pass or a fail.
