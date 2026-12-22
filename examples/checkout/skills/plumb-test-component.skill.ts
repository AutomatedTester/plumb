// @live plumb-daemon: a scripted agent follows the skill in a project of its own, with a real Plumb daemon.
// The checkout gains a quantity stepper that nothing uses or tests yet. The
// agent has to declare it, drive it alone in a browser, write a test of its
// limits, and see that test fail when a limit is broken.
import assert from "node:assert/strict";
import { expect, Session, type RunResult } from "../../../client/ts/src/index.ts";
import { scenario } from "../harness/scenario.ts";
import type { Agent } from "../harness/skill.ts";

const COMPONENT = "examples/checkout/web/src/quantity.ts";
const HARNESS = "examples/checkout/web/test/harness.ts";
const TESTS = "examples/checkout/web/test/quantity.component.ts";
const LIMIT = "more.disabled = value >= props.max;";
const TITLE = "stops at none, and at the most the shop has";
const TEST = `component:quantity::${TITLE}`;

const STEPPER = `/** A stepper for how many of a product to buy, from none to \`max\`. */
export function Quantity(props: { product: string; value: number; max: number }): HTMLElement {
  let value = props.value;
  const step = (label: string, by: number): HTMLButtonElement => {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.addEventListener("click", () => {
      value += by;
      show();
    });
    return button;
  };
  const fewer = step("One fewer", -1);
  const more = step("One more", 1);
  const shown = document.createElement("output");
  const show = () => {
    shown.setAttribute("aria-label", \`\${value} × \${props.product}\`);
    shown.textContent = String(value);
    fewer.disabled = value <= 0;
    ${LIMIT}
  };
  show();
  const stepper = document.createElement("div");
  stepper.append(fewer, shown, more);
  return stepper;
}
`;

const MOUNT = `export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void {
  root.append((component as (props: Record<string, unknown>) => HTMLElement)(props));
}
`;

const DECLARED = `
[components.quantity]
module = "${COMPONENT}"
export = "Quantity"
harness = "${HARNESS}"

[build.targets."component:quantity"]
world = true
`;

const WRITTEN = `// @live plumb-daemon: mounts the component in a real browser.
import { expect, promoted } from "../../../../client/ts/src/index.ts";

const title = "${TITLE}";
promoted(title, async (session) => {
  await session.mount("quantity", { product: "Enamel mug", value: 1, max: 2 });
  await session.app.button("One more").tap();
  await expect(session.app.status("2 × Enamel mug")).toBeVisible();
  await expect(session.app.button("One more")).toBeDisabled();
  await session.mount("quantity", { product: "Enamel mug", value: 0, max: 2 });
  await expect(session.app.button("One fewer")).toBeDisabled();
}, { test: \`component:quantity::\${title}\` });
`;

/** What the test made of the component as it is now. */
async function outcome(agent: Agent): Promise<string | undefined> {
  const { items } = await agent.call("test.run", { selection: "affected", filter: "component:quantity" });
  return items.find((i: RunResult["items"][number]) => i.name === TEST)?.outcome;
}

scenario("plumb-test-component", "a new stepper gets a test that fails when its limit is broken", {
  // Only the component's own test runs, so any one suite file will do.
  project: { suites: ["cart.e2e.ts"] },
  seed: async (project) => {
    project.write(COMPONENT, STEPPER);
    project.commit("Add a quantity stepper");
  },
  moves: (project) => ({
    "Declare it": async (agent) => {
      project.write(HARNESS, MOUNT);
      project.write("plumb.toml", project.read("plumb.toml") + DECLARED);
      agent.keep("component", "quantity");
    },
    "Mount it": async (agent) => {
      const component = agent.kept<string>("component");
      const session = await Session.start(agent);
      await session.mount(component, { product: "Enamel mug", value: 1, max: 2 });
      agent.keep("session", session);
      const { root } = await agent.call("tree.get", { session: session.id });
      assert.match(JSON.stringify(root), /"1 × Enamel mug"/);
    },
    "Drive it": async (agent) => {
      const session = agent.kept<Session>("session");
      await session.app.button("One more").tap();
      await expect(session.app.status("2 × Enamel mug")).toBeVisible();
      await expect(session.app.button("One more")).toBeDisabled();
      await session.mount("quantity", { product: "Enamel mug", value: 0, max: 2 });
      await expect(session.app.button("One fewer")).toBeDisabled();
      await session.end();
      agent.keep("steps", WRITTEN);
    },
    "Write the test": async (agent) => {
      project.write(TESTS, agent.kept<string>("steps"));
      project.edit("plumb.toml", `harness = "${HARNESS}"\n`, `harness = "${HARNESS}"\ntests = ["${TESTS}"]\n`);
    },
    "Run it": async (agent) => {
      assert.equal(await outcome(agent), "pass");
    },
    "See it fail": async (agent) => {
      project.edit(COMPONENT, LIMIT, "more.disabled = value > props.max;");
      assert.equal(await outcome(agent), "fail");
      project.edit(COMPONENT, "more.disabled = value > props.max;", LIMIT);
      assert.equal(await outcome(agent), "pass");
    },
  }),
  reached: async (_agent, project) => {
    const outcomes = project.runs(TEST).map((run) => run.outcome);
    assert.deepEqual(outcomes, ["pass", "fail", "pass"]);
    assert.equal(project.read(COMPONENT), STEPPER);
  },
  needed: ["Declare it", "Mount it", "Drive it", "Write the test", "Run it", "See it fail"],
});
