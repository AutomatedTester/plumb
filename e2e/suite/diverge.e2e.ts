// @live plumb-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a real daemon driving Chrome over BiDi).
// First divergence: a failing run leads with the first event that differs
// from its baseline, the last accepted passing run.
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, test } from "../src/harness.ts";

const open = liveViewSuite();

test("a failing run leads with its first difference from the baseline", async () => {
  const { view } = await open({ run: "checkout-fail" });
  await expect(view.divergence("checkout-pass")).toBeVisible();
  await expect(
    view.divergenceNote("checkout-pass", "event 12 (network): POST /api/pay answered 502; the baseline checkout-pass answered 200 at event 12"),
  ).toBeVisible();
  await expect(view.divergenceNote("checkout-pass", "This run, event 12: POST /api/pay 502 (31 ms)")).toBeVisible();
  await expect(view.divergenceNote("checkout-pass", "Baseline checkout-pass, event 12: POST /api/pay 200 (27 ms)")).toBeVisible();
});

test("the divergence shows the frames around the difference in both runs", async () => {
  const { view } = await open({ run: "checkout-fail" });
  await expect(view.divergenceFrame("checkout-pass", "This run after, event 15")).toBeVisible();
  await expect(view.divergenceFrame("checkout-pass", "Baseline after, event 15")).toBeVisible();
});

test("showing the differing event selects it in the timeline", async () => {
  const { view } = await open({ run: "checkout-fail" });
  await expect(view.detail(16)).toBeVisible();
  await view.showDivergentEvent("checkout-pass", 12).tap();
  await expect(view.detail(12)).toBeVisible();
  await expect(view.detail(16)).toBeHidden();
});

test("a passing run with no recorded divergence shows none", async () => {
  const { view } = await open({ run: "checkout-pass" });
  await expect(view.runHeading("checkout-pass")).toBeVisible();
  await expect(view.divergence("checkout-fail")).toBeHidden();
});
