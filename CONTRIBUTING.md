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

Contract changes go in their own small pull request, because all other
work builds on them.

## Running everything

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build -p plumb

npm ci
npm run typecheck
npm run build
./target/debug/plumb build py:checkout-pricing   # the checkout's pricing service, which its npm tests run
PLUMB_BIN=$PWD/target/debug/plumb npm test
```

Or let Plumb do it, as CI does: build `plumb` with cargo (CI builds it with
`--release`), then

```sh
PLUMB_BIN=$PWD/target/debug/plumb ./target/debug/plumb ci
```

`plumb ci` builds every Cargo, npm and Python target, runs every test, then
runs the static checks: `cargo fmt --check`, clippy with warnings denied,
doctests (nextest skips them), each npm package's `typecheck` script and
`python -m compileall` over each Python project. A Python project is any
directory whose `pyproject.toml` has a `[project]` table; Plumb builds it
the way Python projects are built, with no `package.json`: a virtual
environment at `.venv` in the project (`PLUMB_PYTHON` picks the interpreter
that creates it), `pip install -e '.[test]'` (only the requirements, for a
project with no `[build-system]`), and its tests run with pytest, which is
installed there when the project does not require it. `plumb test`
runs them too; `plumb test --affected` and `--filter` leave them out.
`--filter` keeps the targets whose id contains its text: several with commas
between them, less those of a term that starts with `!`. A filter of only
such terms, such as `!cargo:`, keeps everything else, the static checks
included, so `plumb ci --filter` can split the work between machines and
leave nothing out. It
records the run as a timeline under `target/plumb/timelines`. With
`PLUMB_TIMINGS=1` it also logs how long each cargo, npm and Python command took,
as CI does.
`plumb test --affected` skips tests whose dependency hash has not changed
since they last passed. It runs tests that need no world before those that
drive an app in it, and skips those of the second kind, as `blocked`, that
depend on something whose tests failed among the first. `plumb query <run>` prints a run's events.
`plumb diverge <run>` compares a run with its baseline (`--baseline`, or
the last passing run of the same test at the nearest ancestor commit) and
prints the first event that differs, in one line. A run records its commit
only when no tracked file had changed, and the default baseline also needs
the run to record its test. When Plumb opens the repo (at most once an hour), it
prunes what divergence no longer needs and is over a day old: passes of a
test at a commit behind the last two, and blobs no remaining run names,
such as bodies a `timeline.diverge` reply stored to fit its budget.

`plumb view` serves the live view of those runs (including runs still going)
at http://127.0.0.1:7778/; build it first with `npm run build -w liveview`.

With `PLUMB_CHROMEDRIVER` set (see the browser tests), the daemon also runs
browser sessions in real Chrome over WebDriver BiDi, and
`PLUMB_BIN=$PWD/target/debug/plumb npm run e2e:plumb -w e2e` runs the e2e
suite through it.

CI runs `plumb ci` once on Chrome and once on Firefox, both on Linux, each
split with `--filter` into jobs that run side by side: the Rust tests, the
skills' scenarios, and everything else. `.github/workflows/ci.yml` lists the
parts. A pull request that does not touch the skills or their scenarios
leaves out the plays with a step cut out, which run each night. A smaller macOS job runs `plumb test --filter plumb-act` in real Chrome,
because typing selects a field's text with Command+A on a Mac.

### Plumb on Plumb, as you write

`plumb watch` hashes the build graph every half second (`--interval MS`
changes that). When a hash moves, it sends the changed targets and their
dependents to the daemon as a build, then, if they built, runs the affected
tests. The first step builds everything. Each build and each test is a run
the daemon records, so it can be read back with `plumb query <run>` while
you keep editing.

Keep one daemon up and point watch at it:

```sh
cargo build -p plumb
cp target/debug/plumb target/plumb-daemon   # watch rebuilds target/debug/plumb
export PLUMB_BIN=$PWD/target/debug/plumb    # the client's tests drive it
./target/plumb-daemon up --listen 127.0.0.1:7777 &
./target/debug/plumb watch --daemon ws://127.0.0.1:7777
```

The daemon keeps running the Plumb it started with; the tests always use
the freshly built `target/debug/plumb`. To pick up changes to the daemon
itself, copy the binary again and restart the daemon, then watch: when its
daemon goes away, watch stops with exit code 3. Without `--daemon`, `plumb watch` runs its own daemon
for as long as it runs. Runs are kept under `target/plumb/timelines`.

A component's tests (`[components]` in `plumb.toml`, see
`spec/components.md`) rerun when the component, its harness or its tests
change, and a component mounted in a session still open on the daemon is
remounted there with its props as soon as its harness page rebuilds.

A test that failed reruns on every change until it passes. A build that
fails, or that Plumb could not run (a tool error), skips the tests until the
next edit. Stop watch with Ctrl-C.

### Every method from the command line

`plumb <noun> <verb>` calls any protocol method: `plumb session new`,
`plumb tree get --session s-1 --max-bytes 4096`, `plumb timeline diverge
--run r-1`. Each top-level param is an option with `_` read as `-`; text
params take the text, numbers and objects or arrays take JSON
(`--capabilities '["fork"]'`). `--json` prints the result, or the
protocol's error, as JSON on stdout, for agents and scripts; `--help`
lists a method's options from the schema. An error report lists the
values that would have worked (`choices`), the elements a locator matched
(`candidate`) and each next call as a command to run, with why. The short
commands (`plumb test`, `plumb build`, `plumb diverge`, `plumb gaps`) keep
their meaning when no verb follows, so `plumb build run` is `build.run`, not
a build of a target named `run`.

### Plumb for agents: `plumb mcp`

`plumb mcp` serves MCP on stdin and stdout, for an agent host to start as a
stdio server (command `plumb`, args `["mcp"]`). It has one tool per protocol
method, named as spec/agents.md says (`session.new` is `session_new`), with
input and output schemas generated from `spec/protocol.schema.json`, so a
new method needs no change in `crates/plumb-mcp`. Each call is forwarded to
the daemon `--daemon` names (without it, one it starts for itself), which
checks params and capabilities and cuts replies to `max_bytes`; an error
comes back whole as a tool error, with its next calls. What a reply cut is
the resource `plumb://handle/<handle>`, read through `handle.read`. Each
skill in `skills/` is a prompt.
For the daemon it starts itself, `--capabilities` caps what any session may
be granted and `--record-tapes` records tapes, as for `plumb up`; the daemons
that daemon's test scripts start inherit both (spec/agents.md,
"Capabilities").

### Skills for agents

`skills/` holds what Plumb teaches the agents of a project that uses it, in
the form [spec/skills.md](spec/skills.md) fixes: a folder with a `SKILL.md`
for each skill, and the block for a project's AGENTS.md. They name methods
and params only through references, such as `{{tool session.fork}}`, which
`crates/plumb-skills` checks against the schema and writes out. To see what is
wrong with one, by file and line:

```sh
cargo test -p plumb-skills
cargo test -p plumb skills    # the plumb commands they name
```

`plumb init` writes them into the repository it runs in, and `plumb init
--check` says whether they are up to date.

This repository uses them too. After a change in `skills/`, write them out
again and commit the result with it; CI fails when they differ:

```sh
cargo build -p plumb
./target/debug/plumb init
```

`plumb init` keeps a skill file that was edited by hand. Delete that file and
run it again to have Plumb's back.

A new skill or subagent file is picked up by itself. Renaming a method or a
param fails these tests until the skills that use it follow, in the same pull
request.

### Browser tests

The browser tests drive a real headless browser over WebDriver BiDi:
Chrome by default, or Firefox with `PLUMB_BROWSER=firefox`.

- Chrome runs through chromedriver, whose major version must match
  Chrome's. The tests look for `chromedriver` on `PATH`, or take
  `PLUMB_CHROMEDRIVER`, `PLUMB_CHROME` and `PLUMB_CHROME_ARGS` (for example
  `--no-sandbox` in a container).
- Firefox speaks BiDi itself, so Plumb starts it directly with its BiDi
  server on. The tests look for `firefox` on `PATH`, or take
  `PLUMB_FIREFOX` and `PLUMB_FIREFOX_ARGS`. Clients that start their session
  over classic WebDriver HTTP (WebdriverIO, say) also need geckodriver:
  `geckodriver` on `PATH`, or `PLUMB_GECKODRIVER`.

Without the browser they skip, except in CI, where `PLUMB_REQUIRE_BROWSER=1`
makes them fail instead.
The WebdriverIO check also needs `npm ci --prefix crates/plumb-browser/tests/wdio`.

## Who owns what

| Path | Area |
| --- | --- |
| `spec/`, `crates/plumb-protocol` | Contracts |
| `crates/plumb-daemon`, `crates/plumb` | Daemon, protocol server, CLI |
| `crates/plumb-timeline` | Timeline store and queries |
| `crates/plumb-browser` | Browser driver and BiDi endpoint |
| `crates/plumb-semantic`, `probe/web` (tree) | Semantic model for web |
| `crates/plumb-act`, `probe/web` (idle) | Settling, actions, assertions |
| `crates/plumb-build` | Build driver and hashed graph |
| `liveview`, `client/ts`, `e2e`, `testdata` | Live view, client, e2e suite |
| `crates/plumb-engine`, `.github/workflows` | Integration: the wired engine and CI |
| `crates/plumb-diverge` | First divergence |
| `crates/plumb-world` | World control: the gated network and tapes (`gate`, `glob`, `host`, `tape`, `network`, `drift`, and `services` between services), and browser state and device (`context`, `device`, `snapshot`) |
| `examples/checkout` | Reference app: a cart service in Node.js, a pricing service in Python, Postgres, a job queue and a web client |
| `probe/node`, `probe/python`, `probe/conformance` | Service probes for Node.js and Python, and their shared conformance suite |
| `crates/plumb-service` | Services: starting them, warm reset, slices and template database clones |
| `crates/plumb-gaps` | Changed code no test checks: corrupting functions in a copy of the repository |
| `crates/plumb-mcp` | MCP server: one tool per protocol method |
| `skills`, `crates/plumb-skills` | Agent skills: the skills, subagents and AGENTS.md block Plumb ships, and what checks and writes them out |
| `.agents`, `.claude`, the block in `AGENTS.md` | Written by `plumb init` from `skills`: change them there, then run it again |

Stubs answer with a `not_implemented` tool error until the crate that
owns them replaces them. A tool error is never a pass or a fail.
