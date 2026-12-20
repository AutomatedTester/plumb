// The tree probe ships to the daemon as generated/tree.js, a plain script the
// daemon embeds and injects over WebDriver BiDi. It must match src/tree.ts.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { bundle } from "../scripts/bundle.ts";

const src = readFileSync(new URL("../src/tree.ts", import.meta.url), "utf8");

test("the tree probe imports nothing, so it can be injected as one script", () => {
  assert.doesNotMatch(src, /^\s*import\s/m);
});

test("generated/tree.js is up to date (npm run bundle -w probe/web)", () => {
  const committed = readFileSync(new URL("../generated/tree.js", import.meta.url), "utf8");
  assert.equal(committed, bundle(src));
});

test("the bundle is a plain script: no exports and no types", () => {
  const out = bundle(src);
  assert.doesNotMatch(out, /^\s*export\s/m);
  assert.doesNotMatch(out, /^\s*(interface|type)\s/m);
  assert.match(out, /function createTreeProbe\(/);
});

test("the bundle keeps the source's text as it is, apart from types and exports", () => {
  const sample = "export function f() {\n  return `a  \n\n\n\nb`;\n}\nconst s = 'x';   \n";
  const out = bundle(sample);
  assert.ok(out.includes("function f() {\n  return `a  \n\n\n\nb`;\n}"), out);
  assert.ok(out.includes("const s = 'x';   "), out);
});
