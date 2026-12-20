// The harness names the test each session checks, so the run Plumb records
// for it carries the same name as the test's result.
import assert from "node:assert/strict";
import { sessionOptions, test } from "../src/harness.ts";

test("a session opened in a test is named after that test", async () => {
  assert.deepEqual(sessionOptions(), { test: "@plumb/e2e::a session opened in a test is named after that test" });
});
