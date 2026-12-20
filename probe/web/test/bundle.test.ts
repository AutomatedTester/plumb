// The probes ship to the daemon as generated/<name>.js, plain scripts the
// daemon embeds and injects over WebDriver BiDi. Each must match its source.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { bundle, PROBES } from "../scripts/bundle.ts";

const src = readFileSync(new URL("../src/tree.ts", import.meta.url), "utf8");

test("the tree probe imports nothing, so it can be injected as one script", () => {
  assert.doesNotMatch(src, /^\s*import\s/m);
});

for (const name of PROBES) {
  const source = readFileSync(new URL(`../src/${name}.ts`, import.meta.url), "utf8");

  test(`the ${name} probe imports nothing, so it can be injected as one script`, () => {
    assert.doesNotMatch(source, /^\s*import\s/m);
  });

  test(`generated/${name}.js is up to date (npm run bundle -w probe/web)`, () => {
    const committed = readFileSync(new URL(`../generated/${name}.js`, import.meta.url), "utf8");
    assert.equal(committed, bundle(source, name));
  });

  test(`generated/${name}.js is a plain script: no exports and no types`, () => {
    const out = bundle(source, name);
    assert.doesNotMatch(out, /^\s*export\s/m);
    assert.doesNotMatch(out, /^\s*(interface|type)\s/m);
    assert.ok(out.startsWith(`// Generated from probe/web/src/${name}.ts`), out.slice(0, 80));
  });
}

test("the idle probe's entry point is in its bundle", () => {
  const idle = readFileSync(new URL("../src/idle.ts", import.meta.url), "utf8");
  assert.match(bundle(idle, "idle"), /function startIdle\(/);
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
