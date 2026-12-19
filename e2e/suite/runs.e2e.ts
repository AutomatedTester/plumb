// @live plumb-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a read-only daemon serving testdata/timelines from W8).
// Runs: the list of recorded runs and each run's outcome.
import { test } from "node:test";
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, options } from "../src/harness.ts";

const open = liveViewSuite();

test("the live view lists every recorded run", options, async () => {
  const { view } = await open();
  await expect(view.title()).toBeVisible();
  for (const id of ["checkout-pass", "checkout-fail", "login-tool-error", "search-running"]) {
    await expect(view.run(id)).toBeVisible();
  }
});

test("choosing a passing run shows its outcome", options, async () => {
  const { view } = await open();
  await view.run("checkout-pass").tap();
  await expect(view.runHeading("checkout-pass")).toBeVisible();
  await expect(view.outcome("pass")).toBeVisible();
});

test("a failing run shows the failed assertion as its last event", options, async () => {
  const { view } = await open();
  await view.run("checkout-fail").tap();
  await expect(view.outcome("fail")).toBeVisible();
  await expect(view.detail(16)).toBeVisible();
});

test("a tool error is shown as its own outcome, not a fail", options, async () => {
  const { view } = await open();
  await view.run("login-tool-error").tap();
  await expect(view.outcome("tool_error")).toBeVisible();
  await expect(view.outcome("fail")).toBeHidden();
});

test("a run still in progress says so", options, async () => {
  const { view } = await open();
  await view.run("search-running").tap();
  await expect(view.outcome("running")).toBeVisible();
});

test("switching runs replaces the run on screen", options, async () => {
  const { view } = await open({ run: "checkout-pass" });
  await view.run("checkout-fail").tap();
  await expect(view.runHeading("checkout-fail")).toBeVisible();
  await expect(view.runHeading("checkout-pass")).toBeHidden();
});
