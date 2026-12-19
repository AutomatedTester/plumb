// @live plumb-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a read-only daemon serving testdata/timelines from W8).
// Events: choosing an event, filtering by stream and deep links.
import { test } from "node:test";
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, options } from "../src/harness.ts";

const open = liveViewSuite();

test("choosing an event shows its detail", options, async () => {
  const { view } = await open({ run: "checkout-pass" });
  await view.event(5).tap();
  await expect(view.detail(5)).toBeVisible();
  await expect(view.detail(16)).toBeHidden();
});

test("hiding a stream removes its events from the list", options, async () => {
  const { view } = await open({ run: "checkout-pass" });
  await expect(view.event(2)).toBeVisible();
  await view.stream("network").tap();
  await expect(view.event(2)).toBeHidden();
  await expect(view.event(3)).toBeVisible();
  await view.stream("network").tap();
  await expect(view.event(2)).toBeVisible();
});

test("a deep link opens a run at an event", options, async () => {
  const { view } = await open({ run: "checkout-fail", event: 13 });
  await expect(view.outcome("fail")).toBeVisible();
  await expect(view.detail(13)).toBeVisible();
});

test("the history records which run and event were chosen, in order", options, async () => {
  const { view, session } = await open();
  await view.run("checkout-fail").tap();
  await view.event(12).tap();
  await session.history.once(view.run("checkout-fail"));
  await session.history.never(view.run("checkout-pass"));
  await session.history.before(view.run("checkout-fail"), view.event(12));
});
