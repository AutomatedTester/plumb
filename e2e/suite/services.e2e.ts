// @live plumb-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a real daemon driving Chrome over BiDi).
// A run whose app has services behind it: a lane per process, scrubbed
// together, the trace of an action across them, and a divergence that
// follows a wrong total to the query behind it.
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, test } from "../src/harness.ts";

const open = liveViewSuite();

const QUERY = "query SELECT percent FROM discount_tiers WHERE code = $1 AND min_cents <= $2: 2 rows";

test("each process has its own lane", async () => {
  const { view } = await open({ run: "discount-fail" });
  await expect(view.lane("browser")).toBeVisible();
  await expect(view.lane("service:cart")).toBeVisible();
  await expect(view.lane("service:pricing")).toBeVisible();
  await expect(view.laneEvent("service:pricing", 8, QUERY)).toBeVisible();
});

test("choosing an event in one lane moves every lane to it", async () => {
  const { view } = await open({ run: "discount-fail" });
  await view.laneEvent("service:pricing", 8, QUERY).tap();
  await expect(view.detail(8)).toBeVisible();
  await expect(view.laneNote(`service:pricing, by event 8: ${QUERY} (event 8)`)).toBeVisible();
  await expect(view.laneNote("service:cart, by event 8: POST http://pricing.plumb.test/quote sent (event 6)")).toBeVisible();
});

test("the trace of an action shows a service's spans under the call that caused them", async () => {
  const { view } = await open({ run: "discount-fail", event: 14 });
  const call = "6: service:cart: POST http://pricing.plumb.test/quote sent";
  await expect(view.traceStep(14, '3: browser: tap button "Apply": pass')).toBeVisible();
  await expect(view.traceStep(14, "16: service:pricing: span POST /quote (1.1 ms)", call)).toBeVisible();
  await expect(view.traceStep(14, "15: service:pricing: span SELECT discount_tiers (0.5 ms)", call)).toBeVisible();
});

test("a wrong total on screen is followed to the service call and the query behind it", async () => {
  const { view } = await open({ run: "discount-fail" });
  await expect(view.cause("discount-pass", "service:cart's POST http://pricing.plumb.test/quote: response_body.discount_percent is 16, was 20")).toBeVisible();
  await expect(
    view.cause("discount-pass", "service:pricing's query SELECT percent FROM discount_tiers WHERE code = $1 AND min_cents <= $2: rows is 2, was 1"),
  ).toBeVisible();
  await view.showDivergentEvent("discount-pass", 8).tap();
  await expect(view.detail(8)).toBeVisible();
});
