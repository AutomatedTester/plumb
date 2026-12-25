// Jobs sent and run through BullMQ, by a web server and a worker of one
// service that know nothing of Spul: each is recorded and is work as a job
// the application reports would be.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { node, type ProbeUnderTest } from "../src/probes.ts";
import { findRedis, startRedis, type Redis } from "../src/redis.ts";
import { Service } from "../src/service.ts";

const START = 946684800000;
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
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

interface Part {
  conn: Connection;
  post(path: string, body?: object): Promise<any>;
}

/** Starts the shop's web server, on a database of its own; its worker starts when asked. */
async function shop(t: TestContext): Promise<{ web: Part; worker(): Promise<Part> }> {
  const url = redis!.url(shops++);
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  let parts = 0;
  const start = async (file: string): Promise<Part> => {
    const path = fileURLToPath(new URL(`../fixtures/bullmq/${file}`, import.meta.url));
    const probe: ProbeUnderTest = { ...node, start: [process.execPath, path] };
    const env = { REDIS_URL: url, SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: file, SPUL_SERVICE: "shop" };
    const starting = Service.start(probe, env);
    starting.then((s) => t.after(() => s.stop())).catch(() => {});
    const conn = await daemon.connection(parts++);
    await conn.waitFor((m) => m.type === "hello", "hello");
    conn.welcome({ now_ms: START, seed: 7 });
    const service = await starting;
    t.after(() => {
      assert.deepEqual(conn.invalid, [], "every message matches the schema");
      assert.deepEqual(service.output.filter((line) => /Spul service probe|Error\b/.test(line)), [], "nothing went wrong unseen");
    });
    const post = async (route: string, body: object = {}) => {
      const from = conn.messages.length;
      const answer = await service.send("POST", route, { traceparent: TRACEPARENT }, JSON.stringify(body));
      // The answer can get here before what the probe said until then.
      const answered = (m: Message) => m.type === "record" && (m as RecordMessage).body.phase === "answered";
      await conn.waitFor(answered, `the answer to ${route}`, from);
      return JSON.parse(answer.body);
    };
    return { conn, post };
  };
  return { web: await start("web.mjs"), worker: () => start("worker.mjs") };
}

const steps = (conn: Connection) => conn.records().filter((r) => r.body.kind === "job");
const said = (conn: Connection) => steps(conn).map((r) => `${r.body.phase} ${r.body.job}`);
/** The `n`th time that a job with this name takes this step. */
const step = (conn: Connection, phase: string, job: string, n = 0) => {
  const wanted = (m: Message) => {
    const r = m as RecordMessage;
    return r.type === "record" && r.body.kind === "job" && r.body.phase === phase && r.body.job === job;
  };
  return conn.waitFor<RecordMessage>((m) => wanted(m) && conn.records().filter(wanted).indexOf(m as RecordMessage) === n, `${phase} ${job}`);
};
const idle = (conn: Connection) => conn.waitForWork((w) => !w.items.length && w === conn.lastWork(), "an idle probe");
const dueIn = (r: RecordMessage) => Number(r.body.due_ms) - START;

test("a job is queued in its request's trace, and runs in it", async (t) => {
  const { web, worker } = await shop(t);
  const { job } = await web.post("/orders", { email: "ada@example.com" });
  const queued = await step(web.conn, "queued", "receipt");
  assert.deepEqual(queued.body, { kind: "job", phase: "queued", queue: "mail", job: "receipt", id: job });
  assert.equal(queued.origin.trace_id, TRACE_ID);
  const { items } = await web.conn.waitForWork((w) => w.items.length === 1 && w === web.conn.lastWork(), "the job alone to wait");
  assert.deepEqual(items, [{ kind: "job", id: `mail ${job}`, detail: "receipt", queued: true, trace_id: TRACE_ID }]);

  const { conn } = await worker();
  const finished = await step(conn, "finished", "receipt");
  assert.deepEqual([finished.body.id, finished.origin.trace_id], [job, TRACE_ID]);
  assert.deepEqual(said(conn), ["started receipt", "finished receipt"]);
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null, "BullMQ's own timers are not reported");
});

test("jobs added together are each queued", async (t) => {
  const { web, worker } = await shop(t);
  const { jobs } = await web.post("/newsletters", { emails: ["ada@example.com", "bo@example.com", "cy@example.com"] });
  assert.deepEqual(steps(web.conn).map((r) => [r.body.phase, r.body.id]), jobs.map((id: string) => ["queued", id]));
  const { conn } = await worker();
  await step(conn, "finished", "newsletter", 2);
  assert.deepEqual(steps(conn).filter((r) => r.body.phase === "finished").map((r) => r.body.id), jobs);
});

test("a delayed job runs once the clock reaches it, and not before", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/reminders", { email: "ada@example.com", hours: 2 });
  assert.equal(dueIn(await step(web.conn, "queued", "reminder")), 2 * HOUR);
  await idle(web.conn);
  const { conn } = await worker();
  await web.post("/orders", { email: "ada@example.com" });
  await step(conn, "finished", "receipt");
  for (const at of [HOUR, 2 * HOUR]) {
    assert.deepEqual(said(conn), ["started receipt", "finished receipt"]);
    for (const it of [web.conn, conn]) await it.command({ type: "clock.advance", to_ms: START + at });
  }
  assert.equal((await step(conn, "finished", "reminder")).origin.trace_id, TRACE_ID);
});

test("a job that is there already is not queued again", async (t) => {
  const { web } = await shop(t);
  const first = await web.post("/reminders", { email: "ada@example.com", hours: 2 });
  assert.deepEqual(await web.post("/reminders", { email: "ada@example.com", hours: 3 }), first);
  assert.deepEqual(said(web.conn), ["queued reminder"]);
});

test("a job that makes way for a later one is cancelled", async (t) => {
  const { web } = await shop(t);
  const { job } = await web.post("/prices", { price: 1 });
  const { job: later } = await web.post("/prices", { price: 2 });
  assert.notEqual(job, later);
  assert.deepEqual(steps(web.conn).map((r) => [r.body.phase, r.body.id]), [["queued", job], ["cancelled", job], ["queued", later]]);
});

test("a delayed job can be moved, run at once, or cancelled", async (t) => {
  const { web, worker } = await shop(t);
  const { job } = await web.post("/reminders", { email: "ada@example.com", hours: 2 });
  await web.post("/reminders/move", { job, hours: 5 });
  assert.equal(dueIn(await step(web.conn, "queued", "reminder", 1)), 5 * HOUR);
  await web.post("/reminders/now", { job });
  assert.equal((await step(web.conn, "queued", "reminder", 2)).body.due_ms, undefined);
  const { conn } = await worker();
  await step(conn, "finished", "reminder");

  await web.post("/reminders/cancel", await web.post("/reminders", { email: "bo@example.com", hours: 2 }));
  await web.post("/reminders", { email: "cy@example.com", hours: 2 });
  await web.post("/drain");
  assert.deepEqual(said(web.conn).slice(-4), ["queued reminder", "cancelled reminder", "queued reminder", "cancelled reminder"]);
});

test("a failed job is queued again, at once or after its delay on the service's clock", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/orders", { email: "bounces@example.com" });
  const { conn } = await worker();
  const failed = await step(conn, "failed", "receipt", 1);
  assert.equal(failed.body.error, "the mailbox does not exist");
  assert.deepEqual(said(conn), ["started receipt", "failed receipt", "queued receipt", "started receipt", "failed receipt"]);
  assert.ok(steps(conn).every((r) => r.origin.trace_id === TRACE_ID));
  await idle(conn);

  await web.post("/failures", { email: "bounces@example.com", delay: MINUTE });
  assert.equal(dueIn(await step(conn, "queued", "receipt", 1)), MINUTE);
  await idle(conn);
  await conn.command({ type: "clock.advance", to_ms: START + MINUTE });
  await step(conn, "failed", "receipt", 3);
  await idle(conn);
});

test("a job that failed for good can be retried by hand", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  const order = await web.post("/orders", { email: "bounces@example.com" });
  await step(conn, "failed", "receipt", 1);
  await idle(conn);
  await web.post("/failures/retry", order);
  await step(web.conn, "queued", "receipt", 1);
  await step(conn, "failed", "receipt", 2);
  await idle(conn);
});

test("a handler can put its own job off", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  await web.post("/orders", { email: "full@example.com" });
  assert.equal(dueIn(await step(conn, "queued", "receipt")), MINUTE);
  await idle(conn);
  await conn.command({ type: "clock.advance", to_ms: START + MINUTE });
  await step(conn, "finished", "receipt", 1);
  assert.deepEqual(said(conn), ["started receipt", "finished receipt", "queued receipt", "started receipt", "finished receipt"]);
});

test("a flow's last job is queued once those before it are done", async (t) => {
  const { web, worker } = await shop(t);
  const { job, children } = await web.post("/packages", { parts: ["cup", "saucer"] });
  assert.deepEqual(steps(web.conn).map((r) => [r.body.phase, r.body.id]), children.map((id: string) => ["queued", id]));
  const { conn } = await worker();
  const finished = await step(conn, "finished", "pack");
  assert.deepEqual([finished.body.id, finished.origin.trace_id], [job, TRACE_ID]);
  const order = said(conn);
  assert.equal(order.filter((it) => it === "queued pack").length, 1);
  assert.ok(order.indexOf("queued pack") < order.indexOf("started pack"));
  await idle(conn);
});

test("a job taken and completed in a request is that request's work", async (t) => {
  const { web } = await shop(t);
  const { job } = await web.post("/exports");
  assert.deepEqual(await web.post("/exports/run"), { job });
  assert.deepEqual(said(web.conn), ["queued export", "started export", "finished export"]);
  await idle(web.conn);
});

test("each run of a schedule queues the next", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/digest");
  await step(web.conn, "queued", "digest");
  const { conn } = await worker();
  await step(conn, "finished", "digest");
  const next = await step(conn, "queued", "digest");
  assert.equal(dueIn(next), HOUR);
  await idle(conn);
  await conn.command({ type: "clock.advance", to_ms: START + HOUR });
  await step(conn, "finished", "digest", 1);
});
