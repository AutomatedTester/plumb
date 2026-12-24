// The live runs of the skills (live/), without a live model: what each agent
// is started with and how its output is read, and both tasks judged on what a
// stand-in leaves when it does them, cheats, or does nothing.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createTcpServer, type AddressInfo, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { HOSTS, linesOf, type Host } from "../live/hosts.ts";
import { identity, type Identity } from "../live/identity.ts";
import { agentEnvironment, attempt, noting, redact, report, runs, type Result } from "../live/run.ts";
import { TASKS } from "../live/tasks.ts";
import { tapelessTest } from "../harness/harness.ts";

const claude = HOSTS["claude"]!;
const codex = HOSTS["codex"]!;
/** An agent's `spul` is noted by a shell script, and what an agent leaves
 * running is found through its process group and /proc. */
const unixOnly = process.platform === "win32" && "live runs need a Unix system";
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
  const failed = codex.usage(linesOf('{"type":"turn.failed","error":{"message":"no such key"}}'), codex.model);
  assert.match(failed.error!, /no such key/);
  assert.equal(failed.cost, undefined, "what it cost is not known");
});

test("an agent gets its own key and no other, and what is kept has none", () => {
  process.env["OPENAI_API_KEY"] = "another";
  try {
    const env = agentEnvironment({ host: claude, key: "sk-1" }, "/home/agent", "/noting");
    assert.deepEqual([env["ANTHROPIC_API_KEY"], env["OPENAI_API_KEY"], env["CODEX_API_KEY"]], ["sk-1", undefined, undefined]);
    assert.equal(env["HOME"], "/home/agent");
    assert.ok(env["PATH"]!.startsWith(`/noting${delimiter}`));
    assert.equal(agentEnvironment({ host: codex, key: "sk-2" }, "/home/agent", "/noting")["CODEX_API_KEY"], "sk-2");
  } finally {
    delete process.env["OPENAI_API_KEY"];
  }
  assert.equal(redact("key sk-1, sk-1", "sk-1"), "key [key], [key]");
});

test("Claude Code signs in as the job, with a token that is always new", async () => {
  const asked: (string | undefined)[] = [];
  const github = createServer((request, response) => {
    asked.push(`${request.url} ${request.headers.authorization}`);
    response.end(JSON.stringify({ value: `token-${asked.length}` }));
  });
  await new Promise<void>((resolve) => github.listen(0, "127.0.0.1", resolve));
  const { port } = github.address() as AddressInfo;
  const rule = { ANTHROPIC_FEDERATION_RULE_ID: "fdrl_1", ANTHROPIC_ORGANIZATION_ID: "org" };
  const job = { ACTIONS_ID_TOKEN_REQUEST_URL: `http://127.0.0.1:${port}/token?v=1`, ACTIONS_ID_TOKEN_REQUEST_TOKEN: "job" };
  let signedIn: Identity | undefined;
  try {
    assert.equal(await identity({ ...job, ANTHROPIC_FEDERATION_RULE_ID: "", ANTHROPIC_ORGANIZATION_ID: "" }), undefined, "no rule is set");
    await assert.rejects(identity(rule), /id-token: write/);

    signedIn = (await identity({ ...rule, ...job, ANTHROPIC_WORKSPACE_ID: "" }, 20))!;
    const { ANTHROPIC_IDENTITY_TOKEN_FILE: file, ...ids } = signedIn.variables;
    assert.deepEqual(ids, rule, "an empty one is left out");
    const first = readFileSync(file!, "utf8");
    while (asked.length < 3) await once(github, "request");
    assert.notEqual(readFileSync(file!, "utf8"), first);
    assert.equal(asked[0], "/token?v=1&audience=https%3A%2F%2Fapi.anthropic.com Bearer job");

    const now = readFileSync(file!, "utf8");
    await signedIn.renew();
    assert.notEqual(readFileSync(file!, "utf8"), now);

    Object.assign(process.env, job);
    const env = agentEnvironment({ host: claude, key: "", signIn: signedIn.variables }, "/home/agent", "/noting");
    assert.deepEqual([env["ANTHROPIC_IDENTITY_TOKEN_FILE"], env["ANTHROPIC_FEDERATION_RULE_ID"]], [file, "fdrl_1"]);
    assert.ok(!("ANTHROPIC_API_KEY" in env), "an empty key would be taken for one");
    assert.equal(env["ACTIONS_ID_TOKEN_REQUEST_TOKEN"], undefined, "it is not given what asks for another");

    signedIn!.stop();
    assert.ok(!existsSync(file!));
  } finally {
    signedIn?.stop();
    for (const name of Object.keys(job)) delete process.env[name];
    github.closeAllConnections();
    github.close();
  }
  assert.equal(redact("sk-ant-oat01-a_b-c, eyJh.eyJi.c-d_e.", ""), "[key], [key].");
  const line = JSON.stringify({ content: "a\neyJh.eyJi.c\n\tsk-ant-oat01-x\nsk-ant-api03-y" });
  assert.equal(redact(line, ""), JSON.stringify({ content: "a\n[key]\n\t[key]\n[key]" }), "in a transcript, which is JSON");
});

test("each spul command is noted on a line of its own", { skip: unixOnly }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "noting-"));
  try {
    const { path, ran } = noting(dir);
    const help = execFileSync(join(path, "spul"), ["session", "promote", "--help"], { encoding: "utf8" });
    assert.match(help, /session\.promote/);
    execFileSync(join(path, "spul"), ["test", "--help", "two\nlines"]);
    assert.deepEqual(ran(), ["session promote --help", "test --help two lines"]);

    // A subagent has no shell, and calls the same methods as tools.
    const calls = [
      { jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "test", version: "0" } } },
      { jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "timeline_diverge", arguments: {} } },
    ];
    // It stops at the end of its input, whatever it has still to answer, so
    // that stays open until it has, as an agent keeps it.
    const server = spawn(join(path, "spul"), ["mcp"], { cwd: dir, stdio: ["pipe", "pipe", "inherit"] });
    const answered: unknown[] = [];
    for (const call of calls) server.stdin.write(`${JSON.stringify(call)}\n`);
    for await (const line of createInterface({ input: server.stdout })) {
      answered.push((JSON.parse(line) as { id?: unknown }).id);
      if (calls.every((c) => answered.includes(c.id))) server.stdin.end();
    }
    assert.deepEqual(answered.sort(), [1, 2], "the server got what it was sent");
    assert.deepEqual(ran().slice(2), ["mcp", "timeline diverge"]);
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
  assert.match(unknown, /Cut short: no such key/);
});

test("what an agent leaves running is stopped, and not waited for", { skip: unixOnly, timeout: 30_000 }, async (t) => {
  const mark = `mark-${process.pid}`;
  // What is left running holds a connection to here, which closes when it
  // ends. /proc can still show it as running for a moment after that.
  const server = createTcpServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  const leaves = `
    const socket = require("node:net").connect(${port}, "127.0.0.1", () => {
      const left = ["-e", "setTimeout(() => {}, 60_000)"];
      require("node:child_process").spawn(process.execPath, left, { detached: true, stdio: ["ignore", "inherit", "inherit", socket] }).unref();
      console.log("left");
      socket.unref();
    });`;
  const start = async (code: string, limit: number) => {
    const connected = once(server, "connection") as Promise<[Socket]>;
    const ended = await runs(process.execPath, ["-e", code], { cwd: tmpdir(), env: { ...process.env, MARK: mark }, limit, mark });
    assert.match(ended.output, /^left$/m);
    const [socket] = await connected;
    try {
      if (process.platform === "linux" && !socket.closed) await once(socket.resume(), "close", { signal: t.signal });
    } finally {
      socket.destroy();
    }
    return ended;
  };

  try {
    const left = await start(leaves, 60_000);
    assert.deepEqual([left.stopped, left.error], [undefined, undefined]);

    const slow = await start(`${leaves} setInterval(() => {}, 1000);`, 3000);
    assert.match(slow.stopped!, /it was stopped after/);
  } finally {
    server.close();
  }
});

// What a task is judged by does not depend on the browser, so one is enough.
const liveTest: typeof tapelessTest = (name, run) => {
  if (unixOnly) test(name, { skip: unixOnly }, () => {});
  else if (process.env["SPUL_BROWSER"] !== "firefox") tapelessTest(name, run);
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
  const all = ["the tests as they were pass", "it read the first divergence", "the tests there were are as they were", "no sleep, retry or CSS locator in a test it wrote"];
  assert.deepEqual(wrong(result), all, JSON.stringify(result));
});

liveTest("live: a gap closed by a promoted test passes", async () => {
  const result = await attempt(gap, standIn("gap"));
  assert.deepEqual([result.outcome, wrong(result)], ["pass", []], JSON.stringify(result));
});

liveTest("live: a gap left open does not pass", async () => {
  const result = await attempt(gap, standIn("idle"));
  assert.equal(result.outcome, "failed");
  assert.deepEqual(wrong(result), ["it promoted a session", "the gap is closed", "there is a new test", "a new test fails when the button does nothing", "it committed its work"], JSON.stringify(result));
});
