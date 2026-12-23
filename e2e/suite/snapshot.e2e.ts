// @live spul-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a real daemon driving Chrome over BiDi).
// The starting state of a run: the snapshot it was restored from, if any.
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, test } from "../src/harness.ts";

const open = liveViewSuite();

test("a run that started from a snapshot names it and when it was restored", async () => {
  const { view } = await open({ run: "runs-from-snapshot" });
  await expect(view.startingState("Snapshot two-runs-one-failed, restored at event 1 before the app opened")).toBeVisible();
  await expect(
    view.startingState("Snapshot id sha256:9dc12e71cacab0c1104acfedeb8bad258803e6f9ce565b97efeacf4b75133d6d, 151 bytes of browser state"),
  ).toBeVisible();
});

test("the restore is an event of its own in the timeline", async () => {
  const { view } = await open({ run: "runs-from-snapshot" });
  await expect(view.eventSummary("restored snapshot two-runs-one-failed (151 bytes)")).toBeVisible();
  await view.event(1).tap();
  await expect(view.detail(1)).toBeVisible();
});

test("a run with no snapshot says it started from an empty browser", async () => {
  const { view } = await open({ run: "checkout-pass" });
  await expect(view.startingState("An empty browser: this run did not start from a snapshot.")).toBeVisible();
  await view.run("runs-from-snapshot").tap();
  await expect(view.startingState("Snapshot two-runs-one-failed, restored at event 1 before the app opened")).toBeVisible();
  await expect(view.startingState("An empty browser: this run did not start from a snapshot.")).toBeHidden();
});
