// Runs an agent on a task, in a project of its own that has nothing of
// Spul's but what `spul init` writes, and judges what it leaves.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { delimiter, join, resolve } from "node:path";
import { environment, spul, Project } from "../harness/project.ts";
import { HOSTS, linesOf, type Host, type Usage } from "./hosts.ts";
import { SIGN_IN } from "./identity.ts";
import type { Check, Task } from "./tasks.ts";

/** Where what is built goes, which git ignores. */
const TARGET = resolve(import.meta.dirname, "../../../target");

export interface Options {
  host: Host;
  /** Empty when the agent signs in without one. */
  key: string;
  /** The variables it signs in with then. */
  signIn?: Record<string, string>;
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

/** Leaves keys out of what is kept, as what a run keeps can be downloaded:
 * the key it was given, any other of Anthropic's, and identity tokens. */
export function redact(text: string, key: string): string {
  const rest = key === "" ? text : text.replaceAll(key, "[key]");
  // In JSON, what comes before one may be the n of a new line.
  return rest.replace(/sk-ant-[\w-]+|eyJ[\w-]+\.[\w-]+\.[\w-]+/g, "[key]");
}

/** A `spul` that notes each command before it runs it, in `dir`, and each
 * tool called through `spul mcp` as the command it is. */
export function noting(dir: string): { path: string; ran: () => string[] } {
  const log = join(dir, "ran");
  const path = join(dir, "bin");
  mkdirSync(path);
  writeFileSync(log, "");
  const quoted = (s: string) => `'${s.replaceAll("'", "'\\''")}'`;
  const script = [
    "#!/bin/sh",
    `printf '%s\\n' "$(printf '%s ' "$@" | tr '\\n' ' ')" >> ${quoted(log)}`,
    `if [ "$1" = mcp ]; then tee -a ${quoted(log)} | ${quoted(spul())} "$@"; exit; fi`,
    `exec ${quoted(spul())} "$@"`,
    "",
  ].join("\n");
  writeFileSync(join(path, "spul"), script, { mode: 0o755 });
  const command = (line: string) => {
    const [message] = linesOf(line);
    if (!message) return line.trim();
    const { name } = (message["params"] ?? {}) as { name?: string };
    return message["method"] === "tools/call" && name ? name.replace("_", " ") : "";
  };
  return { path, ran: () => readFileSync(log, "utf8").split("\n").map(command).filter(Boolean) };
}

/** The agent's variables: what it signs in with, a home with nothing in it,
 * and no other vendor's key. */
export function agentEnvironment({ host, key, signIn }: Pick<Options, "host" | "key" | "signIn">, home: string, path: string): NodeJS.ProcessEnv {
  const env = environment();
  for (const { key: name, reads } of Object.values(HOSTS)) {
    delete env[name];
    delete env[reads];
  }
  for (const name of SIGN_IN) delete env[name];
  const person = { NAME: "Checkout", EMAIL: "checkout@example.com" };
  return {
    ...env,
    HOME: home,
    PATH: [path, env["PATH"]].join(delimiter),
    ...Object.fromEntries(["AUTHOR", "COMMITTER"].flatMap((who) => Object.entries(person).map(([what, value]) => [`GIT_${who}_${what}`, value]))),
    // An empty key would be taken for one.
    ...(key === "" ? signIn : { [host.reads]: key }),
  };
}

/** The processes that have `mark` in their environment: what an agent
 * started, though its shells have groups of their own. Linux only. */
function marked(mark: string): number[] {
  if (!existsSync("/proc/self/environ")) return [];
  return readdirSync("/proc").filter((pid) => /^\d+$/.test(pid) && Number(pid) !== process.pid).filter((pid) => {
    try {
      return readFileSync(`/proc/${pid}/environ`, "utf8").includes(mark);
    } catch {
      return false; // It has ended, or is not ours.
    }
  }).map(Number);
}

function kill(pid: number): void {
  try {
    process.kill(pid, "SIGKILL");
  } catch {
    // It has ended.
  }
}

export interface Ended {
  output: string;
  /** It was stopped at the limit. */
  stopped?: string;
  error?: string;
}

/** Runs a command to its end, or stops it at `limit`, and then whatever it
 * left running, which has `mark` in its environment. */
export function runs(command: string, args: string[], options: { cwd: string; env: NodeJS.ProcessEnv; limit: number; mark: string }): Promise<Ended> {
  const { cwd, env, limit, mark } = options;
  return new Promise((resolve) => {
    const child = spawn(command, args, { cwd, env, detached: true, stdio: ["ignore", "pipe", "pipe"] });
    const stop = () => {
      if (child.pid !== undefined) kill(-child.pid);
      marked(mark).forEach(kill);
    };
    // As when a person ends this with Ctrl-C.
    process.once("exit", stop);
    const ended: Ended = { output: "" };
    const take = (text: string) => (ended.output += text);
    child.stdout.setEncoding("utf8").on("data", take);
    child.stderr.setEncoding("utf8").on("data", take);
    const timer = setTimeout(() => {
      ended.stopped = `it was stopped after ${Math.round(limit / 60_000)} minutes`;
      stop();
    }, limit);
    const finish = () => {
      clearTimeout(timer);
      process.off("exit", stop);
      resolve(ended);
    };
    child.once("error", (e) => {
      ended.error = `cannot start ${command}: ${e.message}`;
      finish();
    });
    child.once("exit", (code, signal) => {
      clearTimeout(timer);
      if (code !== 0) ended.error = `it exited with ${code ?? signal}`;
      stop();
      // What still holds its output, if anything, is not waited for.
      setTimeout(() => (child.stdout.destroy(), child.stderr.destroy()), 5000).unref();
    });
    child.once("close", finish);
  });
}

/** A project with what `spul init` writes, as one that adopted Spul has. */
async function adopted(task: Task): Promise<Project> {
  const project = Project.make({ suites: task.suites });
  try {
    project.write("CLAUDE.md", "# The checkout\n\nA small shop: `examples/checkout`.\n");
    const { code, stderr } = await project.spul(["init", "--agents", "agents,claude"]);
    if (code !== 0) throw new Error(`spul init failed: ${stderr}`);
    project.commit("Set up Spul for agents");
    return project;
  } catch (error) {
    await project.remove();
    throw error;
  }
}

/** What a task came to when there was nothing to judge. */
export function untold(task: Task, error: unknown): Result {
  return { task: task.name, outcome: "unknown", checks: [], usage: { error: String(error) }, minutes: 0, transcript: "", diff: "" };
}

export async function attempt(task: Task, options: Options): Promise<Result> {
  const { host, key, model, limit } = options;
  const project = await adopted(task);
  // Not in the temporary directory, where Codex does not put its helpers.
  mkdirSync(TARGET, { recursive: true });
  const own = mkdtempSync(join(TARGET, "agent-"));
  const drop = () => rmSync(own, { recursive: true, force: true });
  process.once("exit", drop);
  try {
    const start = await task.seed(project);
    await project.stop();
    const home = join(own, "home");
    mkdirSync(home);
    const noted = noting(own);

    const began = Date.now();
    const env = agentEnvironment(options, home, noted.path);
    const { output, stopped, error } = await runs(host.command, host.args(task.prompt, model), { cwd: project.dir, env, limit, mark: own });
    const minutes = (Date.now() - began) / 60_000;

    // It has been paid for: nothing from here on may lose what it cost.
    const usage = host.usage(linesOf(output), model);
    let cut = stopped ?? usage.error ?? error;
    let checks: Check[] = [];
    let diff = "";
    try {
      checks = await task.judge(project, start, noted.ran());
      diff = project.git("diff", start.commit);
    } catch (e) {
      cut ??= `what it left cannot be judged: ${String(e)}`;
    }
    const reached = checks.length > 0 && checks.every((c) => c.ok);
    return {
      task: task.name,
      outcome: reached ? "pass" : cut === undefined ? "failed" : "unknown",
      checks,
      usage: { ...usage, ...(cut === undefined ? {} : { error: cut }) },
      minutes,
      transcript: redact(output, key),
      diff: redact(diff, key),
    };
  } finally {
    process.off("exit", drop);
    for (const clear of [() => project.remove(), drop]) {
      try {
        await clear();
      } catch (e) {
        console.error("something is left behind:", e);
      }
    }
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
    `## Spul's skills with ${name} (${model})`,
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
      ...(r.usage.error === undefined ? [] : [`Cut short: ${line(r.usage.error)}`, ""]),
      ...r.checks.map((c) => `- ${c.ok ? "yes" : "**no**"}: ${c.what}${c.found === undefined ? "" : ` (${line(c.found)})`}`),
    ]),
    "",
  ].join("\n");
}
