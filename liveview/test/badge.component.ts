// The outcome badge, mounted alone in a real browser through Plumb.
import { expect } from "../../client/ts/src/index.ts";
import { componentTests } from "./component.ts";

const test = componentTests("outcome-badge");

test("a failing run's badge says it failed", async (session) => {
  await session.mount("outcome-badge", { outcome: "fail" });
  await expect(session.app.status("Outcome: fail")).toBeVisible();
});

test("a tool error is its own outcome, not a fail", async (session) => {
  await session.mount("outcome-badge", { outcome: "tool_error" });
  await expect(session.app.status("Outcome: tool_error")).toBeVisible();
  await expect(session.app.status("Outcome: fail")).toBeHidden();
});

test("mounting again shows the new outcome in place of the old", async (session) => {
  await session.mount("outcome-badge", { outcome: "running" });
  await session.mount("outcome-badge", { outcome: "pass" });
  await expect(session.app.status("Outcome: pass")).toBeVisible();
  await expect(session.app.status("Outcome: running")).toBeHidden();
});
