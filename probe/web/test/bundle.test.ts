// The probes ship to the daemon as generated/<name>.js: src/<name>.ts and
// what it imports (the tree probe uses the Selenium atoms) bundled into one
// plain script that the daemon embeds and injects over WebDriver BiDi.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { bundle } from "../scripts/bundle.ts";

test("generated/tree.js is up to date (npm run bundle -w probe/web)", async () => {
  const committed = readFileSync(new URL("../generated/tree.js", import.meta.url), "utf8");
  assert.equal(committed, await bundle());
});

test("the bundle is one plain script that defines __plumbTree", async () => {
  const out = await bundle();
  assert.doesNotMatch(out, /^\s*(import|export)\s/m);
  assert.match(out, /var __plumbTree\b/);
  // It evaluates as a function body without a DOM, and only touches the DOM
  // when the probe starts.
  const probe = new Function(`${out}\nreturn __plumbTree;`)() as Record<string, unknown>;
  assert.equal(typeof probe["createTreeProbe"], "function");
});

test("the bundle carries the Selenium atoms' accessibility snapshot", async () => {
  const out = await bundle();
  assert.match(out, /accessibility/i);
  assert.match(readFileSync(new URL("../src/tree.ts", import.meta.url), "utf8"), /@selenium\/atoms/);
});

test("the bundle carries the atoms' licence notice", async () => {
  const out = await bundle();
  assert.match(out, /Software Freedom Conservancy/);
  assert.match(out, /Apache License, Version 2\.0/);
});

test("generated/idle.js is up to date (npm run bundle -w probe/web)", async () => {
  const committed = readFileSync(new URL("../generated/idle.js", import.meta.url), "utf8");
  assert.equal(committed, await bundle("idle"));
});

test("the idle probe's bundle is one plain script that defines __plumbIdle", async () => {
  const out = await bundle("idle");
  assert.doesNotMatch(out, /^\s*(import|export)\s/m);
  const probe = new Function(`${out}\nreturn __plumbIdle;`)() as Record<string, unknown>;
  assert.equal(typeof probe["startIdle"], "function");
});

test("generated/clock.js is up to date (npm run bundle -w probe/web)", async () => {
  const committed = readFileSync(new URL("../generated/clock.js", import.meta.url), "utf8");
  assert.equal(committed, await bundle("clock"));
});

test("the clock probe's bundle is one plain script that defines __plumbClock", async () => {
  const out = await bundle("clock");
  assert.doesNotMatch(out, /^\s*(import|export)\s/m);
  const probe = new Function(`${out}\nreturn __plumbClock;`)() as Record<string, unknown>;
  assert.equal(typeof probe["installClock"], "function");
});
