# Scenarios for Plumb's skills

Each skill Plumb ships for agents (`skills/<name>/SKILL.md` at the
repository's root) has a scenario here, `<name>.skill.ts`. A scripted agent
follows the skill on the checkout with a real daemon, and must reach the end
state. A skill whose steps no longer work fails its scenario.

```sh
PLUMB_BIN=$PWD/target/debug/plumb npm run skills -w @plumb/checkout
```

It needs what the checkout's suite needs.

## How the agent follows a skill

`harness/skill.ts` reads the skill's source. Its steps are the numbered
items under `## Steps`, each starting with a bold title:

```md
## Steps

1. **Find the run.** Call {{tool test.run}} and ...
2. **Compare it with its baseline.** ...
```

The scenario gives one move for each step, by its title. During a move the
agent may call only the methods that step refers to (`tool`, `param`,
`field`, `value` or `call`) and run only its `command`s. It is an ordinary
`Caller`, so `Session.fork(agent, ...)` works, as long as the step names the
methods that session uses. What a move finds it keeps (`agent.keep`), and
what a later one needs it asks for (`agent.kept`). When the skill did not
lead it there, the agent is `Stuck`. A step that does not come up in the
scenario has the reason in place of a move.

## What a scenario runs in

`harness/project.ts` makes a git repository of its own for each play: the
checkout, the TypeScript client and the service probes, with a `plumb.toml`
that names only those, and none of Plumb's crates. The files are this
repository's as they are now. `seed` changes and commits what the scenario
needs, such as a bug, once; each play gets a copy. `suites` keeps only the
suite files a scenario needs, so that its test runs are quick. The test
script there runs the suite only.

## Showing that the steps matter

`needed` lists the steps the end state cannot be reached without. The
harness plays the skill again without each of them, and that play must fall
short. List each step whose move something else depends on.

`harness/scenario.ts` has the whole interface, and `test/scenario.test.ts` a
small example.

Scenarios run one at a time, since the services' ports are fixed.
