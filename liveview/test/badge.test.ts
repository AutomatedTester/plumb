// The outcome badge on its own, through its semantic outline. Its
// component tests (badge.component.ts) mount it in a real browser.
import { test } from "node:test";
import assert from "node:assert/strict";
import { find, outline } from "../src/outline.ts";
import { OutcomeBadge } from "../src/badge.ts";

test("the badge is a status named by its outcome", () => {
  for (const outcome of ["pass", "fail", "tool_error", "running"] as const) {
    const ax = outline(OutcomeBadge({ outcome }));
    assert.equal(find(ax, { role: "status", name: `Outcome: ${outcome}` }).length, 1, outcome);
  }
});
