// Component tests of the live view: each mounts one component alone, with
// props, in a real browser through Spul (spec/components.md), and finds
// what it shows by role and name, as the e2e suite does with the whole view.
//
// They talk to the daemon SPUL_DAEMON names (ws://host:port) or, with
// SPUL_BIN, to `$SPUL_BIN up` started in this repository, so each test
// runs in the [world] spul.toml declares and its run lands in
// target/spul/timelines. With neither, they are skipped. Spul runs them
// as the component's build node: `spul test --affected` skips them while
// the component, its harness and these files are unchanged.
//
// A tool error (Spul failed, the daemon does not mount components yet, or
// it grants less than the test needs) is neither a pass nor a fail: the test
// is reported as a TODO naming it.
import { after, before, test as nodeTest } from "node:test";
import { spawn, type ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";
import { resolve } from "node:path";
import { SpulClient, Session, toolErrorOf } from "../../client/ts/src/index.ts";

const given = process.env["SPUL_DAEMON"];
const bin = process.env["SPUL_BIN"];
const skip = given || bin ? false : "set SPUL_BIN (or SPUL_DAEMON) to run component tests";

/** The repository: its spul.toml declares the components and the world. */
const repo = resolve(import.meta.dirname, "../..");

/** Starts `spul up` in the repository and gives its ws:// URL. */
async function up(path: string, children: ChildProcess[]): Promise<string> {
  const child = spawn(path, ["up", "--listen", "127.0.0.1:0"], { cwd: repo, stdio: ["ignore", "pipe", "inherit"] });
  children.push(child);
  const exited = new Promise<never>((_, reject) => {
    child.once("error", (e) => reject(new Error(`cannot start ${path}: ${e.message}`)));
    child.once("exit", (code) => reject(new Error(`spul up exited with ${code} before listening`)));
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
    throw new Error("spul up closed its output before listening");
  })();
  return Promise.race([listening, exited]);
}

/** The tests of component `name` (a key of spul.toml's [components]).
 * Each test gets a session of its own, named `component:<name>::<title>`
 * as Spul's build driver reports the test, so its run is that test's run. */
export function componentTests(name: string): (title: string, fn: (session: Session) => Promise<void>) => void {
  const children: ChildProcess[] = [];
  let client: SpulClient | undefined;

  before(async () => {
    if (skip) return;
    client = await SpulClient.connect(given ?? (await up(bin!, children)));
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
