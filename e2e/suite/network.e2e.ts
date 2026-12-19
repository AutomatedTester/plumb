// @live plumb-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a read-only daemon serving testdata/timelines from W8).
// The network log of a run.
import { test } from "node:test";
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, options } from "../src/harness.ts";

const open = liveViewSuite();

test("the network log shows the failed payment request", options, async () => {
  const { view } = await open({ run: "checkout-fail" });
  await expect(view.network()).toBeVisible();
  await expect(view.exchange(12, "POST", "/api/pay", 502, 31)).toBeVisible();
});

test("the network log of a passing run shows the successful payment", options, async () => {
  const { view } = await open({ run: "checkout-pass" });
  await expect(view.exchange(12, "POST", "/api/pay", 200, 27)).toBeVisible();
  await expect(view.exchange(12, "POST", "/api/pay", 502, 31)).toBeHidden();
});
