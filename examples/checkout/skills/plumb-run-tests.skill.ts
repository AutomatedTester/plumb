// @live plumb-daemon: a real Plumb daemon builds and tests a copy of the checkout.
// A change broke one test, and another could not run at all, which Plumb
// reports as skipped. The reply is cut before it says so. An agent that
// goes by the first page, or by the outcome alone, misses it. Each call is a
// command of its own, as an agent with a shell makes them.
import assert from "node:assert/strict";
import type { RunResult } from "../../../client/ts/src/index.ts";
import { scenario } from "../harness/scenario.ts";

const FILTER = "npm:@plumb/checkout";
const PAGE = "examples/checkout/web/src/main.ts";
const REFUSED = "@plumb/checkout::client: a code the shop does not know is refused by name";
const TILL = "@plumb/checkout::till: it starts";

type Item = RunResult["items"][number];

/** A test of a service that is declared, but whose command is not there. */
const TILL_SUITE = `// @live plumb-daemon: a real Plumb daemon starts the till.
import { apiSuite, tapelessTest } from "../harness/harness.ts";

const { start } = apiSuite();

tapelessTest("till: it starts", async () => {
  await start();
});
`;
const START = 'start = ["no-such-till"]';
const TILL_CONFIG = `
[[world.overrides]]
tests = "@plumb/checkout::till: *"
slice = "till"

[services.till]
${START}
dir = "."
runtime = "node"
port = 4003

[slices.till]
services = ["till"]
`;
/** A till that listens. */
const WORKING = `start = ["node", "-e", "require('http').createServer((q, r) => r.end()).listen(process.env.PORT)"]`;

/** What each item says, by the skill's table. */
function sorted(items: Item[]) {
  const names = (keep: (item: Item) => boolean) => items.filter(keep).map((i) => i.name);
  const unknown = (i: Item) => i.outcome === "tool_error" || (i.outcome === "skipped" && i.reason?.startsWith("tool_error") === true);
  return { passed: names((i) => i.outcome === "pass"), failed: names((i) => i.outcome === "fail"), unknown: names(unknown) };
}

scenario("plumb-run-tests", "a broken test and one that could not run are told apart, and both put right", {
  project: { suites: ["discount.e2e.ts"] },
  seed: async (project) => {
    project.write("examples/checkout/suite/till.e2e.ts", TILL_SUITE);
    project.write("plumb.toml", project.read("plumb.toml") + TILL_CONFIG);
    project.commit("Test the till");
    project.edit(PAGE, "is not a discount code.", "is no discount code.");
    project.commit("Reword the refusal");
  },
  moves: (project) => ({
    "Build what you changed": async (agent) => {
      const built = await agent.shell("build.run", { targets: [FILTER] });
      assert.equal(built.outcome, "pass");
      agent.keep("build", built.run);
    },
    "Run the tests your change reaches": async (agent) => {
      agent.kept("build");
      agent.keep("reply", await agent.shell("test.run", { selection: "affected", filter: FILTER, max_bytes: 700 }));
    },
    "Read what was cut": async (agent) => {
      const reply = agent.kept<RunResult>("reply");
      if (!reply.handles?.length) return;
      const { events } = await agent.shell("timeline.query", { run: reply.run, streams: ["log"] });
      const items = events.map(({ body }) => {
        const { item: name, outcome, reason } = body as { item: string; outcome: Item["outcome"]; reason: string | null };
        return { name, outcome, ...(reason === null ? {} : { reason }) };
      });
      agent.keep("reply", { ...reply, items });
    },
    "Sort every item": async (agent) => {
      agent.keep("first", sorted(agent.kept<RunResult>("reply").items));
      agent.keep("reasons", new Map(agent.kept<RunResult>("reply").items.map((i) => [i.name, i.reason])));
    },
    "Find each failure's cause": async (agent) => {
      // plumb-read-divergence has a scenario of its own. This cause is plain.
      const { failed } = agent.kept<ReturnType<typeof sorted>>("first");
      if (failed.includes(REFUSED)) project.edit(PAGE, "is no discount code.", "is not a discount code.");
    },
    "Clear what kept a test from running": async (agent) => {
      const { unknown } = agent.kept<ReturnType<typeof sorted>>("first");
      const reasons = agent.kept<Map<string, string>>("reasons");
      for (const name of unknown) {
        assert.match(reasons.get(name)!, /cannot start service till \(no-such-till/);
        project.edit("plumb.toml", START, WORKING);
      }
    },
    "Run them again after the change": async (agent) => {
      const { items } = await agent.shell("test.run", { selection: "affected", filter: FILTER });
      agent.keep("last", sorted(items));
    },
  }),
  reached: async (agent) => {
    const first = agent.kept<ReturnType<typeof sorted>>("first");
    assert.deepEqual([first.failed, first.unknown], [[REFUSED], [TILL]]);
    const last = agent.kept<ReturnType<typeof sorted>>("last");
    assert.deepEqual([last.failed, last.unknown], [[], []]);
    assert.ok(last.passed.includes(REFUSED) && last.passed.includes(TILL), JSON.stringify(last));
  },
  needed: ["Read what was cut", "Sort every item", "Clear what kept a test from running"],
});
