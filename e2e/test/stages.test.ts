// `npm test` runs every stage of the suite, so a live view broken early
// (lint, simulated) still reaches the real daemon, which names the first
// divergence of each failing test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { STAGES, runStages } from "../src/stages.ts";

test("every stage runs even when an earlier one fails, and the run fails at the end", async () => {
  const ran: string[] = [];
  const failed = await runStages(
    [
      { name: "lint", command: "lint" },
      { name: "simulated", command: "sim" },
      { name: "real daemon", command: "plumb" },
    ],
    async (stage) => {
      ran.push(stage.name);
      return stage.name === "simulated" ? 1 : 0;
    },
  );
  assert.deepEqual(ran, ["lint", "simulated", "real daemon"]);
  assert.deepEqual(failed, ["simulated"]);
});

test("a run where every stage passes has no failures", async () => {
  const failed = await runStages([{ name: "lint", command: "lint" }], async () => 0);
  assert.deepEqual(failed, []);
});

test("a stage that cannot start counts as failed and the rest still run", async () => {
  const ran: string[] = [];
  const failed = await runStages(
    [
      { name: "a", command: "a" },
      { name: "b", command: "b" },
    ],
    async (stage) => {
      ran.push(stage.name);
      if (stage.name === "a") throw new Error("spawn failed");
      return 0;
    },
  );
  assert.deepEqual(ran, ["a", "b"]);
  assert.deepEqual(failed, ["a"]);
});

test("the stages are the suite's, in order, with the real daemon after the simulated runs", () => {
  const names = STAGES.map((s) => s.name);
  assert.deepEqual(names, ["lint", "unit and simulated", "mock daemon", "real daemon", "rung 1"]);
});
