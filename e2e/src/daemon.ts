// The daemon a suite's sessions run on. A suite that Spul's test.run started
// uses the daemon that started it, whose browser is warm; one run by hand
// starts `$SPUL_BIN up` for itself.
//
// Spul's own suites test the spul at SPUL_BIN, and `spul watch` can run them
// from a daemon that is an older one (CONTRIBUTING.md, "Spul on Spul"). So a
// daemon also says what it was built as, in SPUL_DAEMON_BUILD, and a suite
// uses it only when SPUL_BIN is still that build.
import { spawn, type ChildProcess } from "node:child_process";
import { statSync } from "node:fs";
import { createInterface } from "node:readline";
import type { Methods } from "../../client/ts/src/index.ts";

/** The SPUL_URL of tests in a copy of a repository that no daemon serves:
 * NO_DAEMON in crates/spul-build. */
const NO_DAEMON = "ws://127.0.0.1:1";

/** What the program at `path` was built as, as SPUL_DAEMON_BUILD says it:
 * its size and when it was written. `undefined` when there is none. */
export function buildOf(path: string): string | undefined {
  const file = statSync(path, { bigint: true, throwIfNoEntry: false });
  return file && `${file.size}-${file.mtimeMs}`;
}

/** The address of the daemon whose test.run started this process, if there
 * is one and it is the spul to test. */
export function runningDaemon(env: NodeJS.ProcessEnv = process.env): string | undefined {
  const { SPUL_URL: url, SPUL_BIN: bin, SPUL_DAEMON_BUILD: build } = env;
  if (!url || url === NO_DAEMON) return undefined;
  if (bin && (!build || buildOf(bin) !== build)) return undefined;
  return url;
}

/** The address of the daemon for a suite of the repository at `repo`: the
 * one that runs it, or else `$SPUL_BIN up`, added to `children`. */
export async function suiteDaemon(repo: string, children: ChildProcess[], env: NodeJS.ProcessEnv = process.env): Promise<string> {
  return runningDaemon(env) ?? (await startDaemon(env["SPUL_BIN"]!, children, { cwd: repo, env }));
}

type NewSession = Methods["session.new"]["params"];

/** `options` for a session of a suite, with the hash of the inputs the suite
 * runs on, SPUL_DEP_HASH, for its run to record. A daemon the suite starts
 * inherits it; the one that runs the suite was there before it. */
export function onInputs(options: NewSession, env: NodeJS.ProcessEnv = process.env): NewSession {
  const hash = env["SPUL_DEP_HASH"];
  return hash ? { ...options, dep_hash: hash } : options;
}

export interface DaemonOptions {
  /** The repository it serves. */
  cwd?: string;
  /** `up`, or `mock-server` for canned answers. */
  command?: "up" | "mock-server";
  /** Options after `<command> --listen <a free port>`. */
  args?: string[];
  env?: NodeJS.ProcessEnv;
}

/** Starts the spul at `path`, adds it to `children`, which the caller
 * stops with `stopDaemon`, and gives the address it listens on. */
export async function startDaemon(path: string, children: ChildProcess[], options: DaemonOptions = {}): Promise<string> {
  const { cwd, command = "up", args = [], env = process.env } = options;
  // Windows has no signal that asks a daemon to stop. The end of its input
  // does on every system, also when this process just goes.
  const asked = command === "up";
  const given = asked ? ["--until-stdin-closes", ...args] : args;
  const child = spawn(path, [command, "--listen", "127.0.0.1:0", ...given], { cwd, env, stdio: [asked ? "pipe" : "ignore", "pipe", "inherit"] });
  children.push(child);
  const exited = new Promise<never>((_, reject) => {
    child.once("error", (e) => reject(new Error(`cannot start ${path}: ${e.message}`)));
    child.once("exit", (code) => reject(new Error(`spul ${command} exited with ${code} before listening`)));
  });
  const listening = (async () => {
    const lines = createInterface({ input: child.stdout! });
    for await (const line of lines) {
      const match = /listening on (ws:\/\/\S+)/.exec(line);
      if (match) {
        lines.close();
        child.stdout!.resume(); // keep draining, so a chatty daemon never blocks
        return match[1]!;
      }
    }
    throw new Error(`spul ${command} closed its output before listening`);
  })();
  return Promise.race([listening, exited]);
}

/** Stops a daemon that `startDaemon` started, and waits until it has ended.
 * It ends what it started first: its browsers, services and their files. */
export function stopDaemon(child: ChildProcess): Promise<void> {
  // One that could not be started has no process id.
  if (child.pid === undefined || child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise((resolve) => {
    child.once("exit", () => resolve());
    if (child.stdin) child.stdin.end();
    else child.kill();
  });
}
