// Runs an agent on a task, in a project of its own that has nothing of
// Plumb's but what `plumb init` writes, and judges what it leaves.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { delimiter, join, resolve } from "node:path";
import { environment, plumb, Project } from "../harness/project.ts";
import { HOSTS, linesOf, type Host, type Usage } from "./hosts.ts";
import type { Check, Task } from "./tasks.ts";

/** Where what is built goes, which git ignores. */
const TARGET = resolve(import.meta.dirname, "../../../target");

export interface Options {
  host: Host;
  key: string;
  model: string;
  /** How long the agent may take, in milliseconds. */
  limit: number;
}

/** `failed` is the agent's or the skills' doing. `unknown` means that the
 * agent could not run to its end, which says nothing of the skills. */
export interface Result {
  task: string;
  outcome: "pass" | "failed" | "unknown";
  checks: Check[];
  usage: Usage;
  minutes: number;
  /** What the agent printed, and what it changed, without the key. */
  transcript: string;
  diff: string;
}

/** Leaves a key out of what is kept: what a run keeps can be downloaded. */
export function redact(text: string, key: string): string {
  return key === "" ? text : text.replaceAll(key, "[key]");
}

/** A `plumb` that notes each command before it runs it, in `dir`. */
export function noting(dir: string): { path: string; ran: () => string[] } {
  const log = join(dir, "ran");
  const path = join(dir, "bin");
  mkdirSync(path);
  writeFileSync(log, "");
  const quoted = (s: string) => `'${s.replaceAll("'", "'\\''")}'`;
  const script = `#!/bin/sh\nprintf '%s\\n' "$(printf '%s ' "$@" | tr '\\n' ' ')" >> ${quoted(log)}\nexec ${quoted(plumb())} "$@"\n`;
  writeFileSync(join(path, "plumb"), script, { mode: 0o755 });
  return { path, ran: () => readFileSync(log, "utf8").split("\n").map((l) => l.trim()).filter(Boolean) };
}

/** The agent's variables: the key it reads, a home with nothing in it, and
 * no other vendor's key. */
export function agentEnvironment({ host, key }: Pick<Options, "host" | "key">, home: string, path: string): NodeJS.ProcessEnv {
  const env = environment();
  for (const { key: name, reads } of Object.values(HOSTS)) {
    delete env[name];
    delete env[reads];
  }
  const person = { NAME: "Checkout", EMAIL: "checkout@example.com" };
  return {
    ...env,
    HOME: home,
    PATH: [path, env["PATH"]].join(delimiter),
    ...Object.fromEntries(["AUTHOR", "COMMITTER"].flatMap((who) => Object.entries(person).map(([what, value]) => [`GIT_${who}_${what}`, value]))),
    [host.reads]: key,
  };
}

/** Runs a command to its end, or stops it and what it started at `limit`. */
function runs(command: string, args: string[], options: { cwd: string; env: NodeJS.ProcessEnv; limit: number }): Promise<{ output: string; error?: string }> {
  const { cwd, env, limit } = options;
  return new Promise((resolve) => {
    // A group of its own, so that what it left running goes with it.
    const child = spawn(command, args, { cwd, env, detached: true, stdio: ["ignore", "pipe", "pipe"] });
    const stop = () => {
      try {
        if (child.pid !== undefined) process.kill(-child.pid, "SIGKILL");
      } catch {
        // It has all ended.
      }
    };
    let output = "";
    let error: string | undefined;
    child.stdout.setEncoding("utf8").on("data", (text: string) => (output += text));
    child.stderr.setEncoding("utf8").on("data", (text: string) => (output += text));
    const timer = setTimeout(() => {
      error = `it was stopped after ${Math.round(limit / 60_000)} minutes`;
      stop();
    }, limit);
    child.once("error", (e) => {
      clearTimeout(timer);
      resolve({ output, error: `cannot start ${command}: ${e.message}` });
    });
    child.once("exit", (code, signal) => {
      clearTimeout(timer);
      if (code !== 0) error ??= `it exited with ${code ?? signal}`;
      stop();
    });
    child.once("close", () => resolve({ output, ...(error === undefined ? {} : { error }) }));
  });
}

/** A project with what `plumb init` writes, as one that adopted Plumb has. */
async function adopted(task: Task): Promise<Project> {
  const project = Project.make({ suites: task.suites });
  try {
    project.write("CLAUDE.md", "# The checkout\n\nA small shop: `examples/checkout`.\n");
    const { code, stderr } = await project.plumb(["init", "--agents", "agents,claude"]);
    if (code !== 0) throw new Error(`plumb init failed: ${stderr}`);
    project.commit("Set up Plumb for agents");
    return project;
  } catch (error) {
    await project.remove();
    throw error;
  }
}

export async function attempt(task: Task, options: Options): Promise<Result> {
  const { host, key, model, limit } = options;
  const project = await adopted(task);
  // Not in the temporary directory, where Codex does not put its helpers.
  mkdirSync(TARGET, { recursive: true });
  const own = mkdtempSync(join(TARGET, "agent-"));
  try {
    const start = await task.seed(project);
    await project.stop();
    const home = join(own, "home");
    mkdirSync(home);
    const noted = noting(own);

    const began = Date.now();
    const env = agentEnvironment(options, home, noted.path);
    const { output, error } = await runs(host.command, host.args(task.prompt, model), { cwd: project.dir, env, limit });
    const minutes = (Date.now() - began) / 60_000;

    const usage = host.usage(linesOf(output), model);
    let cut = usage.error ?? error;
    // A project that cannot be judged must not lose what the run cost.
    const checks = await task.judge(project, start, noted.ran()).catch((e: unknown): Check[] => {
      cut ??= `what it left cannot be judged: ${String(e)}`;
      return [{ what: "what it left can be judged", ok: false, found: String(e) }];
    });
    const reached = checks.every((c) => c.ok);
    return {
      task: task.name,
      outcome: reached ? "pass" : cut === undefined ? "failed" : "unknown",
      checks,
      usage: { ...usage, ...(cut === undefined ? {} : { error: redact(cut, key) }) },
      minutes,
      transcript: redact(output, key),
      diff: redact(project.git("diff", start.commit), key),
    };
  } finally {
    await project.remove();
    rmSync(own, { recursive: true, force: true });
  }
}

/** The results as Markdown, for a person who reads only this. */
export function report(name: string, model: string, results: Result[]): string {
  const mark = { pass: "pass", failed: "**failed**", unknown: "could not tell" };
  const dollars = (cost: number | undefined) => (cost === undefined ? "unknown" : `$${cost.toFixed(2)}`);
  const line = (text: string) => text.replaceAll(/\s+/g, " ").slice(0, 500);
  const costs = results.map((r) => r.usage.cost);
  const total = costs.some((c) => c === undefined) ? undefined : costs.reduce<number>((all, c) => all + c!, 0);
  return [
    `## Plumb's skills with ${name} (${model})`,
    "",
    "| Task | Result | Cost | Minutes |",
    "| --- | --- | --- | --- |",
    ...results.map((r) => `| ${r.task} | ${mark[r.outcome]} | ${dollars(r.usage.cost)} | ${r.minutes.toFixed(1)} |`),
    "",
    `Cost in all: ${dollars(total)}, by list prices.`,
    ...results.flatMap((r) => [
      "",
      `### ${r.task}`,
      "",
      ...(r.usage.error === undefined ? [] : [`The agent did not finish: ${line(r.usage.error)}`, ""]),
      ...r.checks.map((c) => `- ${c.ok ? "yes" : "**no**"}: ${c.what}${c.found === undefined ? "" : ` (${line(c.found)})`}`),
    ]),
    "",
  ].join("\n");
}
