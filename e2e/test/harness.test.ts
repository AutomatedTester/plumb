// The harness names the test each session checks, so the run Plumb records
// for it carries the same name as the test's result.
import assert from "node:assert/strict";
import type { Session } from "../../client/ts/src/index.ts";
import { liveViewSuite, sessionOptions, test } from "../src/harness.ts";

const open = liveViewSuite();

test("a session opened in a test is named after that test", async () => {
  assert.deepEqual(sessionOptions(), { test: "@plumb/e2e::a session opened in a test is named after that test" });
});

// A session a test opened ends with that test, so its browser is gone
// before the next test starts its own.
let opened: Session | undefined;

test("a test opens a session", async () => {
  ({ session: opened } = await open());
});

test("the session a test opened has ended once the test is over", async () => {
  await assert.rejects(opened!.end(), /no session "sim-session-\d+"/);
});
