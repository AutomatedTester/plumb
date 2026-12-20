# Rules for agents working on Plumb

These rules apply to every coding agent (Claude Code, Codex and others) and
to people. [CONTRIBUTING.md](CONTRIBUTING.md) has the commands that build and
test everything; read it too.

## Commits

- Every commit is authored by David (AutomatedTester). The environment
  already sets the author and committer; do not override them with
  `git -c user.*` or repo config.
- Do not add a `Co-Authored-By:` trailer for an agent: GitHub then credits
  the agent as a co-author. Say which tool helped in the message text
  instead, for example `Written with Claude Code (Claude Opus 5.5)`.
- Test first. A change is normally two commits: `test: ...` adds a test that
  fails, then `feat: ...` or `fix: ...` makes it pass. Reviewers check that
  the test fails without the change.

## Pull requests

- Keep pull requests small and against `trunk`. CI must pass before merge.
- Contract changes (`spec/` plus the matching types in
  `crates/plumb-protocol` and `client/ts`) go in their own pull request, with
  nothing else in it, because every workstream builds on them. The schema
  tests fail until the types match, so a schema change alone will not pass
  CI. See "The spec is the source of truth" in CONTRIBUTING.md for the order
  of steps.
- Before handing a pull request over, have an independent review agent
  review it, and push fixes for what it finds.
- Bring `trunk` into a branch by merging it, not by rebasing, and do not
  force-push a branch that is under review.
- Stacked pull requests: before the pull request below yours merges and its
  branch is deleted, retarget yours to `trunk`. Otherwise GitHub can close
  yours when its base branch goes, and a closed pull request cannot be
  reopened onto a deleted base.

## Who owns what

Stay inside the paths your workstream owns. A change outside them goes to
that workstream, or in its own pull request. This table mirrors the one in
CONTRIBUTING.md; change both together.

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
| `crates/plumb-world` | World control: the gated network and tapes (`gate`, `glob`, `host`, `tape`, `network`, `drift`), and browser state and device (`context`, `device`, `snapshot`) |
| `crates/plumb-diverge` | P4 first divergence |

## End-to-end suite (`e2e/`)

See [e2e/README.md](e2e/README.md) for how to run it.

- Find elements by role and accessible name only, never by CSS selector,
  XPath, test id or test handle.
- No sleeps, waits, retries or polling. Plumb tells the test when the app is
  settled. `e2e/src/lint.ts` enforces this for `e2e/suite/` and the helpers
  every suite file imports (`src/liveview.ts`, `src/harness.ts`); run it with
  `npm run lint -w e2e`.
- Every suite file opens with a `// @live <dependency>: <why>` header that
  names its one live dependency, for example `// @live plumb-daemon: ...`.
  The lint checks for it.
- Suite files take `test` from `e2e/src/harness.ts`, not `node:test`.
- A tool error (`PlumbToolError`, or a daemon error of kind `tool_error`,
  `not_implemented` or `not_idle`) is never a pass or a fail. The harness
  reports it as a TODO. Every other error is the app's and fails the test:
  locator errors (`not_found`, `ambiguous`), `not_actionable`, and failed
  actions or assertions (`PlumbFailure`).
