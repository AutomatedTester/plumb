// @live plumb-daemon: a real Plumb daemon runs both services, on Postgres databases of their own.
// A new test of the web client has no tape yet, so its first request is
// refused. A person asks for that tape, and the agent records it.
import assert from "node:assert/strict";
import type { RunResult } from "../../../client/ts/src/index.ts";
import type { Tape } from "../../../client/ts/src/world.ts";
import { scenario } from "../harness/scenario.ts";

const TARGET = "npm:@plumb/checkout";
const TEST = "@plumb/checkout::client: a code the shop does not know is refused by name";
const TAPES = "examples/checkout/tapes";
const TAPE = `${TAPES}/client--a-code-the-shop-does-not-know-is-refused-by-name.json`;
const all = { selection: "all", filter: TARGET } as const;

/** The items that did not pass, as an agent reads them. */
const red = (result: RunResult) => result.items.filter((i) => i.outcome !== "pass").map((i) => `${i.name}: ${i.reason}`);

scenario("plumb-refresh-tapes", "a new test gets the tape it lacks", {
  project: { suites: ["discount.e2e.ts"] },
  seed: async (project) => {
    project.git("rm", "--quiet", TAPE);
    project.commit("Test a code the shop does not know");
  },
  moves: (project) => ({
    "Find what no tape answers": async (agent) => {
      const failed = (await agent.call("test.run", all)).items.find((i) => i.outcome === "fail");
      assert.equal(failed?.name, TEST);
      const run = /\brun (r-\S+?)\b[ :]/.exec(failed.reason ?? "")?.[1];
      assert.ok(run, `no run in: ${failed.reason}`);
      const { events } = await agent.call("timeline.query", { run, streams: ["network"] });
      const network = events.map((e) => e.body as { phase: string; method: string; url: string });
      agent.keep("refused requests", network.filter((e) => e.phase === "refused").map((e) => `${e.method} ${e.url}`));
    },
    "Get a person's word": "a person asked for this tape",
    Record: async (agent) => {
      assert.ok(agent.kept<string[]>("refused requests").includes("GET http://checkout.test/api/products"));
      assert.equal(project.git("status", "--porcelain", "--", TAPES), "");
      agent.keep("recording", await agent.shell("test.run", all, { PLUMB_RECORD_TAPES: "1" }));
    },
    "Read what was recorded": async (agent) => {
      assert.deepEqual(red(agent.kept<RunResult>("recording")), []);
      assert.equal(project.runs(TEST).at(-1)?.outcome, "pass");
      // Nobody asked for the other tests' tapes.
      project.git("restore", "--", TAPES);
      agent.keep("tape", JSON.parse(project.read(TAPE)));
    },
    "Replay it": async (agent) => {
      agent.kept("tape");
      agent.keep("replay", await agent.shell("test.run", all));
    },
    "Hand it over for review": async () => {
      project.commit("Record the tape of the unknown code's test");
    },
  }),
  reached: async (agent, project) => {
    assert.deepEqual(red(agent.kept<RunResult>("replay")), []);
    assert.equal(project.git("status", "--porcelain"), "");
    assert.equal(project.git("show", "--name-status", "--format=", "HEAD"), `A\t${TAPE}`);
    const { test, entries } = JSON.parse(project.read(TAPE)) as Tape;
    assert.equal(test, TEST);
    // Real answers, which nobody has accepted but a person.
    assert.ok(entries.some((e) => e.response.body?.includes("unknown_code")));
    assert.deepEqual([...new Set(entries.map((e) => e.provenance?.status))], ["provisional"]);
  },
  needed: ["Find what no tape answers", "Record", "Read what was recorded", "Replay it"],
});
