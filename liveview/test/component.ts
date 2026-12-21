// Component tests of the live view: each mounts one component alone, with
// props, in a real browser through Plumb (spec/components.md), and finds
// what it shows by role and name, as the e2e suite does with the whole view.
//
// They talk to the daemon PLUMB_DAEMON names (ws://host:port) or, with
// PLUMB_BIN, to `$PLUMB_BIN up` started in this repository, so each test
// runs in the [world] plumb.toml declares and its run lands in
// target/plumb/timelines. With neither, they are skipped. Plumb runs them
// as the component's build node: `plumb test --affected` skips them while
// the component, its harness and these files are unchanged.
//
// A tool error (Plumb failed, or the daemon does not mount components yet)
// is neither a pass nor a fail: the test is reported as a TODO naming it.
import { after, before, test as nodeTest } from "node:test";
import { spawn, type ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";
import { resolve } from "node:path";
import { PlumbClient, PlumbError, PlumbToolError, Session, type ErrorKind } from "../../client/ts/src/index.ts";

const given = process.env["PLUMB_DAEMON"];
const bin = process.env["PLUMB_BIN"];
const skip = given || bin ? false : "set PLUMB_BIN (or PLUMB_DAEMON) to run component tests";

/** The repository: its plumb.toml declares the components and the world. */
const repo = resolve(import.meta.dirname, "../..");

/** Daemon error kinds that are Plumb's failures, not the component's. */
const TOOL_KINDS: ReadonlySet<ErrorKind> = new Set(["tool_error", "not_implemented", "not_idle"]);

function toolErrorOf(error: unknown): string | undefined {
  if (error instanceof PlumbToolError) return error.message;
  if (error instanceof PlumbError && TOOL_KINDS.has(error.kind)) return error.message;
  return undefined;
}

/** Starts `plumb up` in the repository and gives its ws:// URL. */
async function up(path: string, children: ChildProcess[]): Promise<string> {
  const child = spawn(path, ["up", "--listen", "127.0.0.1:0"], { cwd: repo, stdio: ["ignore", "pipe", "inherit"] });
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
        child.stdout!.resume(); // keep draining, so a chatty daemon never blocks
        return match[1]!;
      }
    }
    throw new Error("plumb up closed its output before listening");
  })();
  return Promise.race([listening, exited]);
}

/** The tests of component `name` (a key of plumb.toml's [components]).
 * Each test gets a session of its own, named `component:<name>::<title>`
 * as Plumb's build driver reports the test, so its run is that test's run. */
export function componentTests(name: string): (title: string, fn: (session: Session) => Promise<void>) => void {
  const children: ChildProcess[] = [];
  let client: PlumbClient | undefined;

  before(async () => {
    if (skip) return;
    client = await PlumbClient.connect(given ?? (await up(bin!, children)));
  });

  after(() => {
    client?.close();
    for (const child of children) child.kill();
  });

  return (title, fn) => {
    nodeTest(title, { skip }, async (t) => {
      let session: Session | undefined;
      try {
        session = await Session.start(client!, { test: `component:${name}::${title}` });
        await fn(session);
      } catch (error) {
        const detail = toolErrorOf(error);
        if (detail === undefined) throw error;
        t.diagnostic(`tool_error: ${detail}`);
        t.todo(`tool_error: ${detail}`);
      } finally {
        await session?.end().catch(() => undefined);
      }
    });
  };
}
