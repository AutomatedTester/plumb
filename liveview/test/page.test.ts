// The build writes dist/index.html, the page `plumb view` serves: the same
// page this package's own server answers `/` with.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { page } from "../src/server.ts";

test("the build writes dist/index.html, the live view's page (npm run build -w liveview)", () => {
  const built = readFileSync(new URL("../dist/index.html", import.meta.url), "utf8");
  assert.equal(built, page());
});
