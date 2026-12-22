// A whole scenario, for a sample skill: harness/scenario.ts. It is played
// against a real daemon in a project of its own, once whole and once with a
// step cut out.
import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";
import type { RunResult } from "../../../client/ts/src/index.ts";
import { fellShort, scenario } from "../harness/scenario.ts";
import { Stuck } from "../harness/skill.ts";

const PAGE = "examples/checkout/web/src/main.ts";

scenario("plumb-sample", "a reworded refusal breaks its test", {
  skills: join(import.meta.dirname, "skills"),
  project: { suites: ["discount.e2e.ts"] },
  seed: async (project) => {
    project.edit(PAGE, "is not a discount code.", "is no discount code.");
    project.commit("Reword the refusal");
  },
  moves: () => ({
    "Run the tests": async (agent) => {
      agent.keep("result", await agent.call("test.run", { selection: "affected", filter: "npm:@plumb/checkout" }));
    },
    "Read what failed": async (agent) => {
      const { items } = agent.kept<RunResult>("result");
      agent.keep("failed", items.filter((i) => i.outcome === "fail").map((i) => i.name));
    },
  }),
  reached: async (agent) => {
    assert.deepEqual(agent.kept("failed"), ["@plumb/checkout::client: a code the shop does not know is refused by name"]);
  },
  needed: ["Run the tests", "Read what failed"],
});

test("a play without a needed step has to fall short, and for want of it", () => {
  assert.throws(() => fellShort("Dance", undefined), /got there without the step "Dance"/);
  fellShort("Dance", new Stuck("no step so far gave the agent the music"));
  assert.throws(() => fellShort("Dance", new TypeError("x is undefined")), TypeError);
});
