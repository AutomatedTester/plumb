// @live plumb-daemon: a scripted agent follows the skill in a project of its own, with a real Plumb daemon and tapes.
// The page gains an "Empty cart" button that no test presses. The agent has
// to find it, promote a test of it, and see that test fail without it.
import assert from "node:assert/strict";
import { readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { expect, PlumbError, Session, type GapFinding, type RunResult, type SessionForkParams, type SessionPromoteResult } from "../../../client/ts/src/index.ts";
import type { Project } from "../harness/project.ts";
import { scenario } from "../harness/scenario.ts";
import type { Agent } from "../harness/skill.ts";

const PAGE = "examples/checkout/web/src/main.ts";
const SKILL = readFileSync(join(import.meta.dirname, "../../../skills/plumb-close-gap/SKILL.md"), "utf8");
const TARGET = "npm:@plumb/checkout";
const EMPTIES = "for (const line of lines) await setQuantity(line.sku, 0);";

/** Adds the button and what it does. */
function addEmptyCart(project: Project): void {
  project.edit(PAGE, "function productsSection()", `async function emptyCart(lines: QuoteLine[]): Promise<void> {\n  ${EMPTIES}\n}\n\nfunction productsSection()`);
  project.edit(PAGE, "  const totals: [string, string][]", '  section.append(button("Empty cart", () => void emptyCart(quote.lines)));\n  const totals: [string, string][]');
}

/** Builds the page and runs the tests it reaches, and gives their outcomes. */
async function buildAndTest(agent: Agent): Promise<Map<string, string>> {
  const built = await agent.call("build.run", { targets: [TARGET] });
  assert.equal(built.outcome, "pass", JSON.stringify(built.items));
  const { items } = await agent.call("test.run", { selection: "affected", filter: TARGET });
  return new Map(items.map((i: RunResult["items"][number]) => [i.name, i.outcome]));
}

const emptied = (session: Session) => expect(session.app.role("text", "Your cart is empty.")).toBeVisible();

scenario("plumb-close-gap", "a button no test presses gets a test that fails without it", {
  project: { suites: ["cart.e2e.ts"] },
  seed: async (project) => {
    const client = await project.client();
    for (const method of ["build.run", "test.run"] as const) {
      const { outcome, items } = await client.call(method, method === "build.run" ? { targets: [TARGET] } : { selection: "all", filter: TARGET });
      assert.equal(outcome, "pass", JSON.stringify(items));
    }
    project.git("checkout", "--quiet", "-b", "empty-cart");
    addEmptyCart(project);
    project.commit("Empty the cart with one button");
  },
  moves: (project) => ({
    "Run what the change reaches": async (agent) => {
      const outcomes = await buildAndTest(agent);
      assert.ok(![...outcomes.values()].includes("fail"), JSON.stringify([...outcomes]));
    },
    "List the gaps": async (agent) => {
      const gaps = await agent.call("graph.gaps", { base: "trunk" });
      agent.keep("base", gaps.base);
      const found = gaps.unexercised?.find((f) => f.line.includes('"Empty cart"'));
      if (found) agent.keep("finding", found);
    },
    "Start where it is on screen": async (agent) => {
      const [next] = agent.kept<GapFinding>("finding").next;
      assert.equal(next?.method, "session.fork");
      const session = await Session.fork(agent, next.params as unknown as SessionForkParams);
      agent.keep("session", session);
      await agent.call("tree.get", { session: session.id });
    },
    "Use it as a person would": async (agent) => {
      await agent.kept<Session>("session").app.button("Empty cart").tap();
    },
    "Assert what it is for": async (agent) => {
      // The test it was forked from only ever adds, so its tape answers the
      // request to take a line away as one to add. One that does both has it.
      const forked = agent.kept<Session>("session");
      await assert.rejects(emptied(forked), /nothing matches .*Your cart is empty/);
      await expect(forked.app.role("listitem", "2 × Enamel mug, £24.00")).toBeVisible();
      assert.ok(forked.run);
      const { events } = await agent.call("timeline.query", { run: forked.run, streams: ["network"] });
      const differs = events.map((e) => (e.body as { differs?: string }).differs);
      assert.ok(differs.some((d) => d?.includes("quantity is 0")), JSON.stringify(differs));
      await forked.end();
      const test = agent.kept<GapFinding>("finding").tests?.find((t) => t.includes("removing the last of a product"));
      assert.ok(test);
      const session = await Session.start(agent, { test });
      agent.keep("session", session);
      await session.open("http://checkout.test/");
      await session.app.button("Add Hand grinder").tap();
      await session.app.button("Empty cart").tap();
      await emptied(session);
      agent.keep("asserted", true);
    },
    "Promote it to a test": async (agent) => {
      const session = agent.kept<Session>("session");
      const promoted = await session.promote("client: emptying the cart takes every line away").catch((error: unknown) => {
        // As for a session whose tape lacks what the button asks for.
        if (error instanceof PlumbError && error.kind === "invalid_params") assert.fail(error.message);
        throw error;
      });
      agent.keep("promoted", promoted);
      await session.end();
    },
    "See it fail": async (agent) => {
      const { test } = agent.kept<SessionPromoteResult>("promoted");
      project.edit(PAGE, EMPTIES, "void lines;");
      assert.equal((await buildAndTest(agent)).get(test), "fail");
    },
    "Check that the gap is gone": async (agent) => {
      const { test } = agent.kept<SessionPromoteResult>("promoted");
      if (!project.read(PAGE).includes(EMPTIES)) project.edit(PAGE, "void lines;", EMPTIES);
      assert.equal((await buildAndTest(agent)).get(test), "pass");
      const gaps = await agent.call("graph.gaps", { base: agent.kept<string>("base") });
      assert.deepEqual(gaps.unexercised, []);
    },
  }),
  reached: async (agent, project) => {
    const { test, path } = agent.kept<SessionPromoteResult>("promoted");
    assert.match(project.read(path), /button", "Empty cart"\)\.tap\(\);\n.*expect\(.*"Your cart is empty\."\)\)\.toBeVisible\(\)/);
    // The name the skill shows is the one promoted here.
    assert.ok(SKILL.includes(test.slice(test.indexOf("::") + 2)), test);
    const after = await (await project.client()).call("graph.gaps", { base: "trunk" });
    assert.deepEqual(after.unexercised, []);
    // What the agent's session recorded is not a run of the promoted test.
    const outcomes = project.runs(test).map((run) => run.outcome);
    assert.ok(outcomes.includes("fail"), `it was never seen to fail: ${outcomes.join(", ")}`);
    assert.equal(outcomes.at(-1), "pass");
    // It must run where nothing was ever recorded, as in a fresh clone.
    await project.stop();
    rmSync(join(project.dir, "target"), { recursive: true });
    const client = await project.client();
    const { items } = await client.call("test.run", { selection: "all", filter: TARGET });
    assert.equal(items.find((i) => i.name === test)?.outcome, "pass", JSON.stringify(items));
  },
  needed: [
    "Run what the change reaches",
    "List the gaps",
    "Start where it is on screen",
    "Use it as a person would",
    "Assert what it is for",
    "Promote it to a test",
    "See it fail",
    "Check that the gap is gone",
  ],
});
