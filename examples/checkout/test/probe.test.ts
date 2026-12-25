// The cart service with Spul's Node.js service probe loaded, as Spul runs
// it, against a fake daemon: paying is answered before the receipt is
// emailed, and the probe reports the email as work in the checkout's trace
// until the mail provider has it, so settling waits for it.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { createServer, type IncomingMessage, type Server } from "node:http";
import { fileURLToPath, pathToFileURL } from "node:url";
import { after, before, test } from "node:test";
import { WebSocketServer, type WebSocket } from "ws";
import { findPostgres, startPostgres, type Postgres } from "../scripts/postgres.ts";
import { venvPython } from "../scripts/pricing.ts";
import { startCart, startPricing, type Running } from "../scripts/services.ts";

const found = findPostgres();
const skip = "missing" in found && process.env["SPUL_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;

const PROBE = fileURLToPath(new URL("../../../probe/node/dist/probe.js", import.meta.url));
const TRACE_ID = "4bf92f3577b34da6a3ce929d0e0e4736";
const TRACEPARENT = `00-${TRACE_ID}-00f067aa0ba902b7-01`;

interface Message {
  type: string;
  [key: string]: any;
}

/** The daemon's side of the probe's one connection: what it sent, in order. */
class Daemon {
  readonly messages: Message[] = [];
  #waiters: Array<() => void> = [];
  #closed = false;

  constructor(ws: WebSocket) {
    ws.on("message", (data) => {
      const message = JSON.parse(data.toString()) as Message;
      this.messages.push(message);
      if (message.type === "hello") {
        ws.send(JSON.stringify({ type: "welcome", session: "s1", clock: "virtual", now_ms: Date.UTC(2026, 11, 21, 9), seed: 0, periodic: [] }));
      }
      this.#wake();
    });
    ws.on("close", () => {
      this.#closed = true;
      this.#wake();
    });
  }

  #wake(): void {
    const waiters = this.#waiters;
    this.#waiters = [];
    for (const w of waiters) w();
  }

  /** The first message from `from` on that `match` accepts, once it arrives. */
  waitFor(match: (m: Message) => boolean, what: string, from = 0): Promise<Message> {
    return new Promise((resolve, reject) => {
      const check = () => {
        const hit = this.messages.slice(from).find(match);
        if (hit) resolve(hit);
        else if (this.#closed) reject(new Error(`the probe closed its connection before ${what}`));
        else this.#waiters.push(check);
      };
      check();
    });
  }
}

let pg: Postgres | undefined;
let pricing: Running | undefined;
let cart: Running | undefined;
let mail: Server | undefined;
let wss: WebSocketServer | undefined;
let daemon: Daemon | undefined;
/** Mail requests held until the test answers them. */
const held: Array<{ req: IncomingMessage; answer: () => void }> = [];
let mailed: () => void = () => undefined;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  if (!existsSync(PROBE)) throw new Error(`no Node.js probe at ${PROBE}: run \`npm run build -w @spul/probe-node\``);
  venvPython();
  pg = await startPostgres(found.bin);
  pg.createDatabase("pricing");
  pg.createDatabase("cart");
  mail = createServer((req, res) => {
    req.resume();
    held.push({ req, answer: () => res.writeHead(202).end() });
    mailed();
  });
  await new Promise<void>((resolve) => mail!.listen(0, "127.0.0.1", resolve));
  const mailAddress = mail.address();
  if (typeof mailAddress !== "object" || !mailAddress) throw new Error("the mail provider has no address");
  wss = new WebSocketServer({ port: 0, host: "127.0.0.1", path: "/probe" });
  await new Promise<void>((resolve) => wss!.once("listening", resolve));
  const connected = new Promise<Daemon>((resolve) => wss!.once("connection", (ws) => resolve(new Daemon(ws))));
  const address = wss.address();
  if (typeof address !== "object" || !address) throw new Error("the daemon has no address");
  pricing = await startPricing(pg.url("pricing"));
  const probeEnv = {
    NODE_OPTIONS: [process.env["NODE_OPTIONS"], `--import=${pathToFileURL(PROBE).href}`].filter(Boolean).join(" "),
    SPUL_PROBE_URL: `ws://127.0.0.1:${address.port}/probe`,
    SPUL_PROBE_TOKEN: "token-1",
    SPUL_SERVICE: "cart",
  };
  cart = await startCart(pg.url("cart"), pricing.url, `http://127.0.0.1:${mailAddress.port}/send`, probeEnv);
  daemon = await connected;
});

after(async () => {
  for (const h of held) h.answer();
  await cart?.stop();
  await pricing?.stop();
  await new Promise((resolve) => (wss ? wss.close(resolve) : resolve(undefined)));
  await new Promise((resolve) => (mail ? mail.close(resolve) : resolve(undefined)));
  pg?.stop();
});

async function call(method: string, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; body: any }> {
  const init: RequestInit = { method, headers: { ...headers } };
  if (body !== undefined) {
    (init.headers as Record<string, string>)["content-type"] = "application/json";
    init.body = JSON.stringify(body);
  }
  const r = await fetch(new URL(path, cart!.url), init);
  return { status: r.status, body: await r.json() };
}

function jobItems(m: Message): Array<{ kind: string; id: string; detail?: string; trace_id?: string }> {
  return (m["items"] as Array<{ kind: string; id: string }>).filter((i) => i.kind === "job");
}

// The waits end on the probe's messages; the timeout fails a probe that
// never sends the one awaited instead of hanging the run.
test("the receipt is work in the checkout's trace until the mail provider has it", { skip, timeout: 60_000 }, async () => {
  const d = daemon!;
  const created = await call("POST", "/api/carts");
  const id = created.body.cart.id as number;
  await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  const from = d.messages.length;
  const first = new Promise<void>((resolve) => (mailed = resolve));
  const paid = await call("POST", `/api/carts/${id}/checkout`, { card: 1 }, { traceparent: TRACEPARENT });
  assert.equal(paid.status, 201);
  const number = paid.body.order.number as number;

  // Answered, and the email is still going out: the job is work.
  await first;
  const pending = await d.waitFor((m) => m.type === "work" && jobItems(m).length > 0, "the email job as work", from);
  const [item] = jobItems(pending);
  assert.equal(item!.detail, "order-email");
  assert.equal(item!.trace_id, TRACE_ID);
  assert.match(item!.id, /^jobs \d+$/);

  // The provider answers: the job finishes and the service is idle.
  const answered = d.messages.length;
  held.shift()!.answer();
  await d.waitFor((m) => m.type === "work" && m["items"].length === 0, "idle once the email is sent", answered);

  const steps = d.messages
    .slice(from)
    .filter((m) => m.type === "record" && m["body"].kind === "job")
    .map((m) => [m["body"].phase, m["body"].queue, m["body"].job, m["origin"].trace_id]);
  assert.deepEqual(steps, [
    ["queued", "jobs", "order-email", TRACE_ID],
    ["started", "jobs", "order-email", TRACE_ID],
    ["finished", "jobs", "order-email", TRACE_ID],
  ]);
  // The job ends only once its row says so: the service is never idle
  // with the email sent and the order still saying it is queued.
  const records = d.messages.slice(from).filter((m) => m.type === "record");
  const done = records.findIndex((m) => m["body"].kind === "query" && /^UPDATE jobs SET status = 'done'/.test(m["body"].statement));
  const finished = records.findIndex((m) => m["body"].kind === "job" && m["body"].phase === "finished");
  assert.ok(done >= 0 && done < finished, "the job is marked done before it finishes");
  const order = await call("GET", `/api/orders/${number}`);
  assert.equal(order.body.order.email.status, "sent");
});
