// What a service asks of other machines (spec/services.md, "Requests to
// the outside"): whichever client asks, it goes through Spul's proxy, and
// any other connection is refused and named to the daemon.

import { describe, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection } from "../src/daemon.ts";
import { otherCertificate, Proxy } from "../src/outside.ts";
import { node, probes, type ProbeUnderTest } from "../src/probes.ts";
import { Service } from "../src/service.ts";

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 20_000 }, fn);

interface Launched {
  conn: Connection;
  proxy: Proxy;
  service: Service;
}

async function launch(t: TestContext, probe: ProbeUnderTest, env: Record<string, string> = {}): Promise<Launched> {
  const proxy = await Proxy.start();
  t.after(() => proxy.stop());
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const starting = Service.start(probe, {
    ...proxy.variables(),
    OTHER_CA: otherCertificate,
    SPUL_PROBE_URL: daemon.url,
    SPUL_PROBE_TOKEN: "token-1",
    SPUL_SERVICE: "cart",
    ...env,
  });
  starting.then((s) => t.after(() => s.stop())).catch(() => {});
  const conn = await daemon.connection();
  await conn.waitFor((m) => m.type === "hello", "hello");
  conn.welcome();
  const service = await starting;
  t.after(() => assert.deepEqual(conn.invalid, [], "every message matches the schema"));
  return { conn, proxy, service };
}

const blocked = (conn: Connection) => conn.messages.filter((m) => m.type === "blocked").map((m) => `${m.host as string}:${m.port as number}`);

for (const probe of probes.filter((p) => p.outside)) {
  describe(`other machines and the ${probe.name} service probe`, () => {
    test("each usual client asks the proxy, and is answered", async (t) => {
      const { conn, proxy, service } = await launch(t, probe);
      for (const url of ["https://api.mail.test/email", "http://api.mail.test:8025/email"]) {
        for (const via of ["", "&via=http", "&via=own"]) {
          const answer = await service.get(`/call?url=${encodeURIComponent(url)}${via}`);
          assert.deepEqual([answer.status, answer.body], [200, `GET ${url}`], `${url}${via}`);
        }
      }
      assert.deepEqual(blocked(conn), []);
      assert.deepEqual(proxy.failed, []);
    });

    test("any other connection to another machine is refused, each time", async (t) => {
      const { conn, proxy, service } = await launch(t, probe);
      for (let i = 0; i < 2; i++) {
        const answer = await service.get("/connect?host=smtp.mail.test&port=587");
        assert.equal(answer.status, 502);
        assert.match(answer.body, /Spul refused a connection to smtp\.mail\.test:587/);
      }
      await conn.waitFor(() => blocked(conn).length === 2, "both refusals");
      assert.deepEqual(blocked(conn), ["smtp.mail.test:587", "smtp.mail.test:587"]);
      assert.deepEqual(proxy.tunnels, []);
    });

    test("this machine is reached as ever", async (t) => {
      const { conn, proxy, service } = await launch(t, probe);
      const { hostname, port } = new URL(proxy.url);
      for (const host of [hostname, "localhost"]) {
        const answer = await service.get(`/connect?host=${host}&port=${port}`);
        assert.deepEqual([answer.status, answer.body], [200, "connected"], host);
      }
      assert.deepEqual(blocked(conn), []);
    });

    test("in an open world nothing is refused", async (t) => {
      const { conn, service } = await launch(t, probe, { SPUL_OUTSIDE: "open" });
      // A name that is no machine's, so it is asked of nobody.
      const answer = await service.get("/connect?host=smtp.mail.invalid&port=587");
      assert.equal(answer.status, 502);
      assert.doesNotMatch(answer.body, /Spul/);
      assert.deepEqual(blocked(conn), []);
    });
  });
}

describe("the clients that Node.js libraries bring", () => {
  const clients = { ...node, start: [process.execPath, fileURLToPath(new URL("../fixtures/node/clients.mjs", import.meta.url))] };
  const mail = "https://api.mail.test/email";
  const plain = "http://api.mail.test/email";
  // With Node.js's own support for the variables, and as before it had any.
  for (const support of ["1", "0"]) {
    test(`all ask the proxy, with NODE_USE_ENV_PROXY=${support}`, async (t) => {
      const { conn, proxy, service } = await launch(t, clients, { NODE_USE_ENV_PROXY: support });
      for (const [client, url] of [
        ["agent", mail],
        ["agent", mail],
        ["http-agent", plain],
        ["no-agent", mail],
        ["no-agent", plain],
        ["ca-list", mail],
        ["context", mail],
        ["dispatcher", mail],
      ] as const) {
        const answer = await service.get(`/${client}?url=${encodeURIComponent(url)}`);
        assert.deepEqual([answer.status, answer.body], [200, `GET ${url}`], client);
      }
      assert.deepEqual(blocked(conn), []);
      assert.deepEqual(proxy.failed, []);
    });
  }

  test("what is no HTTP is refused, in a worker thread too", async (t) => {
    const { conn, proxy, service } = await launch(t, clients);
    const refused: string[] = [];
    for (const [client, host] of [
      ["socket", "smtp.mail.test:587"],
      ["written", "smtp.mail.test:25"],
      ["tls", "smtp.mail.test:465"],
      ["websocket", "live.mail.test:80"],
      ["worker", "queue.mail.test:5672"],
    ] as const) {
      const scheme = client === "websocket" ? "ws" : "http";
      const answer = await service.get(`/${client}?url=${encodeURIComponent(`${scheme}://${host}`)}`);
      assert.equal(answer.status, 502, client);
      assert.match(answer.body, /^ECONNREFUSED Spul refused a connection/, client);
      refused.push(host);
      await conn.waitFor(() => blocked(conn).length === refused.length, client);
    }
    assert.deepEqual(blocked(conn), refused);
    assert.deepEqual(proxy.tunnels, []);
  });

  test("a client of HTTP/2 is heard at the proxy, which does not speak it", async (t) => {
    const { conn, proxy, service } = await launch(t, clients);
    const answer = await service.get(`/http2?url=${encodeURIComponent("https://grpc.mail.test")}`);
    assert.equal(answer.status, 502);
    assert.deepEqual(proxy.tunnels, ["grpc.mail.test:443"]);
    assert.deepEqual(blocked(conn), []);
  });
});
