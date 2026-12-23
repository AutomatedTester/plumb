// A whole scenario, for a sample skill: harness/scenario.ts. It is played
// against a real daemon in a project of its own, once whole and once with a
// step cut out.
import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";
import { SpulError, SpulToolError, type RunResult } from "../../../client/ts/src/index.ts";
import { fellShort, ledTo, scenario, skipWhole, stepsToCut } from "../harness/scenario.ts";
import { toolErrorOf } from "../../../e2e/src/outcome.ts";
import { Stuck } from "../harness/skill.ts";

const PAGE = "examples/checkout/web/src/main.ts";

scenario("spul-sample", "a reworded refusal breaks its test", {
  skills: join(import.meta.dirname, "skills"),
  project: { suites: ["discount.e2e.ts"] },
  seed: async (project) => {
    project.edit(PAGE, "is not a discount code.", "is no discount code.");
    project.commit("Reword the refusal");
  },
  moves: () => ({
    "Run the tests": async (agent) => {
      agent.keep("result", await agent.call("test.run", { selection: "affected", filter: "npm:@spul/checkout" }));
    },
    "Read what failed": async (agent) => {
      const { items } = agent.kept<RunResult>("result");
      agent.keep("failed", items.filter((i) => i.outcome === "fail").map((i) => i.name));
    },
  }),
  reached: async (agent) => {
    assert.deepEqual(agent.kept("failed"), ["@spul/checkout::client: a code the shop does not know is refused by name"]);
  },
  needed: ["Run the tests", "Read what failed"],
});

test("each needed step is cut out in turn, on one browser, unless told not to", () => {
  const steps = ["Dance", "Bow"];
  assert.deepEqual(stepsToCut(steps, {}), { steps, skip: false });
  assert.deepEqual(stepsToCut(steps, { SPUL_SKILL_REPLAYS: "only" }), { steps, skip: false });
  assert.deepEqual(stepsToCut(steps, { SPUL_BROWSER: "firefox" }), { steps: [], skip: false });
  const { steps: named, skip } = stepsToCut(steps, { SPUL_SKILL_REPLAYS: "0" });
  assert.deepEqual(named, steps, "they are named, so a run says what it left out");
  assert.match(String(skip), /SPUL_SKILL_REPLAYS/);
});

test("the skill is played whole unless only its replays are asked for", () => {
  assert.equal(skipWhole({}), false);
  assert.equal(skipWhole({ SPUL_SKILL_REPLAYS: "0" }), false);
  assert.match(String(skipWhole({ SPUL_SKILL_REPLAYS: "only" })), /SPUL_SKILL_REPLAYS/);
});

test("a play without a needed step has to fall short, and for want of it", () => {
  assert.throws(() => fellShort("Dance", undefined), /got there without the step "Dance"/);
  fellShort("Dance", new Stuck("no step so far gave the agent the music"));
  const error = (kind: "not_found" | "invalid_params") => new SpulError({ code: -32000, message: kind, data: { kind, candidates: [], next: [] } });
  fellShort("Dance", error("not_found"));
  assert.throws(() => fellShort("Dance", error("invalid_params")), SpulError);
  assert.throws(() => fellShort("Dance", new TypeError("x is undefined")), TypeError);
});

test("a tool error the skill leads to is a failure, not a TODO", () => {
  const led = ledTo(new SpulToolError("fork was not granted"));
  assert.equal(toolErrorOf(led), undefined);
  assert.match(String(led), /led the agent to a tool error: fork was not granted/);
  assert.throws(() => fellShort("Dance", led), /fork was not granted/);
  const stuck = new Stuck("no way on");
  assert.equal(ledTo(stuck), stuck);
});
