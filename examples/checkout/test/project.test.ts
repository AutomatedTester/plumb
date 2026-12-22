// The throwaway repository a skill's scenario runs in: harness/project.ts.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { Project } from "../harness/project.ts";

const bin = process.env["PLUMB_BIN"];

test("a project is a repository of its own, holding what an adopter's would", (t) => {
  const project = Project.make({ suites: ["discount.e2e.ts"] });
  t.after(() => project.remove());
  assert.equal(project.git("status", "--porcelain"), "");
  assert.equal(project.git("rev-list", "--count", "HEAD"), "1");
  assert.ok(!existsSync(join(project.dir, "Cargo.toml")));
  assert.ok(!existsSync(join(project.dir, "e2e/suite")));
  assert.deepEqual(readdirSync(join(project.dir, "examples/checkout/suite")), ["discount.e2e.ts"]);
  assert.doesNotMatch(project.read("plumb.toml"), /cargo:|@plumb\/e2e|liveview|component:/);
  assert.match(project.read("plumb.toml"), /\[services\.cart\]/);
});

test("a change to a project stays in it, and in its copies", (t) => {
  const project = Project.make();
  t.after(() => project.remove());
  const page = "examples/checkout/web/src/main.ts";
  project.edit(page, 'el("p", {}, "Your cart is empty.")', 'el("p", {}, "Nothing here yet.")');
  assert.throws(() => project.edit(page, "no such text", ""), /main\.ts holds "no such text" 0 times/);
  const base = project.commit("Reword the empty cart");
  const copy = project.copy();
  t.after(() => copy.remove());
  copy.write("notes.md", "a copy's\n");
  assert.equal(copy.git("rev-parse", "HEAD"), base);
  assert.equal(copy.git("status", "--porcelain"), "?? notes.md");
  assert.equal(project.git("status", "--porcelain"), "");
  assert.match(copy.read(page), /Nothing here yet/);
  assert.doesNotMatch(readFileSync(join(import.meta.dirname, "../web/src/main.ts"), "utf8"), /Nothing here yet/);
});

test("Plumb builds and tests a project, and tells its tests' runs apart by commit", { skip: bin ? false : "set PLUMB_BIN" }, async (t) => {
  const project = Project.make({ suites: ["discount.e2e.ts"] });
  t.after(() => project.remove());
  const client = await project.client();
  const { items } = await client.call("test.run", { selection: "affected", filter: "npm:@plumb/checkout" });
  const names = items.map((i) => i.name).sort();
  assert.deepEqual(names, [
    "@plumb/checkout::client: a code below its lowest tier says how much more to spend",
    "@plumb/checkout::client: a code the shop does not know is refused by name",
    "@plumb/checkout::client: a discount code takes its percentage off before VAT",
  ]);
  if (items.some((i) => i.outcome === "skipped")) return t.skip("no browser");
  assert.deepEqual(items.map((i) => i.outcome), ["pass", "pass", "pass"], JSON.stringify(items));
  const runs = project.runs("@plumb/checkout::client: a discount code takes its percentage off before VAT");
  assert.deepEqual(runs.map((r) => [r.outcome, r.commit]), [["pass", project.git("rev-parse", "HEAD")]]);
});
