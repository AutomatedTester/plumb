// The scripted agent of harness/skill.ts: it does what a skill's steps say
// and nothing they do not, so a skill that leaves something out fails.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { Caller } from "../../../client/ts/src/index.ts";
import { Agent, parseSkill, play, Stuck, withoutStep, type Moves } from "../harness/skill.ts";

const SKILL = `---
name: plumb-sample
description: A sample. Use it in tests.
---

# A sample

Call {{tool graph.gaps}} never.

## Steps

1. **Run the tests.** Call {{call test.run {"selection": "affected"}}} and
   keep the run.

   \`\`\`sh
   1. **Not a step.** {{call session.fork {"run": "<run>", "seq": "<seq>"}}}
   \`\`\`

2. **Compare it.** {{tool timeline.diverge}} takes it as
   {{param timeline.diverge run}}; {{field handle.read value}} has the rest.
{{only mcp}}
   Ask {{tool tree.get}} too.
{{end}}
3. **Check the tapes.** Run {{command tapes check <path>}}.

## What never to do

1. Call {{tool build.run}}.
`;

/** Answers every call with its method's name. */
class Echo implements Caller {
  readonly calls: string[] = [];
  call(method: string): Promise<any> {
    this.calls.push(method);
    return Promise.resolve(method);
  }
}

test("a skill's steps are its numbered items, with what each one names", () => {
  const steps = parseSkill(SKILL);
  assert.deepEqual(steps.map((s) => s.title), ["Run the tests", "Compare it", "Check the tapes"]);
  assert.deepEqual(steps.map((s) => [...s.methods]), [["test.run", "session.fork"], ["timeline.diverge", "handle.read"], []]);
  assert.deepEqual(steps.map((s) => s.commands), [[], [], ["tapes check <path>"]]);
});

test("a step without a title, and a skill without steps, are errors", () => {
  assert.throws(() => parseSkill("## Steps\n\n1. Run them.\n"), /bold title/);
  assert.throws(() => parseSkill("# A skill\n"), /"## Steps"/);
  assert.throws(() => parseSkill("## Steps\n\n1. **A.** x\n2. **A.** y\n"), /two steps called "A"/);
});

test("a step cut out leaves the others as they were", () => {
  const cut = withoutStep(SKILL, "Compare it");
  assert.deepEqual(parseSkill(cut).map((s) => s.title), ["Run the tests", "Check the tapes"]);
  assert.match(cut, /What never to do/);
  assert.throws(() => withoutStep(SKILL, "Dance"), /no step "Dance"/);
});

test("the agent plays each step's move in order, with what it kept from the ones before", async () => {
  const daemon = new Echo();
  const agent = new Agent(daemon);
  await play(SKILL, {
    "Run the tests": async (a) => a.keep("run", await a.call("test.run", { selection: "affected" })),
    "Compare it": async (a) => {
      await a.call("timeline.diverge", { run: a.kept("run") });
    },
    "Check the tapes": "this scenario has none",
  }, agent);
  assert.deepEqual(daemon.calls, ["test.run", "timeline.diverge"]);
});

test("the agent is stuck on a method its step does not name, and on what no step gave it", async () => {
  const daemon = new Echo();
  const rest: Moves = { "Compare it": "not needed", "Check the tapes": "not needed" };
  // Named by the prose around the steps, by another step, and for MCP only.
  for (const method of ["graph.gaps", "timeline.diverge", "tree.get", "session.new"] as const) {
    const moves: Moves = { ...rest, "Run the tests": async (a) => void (await a.call(method, {} as never)) };
    await assert.rejects(play(SKILL, moves, new Agent(daemon)), new Stuck(`the step "Run the tests" does not name ${method}`));
  }
  const early: Moves = { ...rest, "Run the tests": (a) => Promise.resolve(void a.kept("run")) };
  await assert.rejects(play(SKILL, early, new Agent(daemon)), Stuck);
  assert.deepEqual(daemon.calls, []);
});

test("the agent runs a step's commands, with arguments of its own, and no others", async () => {
  const ran: string[][] = [];
  const agent = new Agent(new Echo(), (args) => {
    ran.push(args);
    return Promise.resolve({ code: 0, stdout: "", stderr: "" });
  });
  const run = (...args: string[]): Moves => ({
    "Run the tests": "not needed",
    "Compare it": "not needed",
    "Check the tapes": async (a) => void (await a.command(...args)),
  });
  await play(SKILL, run("tapes", "check", "a.json"), agent);
  assert.deepEqual(ran, [["tapes", "check", "a.json"]]);
  await assert.rejects(play(SKILL, run("tapes", "check"), agent), Stuck);
  await assert.rejects(play(SKILL, run("gaps"), agent), Stuck);
});

test("a step the script has no move for, or a move for no step, is an error", async () => {
  const moves: Moves = { "Run the tests": "", "Compare it": "" };
  await assert.rejects(play(SKILL, moves, new Agent(new Echo())), /no move for the step "Check the tapes"/);
  await assert.rejects(play(SKILL, { ...moves, "Check the tapes": "", Dance: "" }, new Agent(new Echo())), /no step "Dance"/);
});
