// The service probe contract (spec/probe.md, "Service probes"), checked
// the same way for every probe: a fake daemon welcomes the probe in a
// fixture service, the test drives the service over HTTP, and every
// message the probe sends must match spec/protocol.schema.json.

import { test, describe, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { createServer, type IncomingHttpHeaders } from "node:http";
import { Connection, FakeDaemon, type Message, type RecordMessage, type Welcome } from "../src/daemon.ts";
import { probes, type ProbeUnderTest } from "../src/probes.ts";
import { Service } from "../src/service.ts";

const START = 946684800000;
// The trace of cause a1 with seed 0 (spec/services.md).
const TRACE_ID = "e57fce2c132181f13b920beb08962d01";
const SPAN_ID = "4c379aa17da9771c";
const TRACEPARENT = `00-${TRACE_ID}-${SPAN_ID}-01`;

interface Launched {
  daemon: FakeDaemon;
  conn: Connection;
  hello: Message;
  service: Service;
}

/** Starts the fixture with its probe, welcomes the probe and waits for the service to listen. */
async function launch(t: TestContext, probe: ProbeUnderTest, welcome: Welcome = {}): Promise<Launched> {
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const starting = Service.start(probe, {
    PLUMB_PROBE_URL: daemon.url,
    PLUMB_PROBE_TOKEN: "token-1",
    PLUMB_SERVICE: "cart",
  });
  starting.then((s) => t.after(() => s.stop())).catch(() => {});
  const conn = await daemon.connection();
  const hello = await conn.waitFor((m) => m.type === "hello", "hello");
  conn.welcome(welcome);
  const service = await starting;
  t.after(() => assert.deepEqual(conn.invalid, [], "every message matches the schema"));
  return { daemon, conn, hello, service };
}

/** An HTTP server that answers `echo` and keeps each request's headers. */
async function echoServer(t: TestContext): Promise<{ url: string; seen: IncomingHttpHeaders[] }> {
  const seen: IncomingHttpHeaders[] = [];
  const server = createServer((req, res) => {
    seen.push(req.headers);
    res.end("echo");
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise<void>((resolve) => server.close(() => resolve())));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("no address");
  return { url: `http://127.0.0.1:${address.port}/echo`, seen };
}

for (const probe of probes) {
  describe(`the ${probe.runtime} service probe`, () => {
    describe("connecting", () => {
      test("says hello first, with protocol 1, the token, the service and its process", async (t) => {
        const { conn, hello, service } = await launch(t, probe);
        assert.equal(conn.messages[0], hello, "hello is the first message");
        assert.equal(hello.protocol, 1);
        assert.equal(hello.token, "token-1");
        assert.equal(hello.service, "cart");
        assert.equal(hello.pid, service.child.pid);
        assert.match(String(hello.runtime_version), new RegExp(`^${probe.runtime} \\d`));
        assert.ok(String(hello.probe).length > 0);
      });

      test("reports its work at once after welcome", async (t) => {
        const { conn } = await launch(t, probe);
        const work = await conn.waitForWork(() => true, "the first work", 1);
        assert.equal(conn.messages.indexOf(work), 1, "work is the first message after hello");
        assert.deepEqual(
          work.items.filter((i) => !i.periodic),
          [],
          "a service that has started and is serving nothing is idle",
        );
      });

      test("leaves the service running unchanged without its variables", async (t) => {
        const service = await Service.start(probe, {});
        t.after(() => service.stop());
        assert.deepEqual(await service.get("/hello"), { status: 200, body: "hello" });
      });

      test("leaves the service running unchanged when the daemon cannot be reached", async (t) => {
        const daemon = await FakeDaemon.start();
        const url = daemon.url;
        await daemon.stop();
        const service = await Service.start(probe, { PLUMB_PROBE_URL: url, PLUMB_PROBE_TOKEN: "t", PLUMB_SERVICE: "cart" });
        t.after(() => service.stop());
        assert.deepEqual(await service.get("/hello"), { status: 200, body: "hello" });
      });

      test("leaves the service running unchanged when the daemon refuses it", async (t) => {
        const daemon = await FakeDaemon.start();
        t.after(() => daemon.stop());
        const starting = Service.start(probe, { PLUMB_PROBE_URL: daemon.url, PLUMB_PROBE_TOKEN: "wrong", PLUMB_SERVICE: "cart" });
        const conn = await daemon.connection();
        await conn.waitFor((m) => m.type === "hello", "hello");
        conn.close("the token is wrong");
        const service = await starting;
        t.after(() => service.stop());
        assert.deepEqual(await service.get("/hello"), { status: 200, body: "hello" });
        assert.equal(conn.messages.length, 1, "nothing after hello");
      });
    });

    describe("requests", () => {
      test("records each request received and answered, in its trace", async (t) => {
        const { conn, service } = await launch(t, probe);
        const res = await service.get("/status?code=201", { traceparent: TRACEPARENT });
        assert.equal(res.status, 201);
        const answered = await conn.waitFor<RecordMessage>(
          (m) => m.type === "record" && (m as RecordMessage).body.phase === "answered",
          "the answered record",
        );
        const records = conn.records();
        assert.equal(records.length, 2);
        const origin = { process: "service:cart", trace_id: TRACE_ID, span_id: SPAN_ID };
        assert.deepEqual(records[0], {
          type: "record",
          origin,
          body: { kind: "request", phase: "received", method: "GET", path: "/status?code=201" },
        });
        assert.deepEqual(answered.origin, origin);
        assert.equal(answered.body.status, 201);
        assert.equal(answered.body.path, "/status?code=201");
        assert.equal(typeof answered.body.duration_ms, "number");
      });

      test("records a request with no traceparent with no trace", async (t) => {
        const { conn, service } = await launch(t, probe);
        await service.get("/hello");
        await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.phase === "answered", "answered");
        for (const r of conn.records()) assert.deepEqual(r.origin, { process: "service:cart" });
      });

      test("a request is work, in its trace, until it is answered", async (t) => {
        const { conn, service } = await launch(t, probe);
        const answer = service.get("/later?ms=1000", { traceparent: TRACEPARENT });
        const busy = await conn.waitForWork((w) => w.items.some((i) => i.kind === "request"), "the request as work");
        const item = busy.items.find((i) => i.kind === "request")!;
        assert.equal(item.trace_id, TRACE_ID);
        assert.match(item.id, /^GET \/later/);
        const reply = await conn.command({ type: "clock.advance", to_ms: START + 1000 });
        assert.ok(reply.result, `advance: ${JSON.stringify(reply)}`);
        assert.equal((await answer).body, "later 1000");
        await conn.waitForWork((w) => w.items.filter((i) => !i.periodic).length === 0, "idle again");
      });
    });

    describe("the trace", () => {
      for (const via of ["", "&via=http"]) {
        const client = via ? "the lower-level client" : "the usual client";
        test(`is added to calls the service makes while serving a request (${client})`, async (t) => {
          const { service } = await launch(t, probe, { clock: "real" });
          const echo = await echoServer(t);
          const res = await service.get(`/call?url=${encodeURIComponent(echo.url)}${via}`, { traceparent: TRACEPARENT });
          assert.deepEqual(res, { status: 200, body: "echo" });
          assert.equal(echo.seen[0]?.traceparent, TRACEPARENT);
        });

        test(`is not invented for a request that has none (${client})`, async (t) => {
          const { service } = await launch(t, probe, { clock: "real" });
          const echo = await echoServer(t);
          await service.get(`/call?url=${encodeURIComponent(echo.url)}${via}`);
          assert.equal(echo.seen[0]?.traceparent, undefined);
        });
      }
    });

    describe("the virtual clock", () => {
      test("starts at welcome's now_ms", async (t) => {
        const { conn, service } = await launch(t, probe, { now_ms: START });
        const { now, monotonic } = JSON.parse((await service.get("/now")).body) as { now: number; monotonic: number };
        assert.equal(now, START);
        assert.equal(typeof monotonic, "number");
        const reply = await conn.command({ type: "clock.now" });
        assert.deepEqual(reply.result, { now_ms: START, fired: 0, pending: 0, next_due_ms: null });
      });

      test("a timer due later waits for clock.advance, which runs what fell due in order", async (t) => {
        const { conn, service } = await launch(t, probe);
        const first = service.get("/later?ms=500");
        const second = service.get("/later?ms=1500");
        await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "request").length === 2 && w.next_due_ms === START + 500,
          "two requests waiting, the first due at +500",
        );
        const done: string[] = [];
        void first.then((r) => done.push(r.body));
        void second.then((r) => done.push(r.body));

        const a = await conn.command({ type: "clock.advance", to_ms: START + 1000 });
        assert.deepEqual(a.result, { now_ms: START + 1000, fired: 1, pending: 1, next_due_ms: START + 1500 });
        assert.equal((await first).body, "later 500");
        await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "request").length === 1 && w.next_due_ms === START + 1500,
          "one request left, due at +1500",
        );
        const now = JSON.parse((await service.get("/now")).body) as { now: number };
        assert.equal(now.now, START + 1000, "the clock stays where clock.advance left it");

        const b = await conn.command({ type: "clock.advance", to_ms: START + 2000 });
        assert.deepEqual(b.result, { now_ms: START + 2000, fired: 1, pending: 0, next_due_ms: null });
        assert.equal((await second).body, "later 1500");
        assert.deepEqual(done, ["later 500", "later 1500"]);
      });

      test("a timer due now runs without the clock moving", async (t) => {
        const { service } = await launch(t, probe);
        assert.equal((await service.get("/later?ms=0")).body, "later 0");
      });

      test("clock.advance to before the clock's position is an error", async (t) => {
        const { conn } = await launch(t, probe);
        const reply = await conn.command({ type: "clock.advance", to_ms: START - 1 });
        assert.equal(typeof reply.error, "string");
        assert.equal("result" in reply, false);
      });

      test("random numbers follow the seed", async (t) => {
        const draw = async (seed: number) => {
          const { service } = await launch(t, probe, { seed });
          return (JSON.parse((await service.get("/random")).body) as { random: number }).random;
        };
        const a = await draw(7);
        assert.equal(await draw(7), a);
        assert.notEqual(await draw(8), a);
      });
    });

    describe("a real clock", () => {
      test("is not taken over", async (t) => {
        const before = Date.now();
        const { service } = await launch(t, probe, { clock: "real", now_ms: START });
        const { now } = JSON.parse((await service.get("/now")).body) as { now: number };
        assert.ok(now >= before - 1000 && now <= Date.now() + 1000, `${now} is the real time`);
      });
    });

    describe("declared work", () => {
      test("is work until it ends; work named as periodic is periodic", async (t) => {
        const { conn, service } = await launch(t, probe, { periodic: [{ name: "sweep", every_ms: 60000 }] });
        await service.get("/declare?id=sweep");
        await service.get("/declare?id=email");
        const both = await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "other").length === 2,
          "both declared items",
        );
        const others = both.items.filter((i) => i.kind === "other");
        assert.deepEqual(others.find((i) => i.id === "sweep"), { kind: "other", id: "sweep", periodic: true });
        assert.deepEqual(others.find((i) => i.id === "email"), { kind: "other", id: "email" });
        await service.get("/end?id=email");
        await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "other").map((i) => i.id).join() === "sweep",
          "only the periodic work left",
        );
      });
    });
  });
}
