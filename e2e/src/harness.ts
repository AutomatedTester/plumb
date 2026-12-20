// Starts what the e2e suite talks to, picked by PLUMB_E2E_DAEMON:
//
//   unset or "sim"   the simulated daemon over testdata/timelines (default)
//   "mock"           the Rust mock protocol server (needs PLUMB_BIN); its
//                    canned answers check that every call is well formed
//   "plumb"          a real daemon, `$PLUMB_BIN up`, started in a scratch
//                    directory; it drives Chrome over BiDi with
//                    PLUMB_CHROMEDRIVER (or chromedriver on PATH), like
//                    Plumb's own browser tests
//   ws://host:port   a running daemon; the live view URL
//                    comes from PLUMB_LIVEVIEW_URL, or a local server is started
//
// Each test gets its own session, named after the test, and opens the live
// view at a deep link.
// Tests come from this module's test(): a tool error is reported as a TODO
// naming the tool error, never as a pass or a fail of the live view.
import { AsyncLocalStorage } from "node:async_hooks";
import { after, before, test as nodeTest, type TestContext } from "node:test";
import { spawn, type ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";
import { join, resolve } from "node:path";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { PlumbClient, Session, type Caller } from "../../client/ts/src/index.ts";
import { startServer, type RunningServer } from "../../liveview/src/server.ts";
import { LiveView } from "./liveview.ts";
import { SimDaemon, TIMELINES } from "./sim.ts";
import { evidenceNote, evidenceOf, toolErrorOf } from "./outcome.ts";

const target = process.env["PLUMB_E2E_DAEMON"] ?? "sim";
const bin = process.env["PLUMB_BIN"];

const skip =
  (target === "mock" || target === "plumb") && !bin ? `set PLUMB_BIN to run the suite against ${target}` : false;

/** A suite test. Skipped when the chosen daemon is unavailable; a tool error
 * marks it TODO with the tool error's detail instead of failing it. */
export function test(name: string, fn: (t: TestContext) => Promise<void>): void {
  nodeTest(name, { skip }, async (t) => {
    current = undefined;
    try {
      await running.run(name, () => fn(t));
    } catch (error) {
      const detail = toolErrorOf(error);
      if (detail === undefined) {
        // The app's failure: say where its frame and tree are.
        const opened = openedNow();
        const evidence = opened && (await evidenceOf(opened.session).catch(() => undefined));
        if (evidence) t.diagnostic(evidenceNote(evidence, opened?.dir));
        throw error;
      }
      t.diagnostic(`tool_error: ${detail}`);
      t.todo(`tool_error: ${detail}`);
    }
  });
}

/** The title of the suite test whose code is running. */
const running = new AsyncLocalStorage<string>();

/** What session.new is told about the running test: its name as Plumb
 * records the test's result (`@plumb/e2e::<title>`), so the session's run
 * is the run of that test. Outside a suite test, nothing. */
export function sessionOptions(): { test?: string } {
  const title = running.getStore();
  return title === undefined ? {} : { test: `@plumb/e2e::${title}` };
}

/** The session the running test opened, and its daemon's kept directory. */
let current: { session: Session; dir: string | undefined } | undefined;
const openedNow = () => current;

/** Scratch directories of real daemons, removed when the suite ends unless
 * PLUMB_E2E_KEEP names a directory to keep them in (their recorded runs are
 * under target/plumb/timelines). CI keeps them as evidence. */
const scratch: string[] = [];
const keep = process.env["PLUMB_E2E_KEEP"] ? resolve(process.env["PLUMB_E2E_KEEP"]) : undefined;

/** Starts `plumb <command> --listen 127.0.0.1:0` and returns its ws:// URL. */
async function startPlumb(path: string, command: "mock-server" | "up", children: ChildProcess[]): Promise<string> {
  // A real daemon records its sessions; keep them out of the repo's runs.
  let cwd: string | undefined;
  if (command === "up") {
    mkdirSync(keep ?? tmpdir(), { recursive: true });
    cwd = mkdtempSync(join(keep ?? tmpdir(), "plumb-e2e-"));
    // Its own plumb.toml makes the scratch directory the daemon's repo, even
    // inside this one, so its runs stay here.
    writeFileSync(join(cwd, "plumb.toml"), "");
    scratch.push(cwd);
  }
  const child = spawn(path, [command, "--listen", "127.0.0.1:0"], { cwd, stdio: ["ignore", "pipe", "inherit"] });
  children.push(child);
  const exited = new Promise<never>((_, reject) => {
    child.once("error", (e) => reject(new Error(`cannot start ${path}: ${e.message}`)));
    child.once("exit", (code) => reject(new Error(`plumb ${command} exited with ${code} before listening`)));
  });
  const listening = (async () => {
    const lines = createInterface({ input: child.stdout! });
    for await (const line of lines) {
      const match = /listening on (ws:\/\/\S+)/.exec(line);
      if (match) {
        lines.close();
        child.stdout!.resume(); // keep draining, so a chatty server never blocks
        return match[1]!;
      }
    }
    throw new Error(`plumb ${command} closed its output before listening`);
  })();
  return Promise.race([listening, exited]);
}

export interface Opened {
  view: LiveView;
  session: Session;
}

/** Registers the suite's setup and teardown, and returns how to open the view. */
export function liveViewSuite(): (link?: { run?: string; event?: number }) => Promise<Opened> {
  const children: ChildProcess[] = [];
  const sessions: Session[] = [];
  let caller: Caller | undefined;
  let client: PlumbClient | undefined;
  let server: RunningServer | undefined;
  let base = "http://liveview.sim/";

  before(async () => {
    if (skip) return;
    if (target === "sim") {
      caller = new SimDaemon();
      return;
    }
    const url =
      target === "mock" ? await startPlumb(bin!, "mock-server", children)
      : target === "plumb" ? await startPlumb(bin!, "up", children)
      : target;
    client = await PlumbClient.connect(url);
    caller = client;
    const given = process.env["PLUMB_LIVEVIEW_URL"];
    if (given) base = given;
    else {
      const assets = join(import.meta.dirname, "../../liveview/dist");
      server = await startServer({ timelines: TIMELINES, assets, host: "127.0.0.1", port: 0 });
      base = server.url;
    }
  });

  after(async () => {
    try {
      for (const session of sessions) await session.end().catch(() => undefined);
      client?.close();
      await server?.close();
    } finally {
      for (const child of children) child.kill();
      if (!keep) for (const dir of scratch) rmSync(dir, { recursive: true, force: true });
    }
  });

  return async (link = {}) => {
    const session = await Session.start(caller!, sessionOptions());
    sessions.push(session);
    current = { session, dir: target === "plumb" && keep ? scratch.at(-1) : undefined };
    const params = new URLSearchParams();
    if (link.run) params.set("run", link.run);
    if (link.event !== undefined) params.set("event", String(link.event));
    const hash = params.size > 0 ? `#${params.toString()}` : "";
    await session.open(base + hash);
    return { view: new LiveView(session), session };
  };
}
