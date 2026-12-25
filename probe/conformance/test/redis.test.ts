// The commands a service sends to Redis itself, through ioredis: each is
// recorded in its request's trace and is work until it is answered, and a
// read that waits for something does so by the session's clock.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { node, type ProbeUnderTest } from "../src/probes.ts";
import { findRedis, startRedis, type Redis } from "../src/redis.ts";
import { Service } from "../src/service.ts";

const START = 946684800000;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const TRACEPARENT = `00-${TRACE_ID}-fa0a615d3301a694-01`;

const found = findRedis();
const skip = "missing" in found && process.env["SPUL_REQUIRE_REDIS"] !== "1" ? found.missing : false;
let redis: Redis | undefined;
let shops = 0;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  redis = await startRedis(found.program);
});
after(() => redis?.stop());

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 15_000, skip }, fn);

interface Shop {
  conn: Connection;
  /** Asks for something, and waits for the answer. */
  post(path: string, body?: object): Promise<any>;
  /** Asks for it without waiting. */
  ask(path: string, body?: object): Promise<any>;
}

async function shop(t: TestContext, clock: "virtual" | "real" = "virtual"): Promise<Shop> {
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const path = fileURLToPath(new URL("../fixtures/redis/web.mjs", import.meta.url));
  const probe: ProbeUnderTest = { ...node, start: [process.execPath, path] };
  const env = { REDIS_URL: redis!.url(shops++), SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: "shop", SPUL_SERVICE: "shop" };
  const starting = Service.start(probe, env);
  starting.then((s) => t.after(() => s.stop())).catch(() => {});
  const conn = await daemon.connection(0);
  await conn.waitFor((m) => m.type === "hello", "hello");
  conn.welcome({ now_ms: START, seed: 7, clock });
  const service = await starting;
  t.after(() => {
    assert.deepEqual(conn.invalid, [], "every message matches the schema");
    assert.deepEqual(service.output.filter((line) => /Spul service probe|Error\b/.test(line)), [], "nothing went wrong unseen");
  });
  const ask = async (route: string, body: object = {}) => {
    const answer = await service.send("POST", route, { traceparent: TRACEPARENT }, JSON.stringify(body));
    return JSON.parse(answer.body);
  };
  let asked = 0;
  const post = async (route: string, body: object = {}) => {
    const nth = asked++;
    const answer = await ask(route, body);
    const answered = (m: Message) => m.type === "record" && (m as RecordMessage).body.phase === "answered";
    await conn.waitFor((m) => answered(m) && conn.messages.filter(answered).indexOf(m) === nth, `the answer to ${route}`);
    return answer;
  };
  return { conn, post, ask };
}

const queries = (conn: Connection) => conn.records().filter((r) => r.body.kind === "query");
const said = (conn: Connection) => queries(conn).map((r) => [r.body.statement, r.body.rows]);
const idle = (conn: Connection) => conn.waitForWork((w) => !w.items.some((it) => it.kind !== "timer") && w === conn.lastWork(), "an idle probe");

test("a command is recorded with its keys and never a value, in its request's trace", async (t) => {
  const { conn, post } = await shop(t);
  assert.deepEqual(await post("/carts", { cart: 1, items: { cup: 2, card: "4111" } }), { cup: "2", card: "4111" });
  const [set, all] = queries(conn);
  assert.deepEqual(set!.body, {
    kind: "query",
    database: new URL(redis!.url(0)).host,
    statement: "HSET cart:1",
    rows: 1,
    duration_ms: 0,
  });
  assert.equal(set!.origin.trace_id, TRACE_ID);
  assert.deepEqual([all!.body.statement, all!.body.rows], ["HGETALL cart:1", 4]);
  assert.equal(queries(conn).length, 2, "what the client asks for itself is not recorded");
  await idle(conn);
});

test("an answer of nothing has no values", async (t) => {
  const { conn, post } = await shop(t);
  for (let i = 0; i < 2; i++) assert.deepEqual(await post("/products", { product: "cup" }), { product: "cup", price: 7 });
  assert.deepEqual(said(conn), [["GET product:cup", 0], ["SET product:cup", 1], ["GET product:cup", 1]]);
});

test("a script goes by its name, however it is sent", async (t) => {
  const { conn, post } = await shop(t);
  const answers = [];
  for (let i = 0; i < 3; i++) answers.push(await post("/admit", { visitor: "ada" }));
  assert.deepEqual(answers, [1, 1, 0]);
  assert.deepEqual(said(conn), Array(3).fill(["EVALSHA admit visits:ada", 1]));
});

test("each command of a pipeline is recorded, but for one that fails", async (t) => {
  const { conn, post } = await shop(t);
  const [views, missing, error] = await post("/pipeline");
  assert.deepEqual([views, missing], [1, null]);
  assert.match(error, /WRONGTYPE/);
  assert.deepEqual(said(conn), [["INCR views", 1], ["GET missing", 0]]);
  assert.ok(queries(conn).every((r) => r.origin.trace_id === TRACE_ID));
  assert.match(await post("/wrong"), /not an integer/);
  assert.deepEqual(said(conn).slice(2), [["SET name", 1]]);
  await idle(conn);
});

test("each command of a transaction is recorded once it has happened", async (t) => {
  const { conn, post } = await shop(t);
  await post("/carts", { cart: 1, items: { cup: 2 } });
  assert.equal(await post("/checkout", { cart: 1 }), 1);
  assert.deepEqual(said(conn).slice(2), [["WATCH cart:1", 1], ["RPUSH orders", 1], ["DEL cart:1", 1]]);
  assert.equal(await post("/checkout/late", { cart: 1 }), null);
  assert.deepEqual(said(conn).slice(5), [["WATCH cart:1", 1], ["SET search:x", 1], ["HSET cart:1", 1]]);
  assert.deepEqual(await post("/buffers"), ["1"]);
  assert.deepEqual(said(conn).slice(8), [["LRANGE orders", 1]]);
  await idle(conn);
});

test("commands that ioredis gathers or prefixes are recorded as they are sent", async (t) => {
  const { conn, post } = await shop(t);
  assert.deepEqual(await post("/batched"), [null, null]);
  assert.deepEqual(await post("/search", { words: ["cup", "tea"] }), [null, null]);
  assert.equal(await post("/groups"), "OK");
  assert.deepEqual(said(conn), [["GET a", 0], ["GET b", 0], ["MGET search:cup search:tea", 2], ["XGROUP CREATE stream", 1]]);
  assert.ok(queries(conn).every((r) => r.origin.trace_id === TRACE_ID));
});

test("what BullMQ asks on the same connection is its own", async (t) => {
  const { conn, post } = await shop(t);
  await post("/mail");
  await post("/products", { product: "cup" });
  assert.deepEqual(said(conn), [["GET product:cup", 0], ["SET product:cup", 1]]);
  assert.deepEqual(conn.records().filter((r) => r.body.kind === "job").map((r) => r.body.phase), ["queued"]);
});

test("a read that waits is not work, and gives up when the clock says so", async (t) => {
  const { conn, post, ask } = await shop(t);
  await post("/parcels/wait", { seconds: 5 });
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 5000 && !w.items.some((it) => it.kind !== "timer"), "a timer alone");
  await conn.command({ type: "clock.advance", to_ms: START + 4000 });
  assert.deepEqual(await post("/parcels/seen"), []);
  await conn.command({ type: "clock.advance", to_ms: START + 5000 });
  await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.statement === "BLPOP parcels", "the end of the read");
  assert.deepEqual(await post("/parcels/seen"), ["none"]);
  assert.deepEqual(said(conn), [["BLPOP parcels", 0]]);

  const next = ask("/parcels/stream", { ms: 1500 });
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 6500, "the read's timer");
  await conn.command({ type: "clock.advance", to_ms: START + 6500 });
  assert.equal(await next, null);
  assert.deepEqual(said(conn).slice(1), [["XREAD scans", 0]]);
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null);
});

test("a read that waits ends with what comes, and its timer with it", async (t) => {
  const { conn, post, ask } = await shop(t);
  const next = ask("/parcels/next", { seconds: 5 });
  await conn.waitForWork((w) => w.next_due_ms === START + 5000, "the read's timer");
  assert.equal(await post("/parcels", { parcel: "p1" }), 1);
  assert.equal(await next, "p1");
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === null && !w.items.length, "nothing more to wait for");
  assert.deepEqual(said(conn).sort(), [["BLPOP parcels", 2], ["RPUSH parcels", 1]]);
});

test("on real time a read gives up by itself", async (t) => {
  const { conn, post } = await shop(t, "real");
  assert.equal(await post("/parcels/next", { seconds: 0.05 }), null);
  assert.deepEqual(said(conn), [["BLPOP parcels", 0]]);
});

test("a subscription is not work", async (t) => {
  const { conn, post } = await shop(t);
  await post("/subscribe");
  assert.deepEqual(said(conn), [["SUBSCRIBE", 1]]);
  await idle(conn);
});
