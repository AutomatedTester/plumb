// Starts `plumb up` for a suite or a scenario.
import { spawn, type ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";

export interface DaemonOptions {
  /** The repository it serves. */
  cwd: string;
  /** Options after `up --listen <a free port>`. */
  args?: string[];
  env?: NodeJS.ProcessEnv;
}

/** Starts the plumb at `path`, adds it to `children`, which the caller
 * stops, and gives the address it listens on. */
export async function startDaemon(path: string, children: ChildProcess[], options: DaemonOptions): Promise<string> {
  const { cwd, args = [], env = process.env } = options;
  const child = spawn(path, ["up", "--listen", "127.0.0.1:0", ...args], { cwd, env, stdio: ["ignore", "pipe", "inherit"] });
  children.push(child);
  const exited = new Promise<never>((_, reject) => {
    child.once("error", (e) => reject(new Error(`cannot start ${path}: ${e.message}`)));
    child.once("exit", (code) => reject(new Error(`plumb up exited with ${code} before listening`)));
  });
  const listening = (async () => {
    const lines = createInterface({ input: child.stdout! });
    for await (const line of lines) {
      const match = /listening on (ws:\/\/\S+)/.exec(line);
      if (match) {
        lines.close();
        child.stdout!.resume();
        return match[1]!;
      }
    }
    throw new Error("plumb up closed its output before listening");
  })();
  return Promise.race([listening, exited]);
}
