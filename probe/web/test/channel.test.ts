import { test } from "node:test";
import assert from "node:assert/strict";
import { CHANNEL } from "../src/index.ts";

test("the probe names the channel the daemon listens on", () => {
  assert.equal(CHANNEL, "plumb.probe");
});
