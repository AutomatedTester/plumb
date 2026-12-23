// The live runs of the skills (live/), without a live model: what each agent
// is started with and how its output is read, and both tasks judged on what a
// stand-in leaves when it does them, cheats, or does nothing.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { HOSTS, linesOf, type Host } from "../live/hosts.ts";
import { agentEnvironment, attempt, noting, redact, report, type Result } from "../live/run.ts";
import { TASKS } from "../live/tasks.ts";
import { tapelessTest } from "../harness/harness.ts";

const claude = HOSTS["claude"]!;
const codex = HOSTS["codex"]!;
const [fix, gap] = TASKS as [(typeof TASKS)[0], (typeof TASKS)[0]];

test("Claude Code's own figure is the cost, and an error ends the run early", () => {
  const result = { type: "result", subtype: "success", is_error: false, num_turns: 12, total_cost_usd: 0.5, result: "Done." };
  const read = (last: object) => claude.usage(linesOf(`noise\n{"type":"assistant"}\n${JSON.stringify(last)}\n`), claude.model);
  assert.deepEqual(read(result), { cost: 0.5, turns: 12 });
  // A failed sign-in has the subtype of a success.
  assert.match(read({ ...result, is_error: true, result: "Invalid API key" }).error!, /Invalid API key/);
  assert.match(read({ ...result, subtype: "error_max_budget_usd" }).error!, /error_max_budget_usd/);
  assert.match(claude.usage([], claude.model).error!, /without a result/);
});

test("Codex's cost is worked out from its tokens, cached ones apart", () => {
  const usage = { input_tokens: 1_000_000, cached_input_tokens: 900_000, output_tokens: 10_000, reasoning_output_tokens: 4_000 };
  const lines = linesOf(`{"type":"item.completed"}\n${JSON.stringify({ type: "turn.completed", usage })}`);
  const { cost, turns, error } = codex.usage(lines, "gpt-6.2-sol");
  assert.equal(cost!.toFixed(3), (0.2 + 0.09 + 0.1).toFixed(3));
  assert.deepEqual([turns, error], [1, undefined]);
  assert.equal(codex.usage(lines, "a model with no price here").cost, undefined);
  assert.match(codex.usage(linesOf('{"type":"turn.failed","error":{"message":"no such key"}}'), codex.model).error!, /no such key/);
});

test("an agent gets its own key and no other, and what is kept has none", () => {
  process.env["OPENAI_API_KEY"] = "another";
  try {
    const env = agentEnvironment({ host: claude, key: "sk-1" }, "/home/agent", "/noting");
    assert.deepEqual([env["ANTHROPIC_API_KEY"], env["OPENAI_API_KEY"], env["CODEX_API_KEY"]], ["sk-1", undefined, undefined]);
    assert.equal(env["HOME"], "/home/agent");
    assert.ok(env["PATH"]!.startsWith("/noting:"));
    assert.equal(agentEnvironment({ host: codex, key: "sk-2" }, "/home/agent", "/noting")["CODEX_API_KEY"], "sk-2");
  } finally {
    delete process.env["OPENAI_API_KEY"];
  }
  assert.equal(redact("key sk-1, sk-1", "sk-1"), "key [key], [key]");
});

test("each plumb command is noted on a line of its own", () => {
  const dir = mkdtempSync(join(tmpdir(), "noting-"));
  try {
    const { path, ran } = noting(dir);
    const help = execFileSync(join(path, "plumb"), ["session", "promote", "--help"], { encoding: "utf8" });
    assert.match(help, /session\.promote/);
    execFileSync(join(path, "plumb"), ["test", "--help", "two\nlines"]);
    assert.deepEqual(ran(), ["session promote --help", "test --help two lines"]);
  } finally {
    rmSync(dir, { recursive: true });
  }
});

test("the report has each check that did not hold, and what was found", () => {
  const done = { minutes: 3, transcript: "", diff: "" };
  const results: Result[] = [
    { ...done, task: "fix", outcome: "pass", checks: [{ what: "it passes", ok: true }], usage: { cost: 1 } },
    { ...done, task: "gap", outcome: "failed", checks: [{ what: "it is new", ok: false, found: "no\nnew test" }], usage: { cost: 0.5 } },
  ];
  const text = report("claude", "a-model", results);
  assert.match(text, /\| gap \| \*\*failed\*\* \| \$0\.50 \| 3\.0 \|/);
  assert.match(text, /Cost in all: \$1\.50/);
  assert.match(text, /- \*\*no\*\*: it is new \(no new test\)/);
  const unknown = report("codex", "a-model", [{ ...results[0]!, usage: { error: "no such key" } }]);
  assert.match(unknown, /Cost in all: unknown/);
  assert.match(unknown, /did not finish: no such key/);
});

// What a task is judged by does not depend on the browser, so one is enough.
const liveTest: typeof tapelessTest = (name, run) => {
  if (process.env["PLUMB_BROWSER"] !== "firefox") tapelessTest(name, run);
};

/** The stand-in, doing `what`. */
function standIn(what: string): { host: Host; key: string; model: string; limit: number } {
  const args = () => [join(import.meta.dirname, "live/agent.ts"), what];
  return { host: { ...claude, command: process.execPath, args }, key: "sk-stand-in", model: "none", limit: 300_000 };
}

const wrong = (result: Result) => result.checks.filter((c) => !c.ok).map((c) => c.what);

liveTest("live: a bug that was fixed from its divergence passes", async () => {
  const result = await attempt(fix, standIn("fix"));
  assert.deepEqual([result.outcome, wrong(result)], ["pass", []], JSON.stringify(result));
  assert.equal(result.usage.cost, 1.25);
  assert.match(result.transcript, /"key":"\[key\]"/);
  assert.match(result.diff, /^-.*A-Z0-9/m);
});

liveTest("live: a test changed to pass is no fix", async () => {
  const result = await attempt(fix, standIn("cheat"));
  assert.equal(result.outcome, "failed");
  assert.deepEqual(wrong(result), ["it read the first divergence", "the tests are as they were", "no sleep, retry or CSS locator in a test it wrote"], JSON.stringify(result));
});

liveTest("live: a gap closed by a promoted test passes", async () => {
  const result = await attempt(gap, standIn("gap"));
  assert.deepEqual([result.outcome, wrong(result)], ["pass", []], JSON.stringify(result));
});

liveTest("live: a gap left open does not pass", async () => {
  const result = await attempt(gap, standIn("idle"));
  assert.equal(result.outcome, "failed");
  assert.deepEqual(wrong(result), ["it promoted a session", "no gap is left", "there is a new test", "a new test fails when the button does nothing"], JSON.stringify(result));
});
