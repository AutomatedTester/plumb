// Starts what the e2e suite talks to, picked by PLUMB_E2E_DAEMON:
//
//   unset or "sim"   the simulated daemon over testdata/timelines (default)
//   "mock"           the Rust mock protocol server (needs PLUMB_BIN); its
//                    canned answers check that every call is well formed
//   "plumb"          a real daemon, `$PLUMB_BIN up`, started in this
//                    repository, so it runs each test in the [world] the
//                    repository's plumb.toml declares and records into its
//                    target/plumb/timelines; it drives Chrome over BiDi with
//                    PLUMB_CHROMEDRIVER (or chromedriver on PATH), like
//                    Plumb's own browser tests
//   ws://host:port   a running daemon; the live view URL
//                    comes from PLUMB_LIVEVIEW_URL, or a local server is started
//
// With "plumb", the live view's data comes from the tapes in e2e/tapes: no
// live view server runs, and the view is opened at an origin nothing
// serves. PLUMB_E2E_RECORD=1 records them instead: the daemon runs with
// --record-tapes and a local live view server answers.
//
// Each test gets its own session, named after the test, and opens the live
// view at a deep link. The session ends when the test does, so its browser
// is gone before the next test starts one. A test whose world names a
// snapshot starts from it: when nothing has saved it yet, its first session
// builds it with the snapshot's setup function (in e2e/snapshots), saves it
// and ends, and the test runs in a second session that Plumb restores from it.
// Tests come from this module's test(): a tool error is reported as a TODO
// naming the tool error, never as a pass or a fail of the live view.
import { AsyncLocalStorage } from "node:async_hooks";
import { after, before, test as nodeTest, type TestContext } from "node:test";
import { spawn, type ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { PlumbClient, PlumbToolError, Session, type Caller } from "../../client/ts/src/index.ts";
import { startServer, type RunningServer } from "../../liveview/src/server.ts";
import { LiveView } from "./liveview.ts";
import { SimDaemon, TIMELINES } from "./sim.ts";
import { evidenceNote, evidenceOf, toolErrorOf } from "./outcome.ts";

const target = process.env["PLUMB_E2E_DAEMON"] ?? "sim";
const bin = process.env["PLUMB_BIN"];
const recording = target === "plumb" && process.env["PLUMB_E2E_RECORD"] === "1";
/** Where the view opens when tapes answer it: an origin nothing serves. */
const TAPED_VIEW = "http://liveview.test/";

const skip =
  (target === "mock" || target === "plumb") && !bin ? `set PLUMB_BIN to run the suite against ${target}` : false;

/** A suite test. Skipped when the chosen daemon is unavailable; a tool error
 * marks it TODO with the tool error's detail instead of failing it. */
export function test(name: string, fn: (t: TestContext) => Promise<void>): void {
  nodeTest(name, { skip }, async (t) => {
    current = undefined;
    const mine: Session[] = [];
    try {
      await running.run({ title: name, sessions: mine }, () => fn(t));
    } catch (error) {
      const detail = toolErrorOf(error);
      if (detail === undefined) {
        // The app's failure: say where its frame and tree are.
        const last = openedNow();
        const evidence = last && (await evidenceOf(last.session).catch(() => undefined));
        if (evidence) t.diagnostic(evidenceNote(evidence, last?.dir));
        throw error;
      }
      t.diagnostic(`tool_error: ${detail}`);
      t.todo(`tool_error: ${detail}`);
    } finally {
      // After the evidence is read: ending the session finishes its run.
      await endSessions(mine);
    }
  });
}

/** Every session opened and not yet ended, whichever test opened it. */
const live = new Set<Session>();

/** Ends those of `sessions` not yet ended. The run records how it ended;
 * the test's result is its checks'. */
async function endSessions(sessions: Iterable<Session>): Promise<void> {
  for (const session of [...sessions]) {
    if (!live.delete(session)) continue;
    await session.end().catch(() => undefined);
  }
}

/** The suite test whose code is running: its title, and the sessions it
 * opened, which end when it does. A test that timed out ends its own when
 * its code settles, never another test's. */
const running = new AsyncLocalStorage<{ title: string; sessions: Session[] }>();

/** What session.new is told about the running test: its name as Plumb
 * records the test's result (`@plumb/e2e::<title>`), so the session's run
 * is the run of that test. Outside a suite test, nothing. */
export function sessionOptions(): { test?: string } {
  const title = running.getStore()?.title;
  return title === undefined ? {} : { test: `@plumb/e2e::${title}` };
}

/** The session the running test opened, and the repository its daemon
 * records in, when the suite started that daemon. */
let current: { session: Session; dir: string | undefined } | undefined;
const openedNow = () => current;

/** The repository a real daemon runs in: its plumb.toml declares the
 * world, and its timelines are where `plumb ci` and `plumb view` look. */
const repo = resolve(import.meta.dirname, "../..");

/** Starts `plumb <command> --listen 127.0.0.1:0` and returns its ws:// URL. */
async function startPlumb(path: string, command: "mock-server" | "up", children: ChildProcess[]): Promise<string> {
  const cwd = command === "up" ? repo : undefined;
  const args = [command, "--listen", "127.0.0.1:0", ...(command === "up" && recording ? ["--record-tapes"] : [])];
  const child = spawn(path, args, { cwd, stdio: ["ignore", "pipe", "inherit"] });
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

/** A snapshot's setup function: builds the state in `session`, with the
 * live view at `base`. */
type Setup = (session: Session, base: string) => Promise<void>;

/** Builds and saves the snapshot `session` was started to build, then ends
 * the session. A setup that cannot be loaded is a tool error; one that
 * fails is the app's failure. */
async function buildSnapshot(session: Session, base: string): Promise<void> {
  const { name, setup } = session.snapshot!;
  const [file, exported = "default"] = setup.split("#");
  let failed = false;
  try {
    const module = (await import(pathToFileURL(join(repo, file!)).href).catch((e: Error) => {
      throw new PlumbToolError(`snapshot ${name}: cannot load ${file}: ${e.message}`);
    })) as Record<string, unknown>;
    const build = module[exported];
    if (typeof build !== "function") {
      throw new PlumbToolError(`snapshot ${name}: ${file} exports no setup function ${exported}`);
    }
    await (build as Setup)(session, base);
    await session.saveSnapshot();
  } catch (error) {
    failed = true;
    throw error;
  } finally {
    // Ending must not hide the setup's own error.
    live.delete(session);
    await session.end().catch((e: unknown) => {
      if (!failed) throw e;
    });
  }
}

export interface Opened {
  view: LiveView;
  session: Session;
}

/** Registers the suite's setup and teardown, and returns how to open the view. */
export function liveViewSuite(): (link?: { run?: string; event?: number }) => Promise<Opened> {
  const children: ChildProcess[] = [];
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
    else if (target === "plumb" && !recording) base = TAPED_VIEW;
    else {
      const assets = join(import.meta.dirname, "../../liveview/dist");
      server = await startServer({ timelines: TIMELINES, assets, host: "127.0.0.1", port: 0 });
      base = server.url;
    }
  });

  after(async () => {
    try {
      // Sessions opened outside a test, or by a test that never settled.
      await endSessions(live);
      client?.close();
      await server?.close();
    } finally {
      for (const child of children) child.kill();
    }
  });

  return async (link = {}) => {
    const dir = target === "plumb" ? repo : undefined;
    const started = async (): Promise<Session> => {
      const session = await Session.start(caller!, sessionOptions());
      live.add(session);
      running.getStore()?.sessions.push(session);
      return session;
    };
    let session = await started();
    if (session.snapshot?.restored === false) {
      current = { session, dir };
      await buildSnapshot(session, base);
      session = await started();
      if (session.snapshot?.restored !== true) {
        throw new PlumbToolError(`snapshot ${session.snapshot?.name} was saved, but the test's session did not start from it`);
      }
    }
    current = { session, dir };
    const params = new URLSearchParams();
    if (link.run) params.set("run", link.run);
    if (link.event !== undefined) params.set("event", String(link.event));
    const hash = params.size > 0 ? `#${params.toString()}` : "";
    await session.open(base + hash);
    return { view: new LiveView(session), session };
  };
}
