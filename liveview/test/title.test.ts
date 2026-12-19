import { test } from "node:test";
import assert from "node:assert/strict";
import { TITLE } from "../src/index.ts";

test("the live view has a title for its document", () => {
  assert.equal(TITLE, "Plumb live view");
});
