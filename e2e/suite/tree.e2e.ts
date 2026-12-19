// @live plumb-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a read-only daemon serving testdata/timelines from W8).
// The semantic tree and the frame at a chosen event.
import { test } from "node:test";
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, options } from "../src/harness.ts";

const open = liveViewSuite();

test("the tree at an event shows the dialog that event opened", options, async () => {
  const { view } = await open({ run: "checkout-pass" });
  await view.event(8).tap();
  await expect(view.node(8, "dialog", "Payment")).toBeVisible();
  await expect(view.node(8, "dialog", "Payment").role("listitem", 'button "Pay"')).toBeVisible();
});

test("the tree after payment shows the confirmation and no dialog", options, async () => {
  const { view } = await open({ run: "checkout-pass" });
  await expect(view.node(16, "heading", "Order confirmed")).toBeVisible();
  await expect(view.node(16, "dialog", "Payment")).toBeHidden();
});

test("the tree shows what was typed into a field", options, async () => {
  const { view } = await open({ run: "checkout-pass", event: 10 });
  await expect(view.node(10, "textbox", "Card number", "4242 4242 4242 4242")).toBeVisible();
});

test("an event shows the latest frame recorded at or before it", options, async () => {
  const { view } = await open({ run: "checkout-pass", event: 7 });
  await expect(view.frame(7, 4)).toBeVisible();
  await view.event(8).tap();
  await expect(view.frame(8, 8)).toBeVisible();
});

test("a failing run's final tree holds the error the app showed", options, async () => {
  const { view } = await open({ run: "checkout-fail" });
  await expect(view.node(16, "alert", "Payment failed")).toBeVisible();
  await expect(view.node(16, "heading", "Order confirmed")).toBeHidden();
});
