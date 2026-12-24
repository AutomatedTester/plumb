// The npm scripts and stages of the suites run in whatever shell npm finds:
// sh, or cmd.exe on Windows. What only one of them has is in run-suite.ts.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { after, test } from "node:test";
import { suiteRun } from "../src/run-suite.ts";
import { STAGES } from "../src/stages.ts";

const repo = resolve(import.meta.dirname, "../..");
const dir = mkdtempSync(join(tmpdir(), "run-suite-"));
after(() => rmSync(dir, { recursive: true }));

test("no script or stage needs a Unix shell", () => {
  const commands = STAGES.map((s): [string, string] => [`stage ${s.name}`, s.command]);
  for (const path of ["e2e", "examples/checkout"]) {
    const { scripts } = JSON.parse(readFileSync(join(repo, path, "package.json"), "utf8")) as { scripts: Record<string, string> };
    for (const [name, command] of Object.entries(scripts)) commands.push([`${path}: ${name}`, command]);
  }
  // Variables set or read, single quotes, and the programs `true` and `rm`.
  const unix = /(^|&& )(\w+=|(true|rm|cp|mkdir)\b)|[$'`]/;
  assert.deepEqual(commands.filter(([, command]) => unix.test(command)), []);
});

test("a suite runs with the variables it is given, one file at a time when it records", () => {
  const run = suiteRun(["SPUL_E2E_DAEMON=spul", "--test-timeout=1000", "suite/*.ts"], { HOME: "/h" });
  assert.deepEqual(run, { args: ["--test", "--test-timeout=1000", "suite/*.ts"], env: { HOME: "/h", SPUL_E2E_DAEMON: "spul" } });
  const one = ["--test", "--test-concurrency=1", "suite/*.ts"];
  assert.deepEqual(suiteRun(["suite/*.ts"], { SPUL_RECORD_TAPES: "1" }).args, one);
  assert.deepEqual(suiteRun(["SPUL_RECORD_TAPES=1", "suite/*.ts"], {}).args, one);
});

test("a suite's exit code is its tests'", () => {
  const passes = "import { test } from 'node:test'; test('it is given the variable', () => { if (process.env.GIVEN !== 'yes') throw new Error('no'); });";
  writeFileSync(join(dir, "a.mjs"), passes);
  const { NODE_TEST_CONTEXT, NODE_OPTIONS, ...env } = process.env;
  const run = (given: string) => spawnSync(process.execPath, [join(repo, "e2e/src/run-suite.ts"), given, join(dir, "a.mjs")], { env }).status;
  assert.deepEqual([run("GIVEN=yes"), run("GIVEN=no")], [0, 1]);
});
