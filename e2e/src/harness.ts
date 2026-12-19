// Starts what the e2e suite talks to, picked by PLUMB_E2E_DAEMON:
//
//   unset or "sim"   the simulated daemon over testdata/timelines (default)
//   "mock"           the Rust mock protocol server (needs PLUMB_BIN); its
//                    canned answers check that every call is well formed
//   ws://host:port   a running daemon (integration, W8); the live view URL
//                    comes from PLUMB_LIVEVIEW_URL, or a local server is started
//
// Each test gets its own session and opens the live view at a deep link.
import { after, before } from "node:test";
import { spawn, type ChildProcess } from "node:child_process";
import { createInterface } from "node:readline";
import { join } from "node:path";
import { PlumbClient, Session, type Caller } from "../../client/ts/src/index.ts";
import { startServer, type RunningServer } from "../../liveview/src/server.ts";
import { LiveView } from "./liveview.ts";
import { SimDaemon, TIMELINES } from "./sim.ts";

const target = process.env["PLUMB_E2E_DAEMON"] ?? "sim";
const bin = process.env["PLUMB_BIN"];

/** Options for each test: skipped when the chosen daemon is unavailable. */
export const options: { skip: string | false } = {
  skip: target === "mock" && !bin ? "set PLUMB_BIN to run the suite against the mock server" : false,
};

async function startMock(path: string, children: ChildProcess[]): Promise<string> {
  const child = spawn(path, ["mock-server", "--listen", "127.0.0.1:0"], { stdio: ["ignore", "pipe", "inherit"] });
  children.push(child);
  for await (const line of createInterface({ input: child.stdout! })) {
    const match = /listening on (ws:\/\/\S+)/.exec(line);
    if (match) return match[1]!;
  }
  throw new Error("mock server exited before listening");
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
    if (options.skip) return;
    if (target === "sim") {
      caller = new SimDaemon();
      return;
    }
    const url = target === "mock" ? await startMock(bin!, children) : target;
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
    for (const session of sessions) await session.end();
    client?.close();
    await server?.close();
    for (const child of children) child.kill();
  });

  return async (link = {}) => {
    const session = await Session.start(caller!);
    sessions.push(session);
    const params = new URLSearchParams();
    if (link.run) params.set("run", link.run);
    if (link.event !== undefined) params.set("event", String(link.event));
    const hash = params.size > 0 ? `#${params.toString()}` : "";
    await session.open(base + hash);
    return { view: new LiveView(session), session };
  };
}
