// Component tests of the live view: each mounts one component alone, with
// props, in a real browser through Spul (spec/components.md), and finds
// what it shows by role and name, as the e2e suite does with the whole view.
//
// They talk to the daemon that runs them, at SPUL_URL, or with SPUL_BIN
// to `$SPUL_BIN up` started in this repository (e2e/src/daemon.ts), so each
// test runs in the [world] spul.toml declares and its run lands in
// target/spul/timelines. With neither, they are skipped. Spul runs them
// as the component's build node: `spul test --affected` skips them while
// the component, its harness and these files are unchanged.
//
// A tool error (Spul failed, the daemon does not mount components yet, or
// it grants less than the test needs) is neither a pass nor a fail: the test
// is reported as a TODO naming it.
import { after, before, test as nodeTest } from "node:test";
import type { ChildProcess } from "node:child_process";
import { resolve } from "node:path";
import { onInputs, runningDaemon, stopDaemon, suiteDaemon } from "../../e2e/src/daemon.ts";
import { SpulClient, Session, toolErrorOf } from "../../client/ts/src/index.ts";

const skip = runningDaemon() || process.env["SPUL_BIN"] ? false : "set SPUL_BIN (or SPUL_URL) to run component tests";

/** The repository: its spul.toml declares the components and the world. */
const repo = resolve(import.meta.dirname, "../..");

/** The tests of component `name` (a key of spul.toml's [components]).
 * Each test gets a session of its own, named `component:<name>::<title>`
 * as Spul's build driver reports the test, so its run is that test's run. */
export function componentTests(name: string): (title: string, fn: (session: Session) => Promise<void>) => void {
  const children: ChildProcess[] = [];
  let client: SpulClient | undefined;

  before(async () => {
    if (skip) return;
    client = await SpulClient.connect(await suiteDaemon(repo, children));
  });

  after(async () => {
    client?.close();
    await Promise.all(children.map(stopDaemon));
  });

  return (title, fn) => {
    nodeTest(title, { skip }, async (t) => {
      let session: Session | undefined;
      try {
        session = await Session.start(client!, onInputs({ test: `component:${name}::${title}` }));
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
