// @live plumb-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a real daemon driving Chrome over BiDi).
// The world of a run: what answered each request, what was refused, and the
// clock, each scrubbed with the chosen event.
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, test } from "../src/harness.ts";

const open = liveViewSuite();

const BASE = "http://127.0.0.1:7778/timelines";
const TAPE = "e2e/tapes/suite/runs.e2e/the-live-view-lists-every-recorded-run.json";

test("the network log says which tape or fixture answered each request", async () => {
  const { view } = await open({ run: "runs-gated" });
  await expect(view.exchange(2, "GET", `${BASE}/index.json`, 200, 0, `tape ${TAPE}, entry 0`)).toBeVisible();
  await expect(view.exchange(4, "GET", `${BASE}/checkout-pass/run.json`, 200, 0, "fixture checkout-pass-run")).toBeVisible();
});

test("a refused request is named, not left hanging", async () => {
  const { view } = await open({ run: "runs-gated" });
  await expect(view.refused(6, "GET", `${BASE}/search-running/run.json`)).toBeVisible();
  await expect(view.refusedRow(6, "GET", `${BASE}/search-running/run.json`)).toBeVisible();
});

test("choosing an earlier event scrubs the network log back to it", async () => {
  const { view } = await open({ run: "runs-gated" });
  await expect(view.exchange(10, "GET", `${BASE}/index.json`, 200, 0, `tape ${TAPE}, entry 1, a poll`)).toBeVisible();
  await view.event(11).tap();
  await expect(view.networkHeading(11)).toBeVisible();
  await expect(view.pending(10, "GET", `${BASE}/index.json`, true)).toBeVisible();
  await view.event(5).tap();
  await expect(view.refused(6, "GET", `${BASE}/search-running/run.json`)).toBeHidden();
  await expect(view.pending(10, "GET", `${BASE}/index.json`, true)).toBeHidden();
});

test("the clock shows the virtual time at the chosen event", async () => {
  const { view } = await open({ run: "runs-gated", event: 8 });
  await expect(view.clockNote("Virtual clock from 2026-01-01T09:00:00Z, seed 42")).toBeVisible();
  await expect(view.clockNote("At event 8: 2026-01-01T09:00:00.000Z, 0 ms after the start")).toBeVisible();
  await view.event(9).tap();
  await expect(view.clockNote("At event 9: 2026-01-01T09:00:30.000Z, 30000 ms after the start")).toBeVisible();
});

test("a timer that escaped the clock is listed from the event it escaped", async () => {
  const { view } = await open({ run: "runs-gated", event: 10 });
  await expect(view.clockNote("Nothing has escaped the clock by event 10.")).toBeVisible();
  await view.event(11).tap();
  await expect(view.escaped(11, "Worker setTimeout", "a timer in a dedicated worker runs on real time")).toBeVisible();
});

test("a wall-clock run says its time was not controlled", async () => {
  const { view } = await open({ run: "checkout-pass" });
  await expect(view.clockNote("Wall clock from 2026-12-19T22:00:00Z: this run's time was not controlled.")).toBeVisible();
});
