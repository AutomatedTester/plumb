import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { lintFile, lintDir } from "../src/lint.ts";

const header = "// @live plumb-daemon: the daemon this suite talks to\n";

test("a clean suite file has no findings", () => {
  assert.deepEqual(lintFile("ok.e2e.ts", `${header}await app.button("Pay").tap();\n`), []);
});

test("a suite file must declare its live dependency in its header", () => {
  assert.deepEqual(lintFile("x.e2e.ts", `await app.button("Pay").tap();\n`), [
    { file: "x.e2e.ts", line: 1, rule: "live-header", text: "the first comment lines must declare `// @live <dependency>: <why>`" },
  ]);
});

const banned: [string, string][] = [
  ["await new Promise((r) => setTimeout(r, 100));", "sleep"],
  ["setInterval(check, 10);", "sleep"],
  ["setImmediate(next);", "sleep"],
  ['import { setTimeout } from "node:timers/promises";', "sleep"],
  ["await sleep(5);", "sleep"],
  ["await delay(5);", "sleep"],
  ["await page.waitForTimeout(100);", "wait"],
  ["await waitFor(() => ready);", "wait"],
  ["await waitUntil(done);", "wait"],
  ["Atomics.wait(buf, 0, 0, 10);", "wait"],
  ["await retry(() => tap());", "retry"],
  ["for (let attempt = 0; attempt < 3; attempt++) {}", "retry"],
  ['test("x", { retries: 2 }, fn);', "retry"],
  ["while (!(await isVisible())) {}", "poll"],
  ["await poll(() => ready);", "poll"],
  ["for (;;) { if (await ready()) break; }", "poll"],
  ['const { setTimeout: nap } = await import("node:timers/promises");', "sleep"],
  ["const label = `${await sleep(1)}`;", "sleep"],
  ['const quote = /"/; await sleep(1);', "sleep"],
];

for (const [code, rule] of banned) {
  test(`flags ${rule}: ${code}`, () => {
    const findings = lintFile("bad.e2e.ts", `${header}${code}\n`);
    assert.equal(findings.length, 1, JSON.stringify(findings));
    assert.equal(findings[0]?.rule, rule);
    assert.equal(findings[0]?.line, 2);
  });
}

test("comments and strings do not count", () => {
  const code = `${header}// no sleep(1) here, and no setTimeout either\nawait app.button("retry").tap(); /* waitFor */\n`;
  assert.deepEqual(lintFile("ok.e2e.ts", code), []);
});

test("a regex or template string is not mistaken for code", () => {
  assert.deepEqual(lintFile("ok.e2e.ts", `${header}const re = /sleep\\(/; const s = \`wait for \${name}\`;\n`), []);
});

test("the e2e suite itself is lint-clean and has at least 10 tests", () => {
  const { findings, files, tests } = lintDir(join(import.meta.dirname, "../suite"));
  assert.deepEqual(findings, []);
  assert.ok(files > 0);
  assert.ok(tests >= 10, `only ${tests} tests`);
});

test("the helpers every suite file imports are lint-clean too", () => {
  const src = join(import.meta.dirname, "../src");
  for (const file of ["liveview.ts", "harness.ts"]) {
    const { findings } = lintDir(src, (name) => name === file, false);
    assert.deepEqual(findings, [], file);
  }
});
