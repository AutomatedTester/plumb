// A throwaway git repository for a scenario to change, build and test: the
// checkout, the client its tests use and the service probes, with a
// plumb.toml that names only those. None of Plumb's own crates are in it, so
// it is what a project that uses Plumb looks like. It takes its files from
// this repository as they are now, committed or not, and what is built or
// installed (node_modules, the Python environments, the probes) is linked.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { PlumbClient } from "../../../client/ts/src/index.ts";
import { startDaemon } from "./daemon.ts";
import type { Ran } from "./skill.ts";

const repo = resolve(import.meta.dirname, "../../..");

/** What is copied; a directory with everything in it that git knows. */
const PARTS = ["package.json", "tsconfig.base.json", "client/ts", "e2e/src", "examples/checkout", "probe/node", "probe/python", "spec"];
const WORKSPACES = ["client/ts", "probe/node", "examples/checkout"];
/** What is linked, where it is there: ignored by git, and slow to make. */
const LINKED = ["node_modules", "probe/node/dist", "probe/python/.venv", "examples/checkout/pricing/.venv"];
/** The tables of plumb.toml that are about the parts left out. */
const LEFT_OUT = /^\[(build\.targets\."(cargo:|component:|npm:@plumb\/(client|e2e|probe-conformance)")|components\.|world\.snapshots\.chose-checkout-fail\])/;

const CHECKOUT = "examples/checkout/package.json";

export interface ProjectOptions {
  /** The suite files it keeps, such as `discount.e2e.ts`; all when absent.
   * Its test script runs the suite only, and not the checkout's other tests,
   * so that a test run in a project never makes another project. */
  suites?: string[];
}

/** A recorded run, as the timeline store describes it. */
export interface RunInfo {
  id: string;
  outcome: string;
  test?: string;
  commit?: string;
  dep_hash?: string;
}

export class Project {
  readonly dir: string;
  readonly #children: ChildProcess[] = [];
  #client: PlumbClient | undefined;
  #url: string | undefined;

  private constructor(dir: string) {
    this.dir = dir;
  }

  static make(options: ProjectOptions = {}): Project {
    const project = new Project(mkdtempSync(join(tmpdir(), "checkout-project-")));
    const listed = execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...PARTS], { cwd: repo, encoding: "utf8" });
    for (const file of listed.split("\0")) {
      // One deleted but not committed is still listed.
      if (file && existsSync(join(repo, file))) project.#place(file, (to) => cpSync(join(repo, file), to));
    }
    for (const link of LINKED) {
      if (existsSync(join(repo, link))) project.#place(link, (to) => symlinkSync(join(repo, link), to));
    }
    project.write("plumb.toml", config(readFileSync(join(repo, "plumb.toml"), "utf8")));
    project.write("package.json", json({ ...JSON.parse(project.read("package.json")), workspaces: WORKSPACES }));
    const checkout = JSON.parse(project.read(CHECKOUT));
    // In full, not `npm run e2e`: a promoted test goes where its globs look.
    project.write(CHECKOUT, json({ ...checkout, scripts: { ...checkout.scripts, test: checkout.scripts.e2e } }));
    if (options.suites) project.#keep(options.suites);

    project.git("init", "--quiet", "--initial-branch=trunk");
    // A link is no directory, so .gitignore's `node_modules/` misses it.
    project.write(".git/info/exclude", [...LINKED, "target"].map((l) => `/${l}\n`).join(""));
    project.write(".gitignore", readFileSync(join(repo, ".gitignore"), "utf8"));
    project.commit("The checkout");
    return project;
  }

  #place(path: string, put: (to: string) => void): void {
    const to = join(this.dir, path);
    mkdirSync(dirname(to), { recursive: true });
    put(to);
  }

  /** Removes every suite file but these. */
  #keep(suites: string[]): void {
    const dir = join(this.dir, "examples/checkout/suite");
    const all = readdirSync(dir);
    const unknown = suites.find((s) => !all.includes(s));
    if (unknown) throw new Error(`the checkout has no suite file ${unknown}`);
    for (const file of all) if (!suites.includes(file)) rmSync(join(dir, file));
  }

  read(path: string): string {
    return readFileSync(join(this.dir, path), "utf8");
  }

  write(path: string, text: string): void {
    this.#place(path, (to) => writeFileSync(to, text));
  }

  /** Replaces `from`, which the file holds exactly once. */
  edit(path: string, from: string, to: string): void {
    const parts = this.read(path).split(from);
    if (parts.length !== 2) throw new Error(`${path} holds "${from}" ${parts.length - 1} times`);
    this.write(path, parts.join(to));
  }

  git(...args: string[]): string {
    // A git hook or a caller may name another repository in these.
    const { GIT_DIR, GIT_WORK_TREE, GIT_INDEX_FILE, ...env } = process.env;
    const settings = ["-c", "user.name=Checkout", "-c", "user.email=checkout@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath="];
    return execFileSync("git", [...settings, ...args], { cwd: this.dir, env, encoding: "utf8" }).trim();
  }

  /** Commits everything, and gives the commit. */
  commit(message: string): string {
    this.git("add", "--all");
    this.git("commit", "--quiet", "--message", message);
    return this.git("rev-parse", "HEAD");
  }

  /** A client of the project's daemon, which starts when first asked for.
   * `args` are options of `plumb up`; other ones start another daemon. */
  async client(...args: string[]): Promise<PlumbClient> {
    if (this.#client && args.length > 0) await this.stop();
    if (!this.#client) {
      this.#url = await startDaemon(plumb(), this.#children, { cwd: this.dir, args, env: environment() });
      this.#client = await PlumbClient.connect(this.#url);
    }
    return this.#client;
  }

  /** Runs `plumb <args>` in the project, and waits for it to end. */
  plumb(args: string[]): Promise<Ran> {
    const child = spawn(plumb(), args, { cwd: this.dir, env: environment(), stdio: ["ignore", "pipe", "pipe"] });
    const ran: Ran = { code: -1, stdout: "", stderr: "" };
    child.stdout.setEncoding("utf8").on("data", (text: string) => (ran.stdout += text));
    child.stderr.setEncoding("utf8").on("data", (text: string) => (ran.stderr += text));
    return new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("close", (code) => resolve({ ...ran, code: code ?? -1 }));
    });
  }

  /** The runs recorded for a test, oldest first. */
  runs(test: string): RunInfo[] {
    const dir = join(this.dir, "target/plumb/timelines/runs");
    const all = existsSync(dir) ? readdirSync(dir).map((id) => JSON.parse(readFileSync(join(dir, id, "run.json"), "utf8"))) : [];
    return all.filter((r) => r.test === test).sort((a, b) => (a.started_at < b.started_at ? -1 : 1));
  }

  /** Stops the project's daemon, if it has one. */
  async stop(): Promise<void> {
    this.#client?.close();
    this.#client = undefined;
    await Promise.all(this.#children.splice(0).map((child) => ended(child)));
  }

  /** Another repository in the same state, recorded runs included. Stop this
   * one's daemon first: a copy of a store being written is no store. */
  copy(): Project {
    if (this.#client) throw new Error("stop the project before copying it");
    const dir = mkdtempSync(join(tmpdir(), "checkout-project-"));
    cpSync(this.dir, dir, { recursive: true, verbatimSymlinks: true });
    return new Project(dir);
  }

  async remove(): Promise<void> {
    await this.stop();
    rmSync(this.dir, { recursive: true, force: true });
  }
}

function plumb(): string {
  const bin = process.env["PLUMB_BIN"];
  if (!bin) throw new Error("set PLUMB_BIN to the plumb to use");
  return resolve(bin);
}

function json(value: unknown): string {
  return `${JSON.stringify(value, undefined, 2)}\n`;
}

/** Stops a daemon and what it started, and waits until it is gone. */
function ended(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise((resolve) => {
    child.once("exit", () => resolve());
    child.kill();
  });
}

/** This repository's plumb.toml, less its comments and what is about the
 * parts left out. */
function config(text: string): string {
  const tables = text.replace(/^#.*\n/gm, "").split(/^(?=\[)/m);
  let skipping = false;
  const kept = tables.filter((table) => {
    if (table.startsWith("[world.overrides.")) return !skipping;
    skipping = table.startsWith("[[world.overrides]]") && table.includes('"@plumb/e2e::');
    return !skipping && !LEFT_OUT.test(table);
  });
  return kept.join("").replace('"cargo:plumb", ', "");
}

/** The environment without what the test run around this one put there: its
 * daemon, its hash, and its reporters, which would report a project's tests
 * as its own. Recording is for the suite's own tapes, not a project's. */
function environment(): NodeJS.ProcessEnv {
  const { PLUMB_URL, PLUMB_DEP_HASH, PLUMB_CHECKOUT_RECORD, NODE_TEST_CONTEXT, NODE_OPTIONS, ...env } = process.env;
  const options = NODE_OPTIONS?.replace(/"?--test-reporter(-destination)?=[^\s"]*"?/g, "").trim();
  return { ...env, ...(options ? { NODE_OPTIONS: options } : {}), PLUMB_BIN: plumb() };
}
