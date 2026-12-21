// The fluent API is sugar over the protocol: every call below must make
// exactly one schema-valid protocol request, and turn its verdict into a
// return (pass) or a typed error (fail or tool_error), and nothing more.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormatsModule from "ajv-formats";
import {
  Session,
  expect,
  PlumbFailure,
  PlumbToolError,
  type Caller,
  type Method,
  type Methods,
} from "../src/index.ts";

const spec = join(import.meta.dirname, "../../../spec");
const read = (path: string): unknown => JSON.parse(readFileSync(path, "utf8"));
const addFormats = addFormatsModule as unknown as (ajv: Ajv2020) => void;
const ajv = new Ajv2020({ strict: false, allErrors: true });
addFormats(ajv);
ajv.addSchema(read(join(spec, "protocol.schema.json")) as object);
ajv.addSchema(read(join(spec, "timeline.schema.json")) as object);
ajv.addSchema(read(join(spec, "world.schema.json")) as object);
ajv.addSchema(read(join(spec, "services.schema.json")) as object);

const paramsDef: Record<Method, string> = {
  "session.new": "SessionNewParams",
  "session.end": "SessionRef",
  "app.open": "AppOpenParams",
  "act.perform": "ActPerformParams",
  "tree.get": "TreeGetParams",
  "assert.state": "AssertStateParams",
  "assert.history": "AssertHistoryParams",
  "timeline.query": "TimelineQueryParams",
  "build.run": "BuildRunParams",
  "test.run": "TestRunParams",
  "clock.advance": "ClockAdvanceParams",
  "clock.now": "SessionRef",
  "snapshot.save": "SnapshotSaveParams",
  "snapshot.restore": "SnapshotRestoreParams",
  "timeline.diverge": "DivergeParams",
  "contract.check": "ContractCheckParams",
  "handle.read": "HandleReadParams",
  "session.fork": "SessionForkParams",
  "session.promote": "SessionPromoteParams",
  "graph.gaps": "GraphGapsParams",
  "app.lifecycle": "AppLifecycleParams",
  "http.send": "HttpSendParams",
  "component.mount": "ComponentMountParams",
};

interface Call {
  method: Method;
  params: unknown;
}

/** A fake daemon that records each call, checks it against the schema and
 * answers from a script. */
class FakeDaemon implements Caller {
  readonly calls: Call[] = [];
  readonly answers: unknown[] = [];

  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    const validate = ajv.getSchema(`https://plumb.dev/spec/protocol.schema.json#/$defs/${paramsDef[method]}`);
    assert.ok(validate, `no params definition for ${method}`);
    assert.ok(validate(params), `${method} params: ${JSON.stringify(validate.errors)}`);
    this.calls.push({ method, params });
    const answer = this.answers.shift();
    if (answer instanceof Error) return Promise.reject(answer);
    return Promise.resolve(answer as Methods[M]["result"]);
  }
}

const pass = { outcome: "pass", detail: "ok" };
const actPass = { outcome: "pass", received_by: "n2", diff: { from_version: 1, to_version: 2, ops: [] } };

async function started(): Promise<{ daemon: FakeDaemon; session: Session }> {
  const daemon = new FakeDaemon();
  daemon.answers.push({ session: "s1", run: "r1" });
  const session = await Session.start(daemon);
  daemon.calls.length = 0;
  return { daemon, session };
}

test("Session.start makes one session.new call and keeps its session and run", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push({ session: "s1", run: "r1" });
  const session = await Session.start(daemon, { capabilities: ["promote"] });
  assert.equal(session.id, "s1");
  assert.equal(session.run, "r1");
  assert.deepEqual(daemon.calls, [{ method: "session.new", params: { capabilities: ["promote"] } }]);
});

test("Session.start keeps the snapshot its test starts from, and saveSnapshot saves under its key", async () => {
  const daemon = new FakeDaemon();
  const key = { name: "chosen-run", setup: "e2e/snapshots/runs.ts#chosenRun", inputs: "sha256:" + "a".repeat(64) };
  const snapshot = { ...key, id: "sha256:" + "b".repeat(64), restored: false };
  const saved = { id: snapshot.id, name: key.name, blob: "sha256:" + "c".repeat(64), bytes: 10 };
  daemon.answers.push({ session: "s1", run: "r1", snapshot }, saved);
  const session = await Session.start(daemon, { test: "@plumb/e2e::x" });
  assert.deepEqual(session.snapshot, snapshot);
  assert.deepEqual(await session.saveSnapshot(), saved);
  assert.deepEqual(daemon.calls[1], { method: "snapshot.save", params: { session: "s1", ...key } });
});

test("saveSnapshot refuses a session whose test names no snapshot, without a call", async () => {
  const { daemon, session } = await started();
  assert.equal(session.snapshot, undefined);
  await assert.rejects(session.saveSnapshot(), /names no snapshot/);
  assert.deepEqual(daemon.calls, []);
});

test("open and end are one call each", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ version: 1 }, {});
  assert.deepEqual(await session.open("http://localhost/"), { version: 1 });
  await session.end();
  assert.deepEqual(daemon.calls, [
    { method: "app.open", params: { session: "s1", url: "http://localhost/" } },
    { method: "session.end", params: { session: "s1" } },
  ]);
});

test("app.button(name).tap() is one act.perform with a role-and-name locator", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass);
  const result = await session.app.button("Checkout").tap();
  assert.equal(result.received_by, "n2");
  assert.deepEqual(daemon.calls, [
    { method: "act.perform", params: { session: "s1", intent: "tap", locator: { role: "button", name: "Checkout" } } },
  ]);
});

test("nesting a locator inside another sends a within chain", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass);
  await session.app.region("Event 3").dialog("Payment").button("Pay").tap();
  assert.deepEqual(daemon.calls[0]?.params, {
    session: "s1",
    intent: "tap",
    locator: {
      role: "button",
      name: "Pay",
      within: { role: "dialog", name: "Payment", within: { role: "region", name: "Event 3" } },
    },
  });
});

test("every intent maps to act.perform, with text where it takes one", async () => {
  const { daemon, session } = await started();
  const box = session.app.textbox("Card number");
  daemon.answers.push(actPass, actPass, actPass, actPass);
  await box.type("4242");
  await session.app.role("combobox", "Country").choose("Wales");
  await box.scroll();
  await box.hover();
  assert.deepEqual(
    daemon.calls.map((c) => {
      const p = c.params as { intent: string; text?: string };
      return [p.intent, p.text];
    }),
    [["type", "4242"], ["choose", "Wales"], ["scroll", undefined], ["hover", undefined]],
  );
});

test("a role without a name and a test handle are valid locators", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass, actPass);
  await session.app.role("main").tap();
  await session.app.handle("canvas-1").tap();
  assert.deepEqual(
    daemon.calls.map((c) => (c.params as { locator: unknown }).locator),
    [{ role: "main" }, { handle: "canvas-1" }],
  );
});

test("expect(...) matchers are one assert.state call each", async () => {
  const { daemon, session } = await started();
  const pay = session.app.button("Pay");
  daemon.answers.push(pass, pass, pass, pass, pass, pass);
  await expect(pay).toBeVisible();
  await expect(pay).toBeHidden();
  await expect(pay).toBeEnabled();
  await expect(pay).toBeDisabled();
  await expect(pay).toHaveValue("42");
  await session.expect(pay).toHaveName("Pay now");
  assert.deepEqual(
    daemon.calls.map((c) => [c.method, (c.params as { expect: unknown }).expect]),
    [
      ["assert.state", { visible: true }],
      ["assert.state", { visible: false }],
      ["assert.state", { enabled: true }],
      ["assert.state", { enabled: false }],
      ["assert.state", { value: "42" }],
      ["assert.state", { name: "Pay now" }],
    ],
  );
});

test("history predicates are one assert.history call each", async () => {
  const { daemon, session } = await started();
  const pay = session.app.button("Pay");
  const post = { stream: "network", method: "POST", url: "/api/pay" } as const;
  daemon.answers.push(pass, pass, pass);
  await session.history.once(pay);
  await session.history.never({ stream: "log", url: "/api/error" });
  await session.history.before(pay, post);
  assert.deepEqual(
    daemon.calls.map((c) => c.params),
    [
      { session: "s1", predicate: "once", subject: { stream: "action", locator: { role: "button", name: "Pay" } } },
      { session: "s1", predicate: "never", subject: { stream: "log", url: "/api/error" } },
      {
        session: "s1",
        predicate: "before",
        subject: { stream: "action", locator: { role: "button", name: "Pay" } },
        other: post,
      },
    ],
  );
});

test("a fail verdict throws PlumbFailure with the daemon's detail", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ outcome: "fail", detail: 'no heading "Done"', events: [4] });
  await assert.rejects(expect(session.app.heading("Done")).toBeVisible(), (e: unknown) => {
    assert.ok(e instanceof PlumbFailure);
    assert.equal(e.message, 'no heading "Done"');
    assert.deepEqual(e.events, [4]);
    return true;
  });
});

test("a tool_error verdict throws PlumbToolError, never PlumbFailure", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ outcome: "tool_error", detail: "browser gone" });
  daemon.answers.push({ outcome: "tool_error", received_by: "", diff: { from_version: 1, to_version: 1, ops: [] } });
  await assert.rejects(session.history.once(session.app.button("Pay")), (e: unknown) => {
    assert.ok(e instanceof PlumbToolError);
    assert.ok(!(e instanceof PlumbFailure));
    return true;
  });
  await assert.rejects(session.app.button("Pay").tap(), PlumbToolError);
});

test("a failed action throws PlumbFailure", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ outcome: "fail", received_by: "n9", diff: { from_version: 1, to_version: 1, ops: [] } });
  await assert.rejects(session.app.button("Pay").tap(), PlumbFailure);
});

test("tree() and timeline() are one call each, timeline on the session's run", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ version: 1, root: {}, bytes: 2, handles: [] }, { events: [], bytes: 0 });
  await session.tree({ depth: 2 });
  await session.timeline({ streams: ["action"] });
  assert.deepEqual(daemon.calls, [
    { method: "tree.get", params: { session: "s1", depth: 2 } },
    { method: "timeline.query", params: { run: "r1", streams: ["action"] } },
  ]);
});

test("a session reads its platform, web when the daemon does not say", async () => {
  const daemon: Caller = { call: async () => ({ session: "s1", run: "r1" }) } as unknown as Caller;
  assert.deepEqual((await Session.start(daemon)).platform, { name: "web" });
  const android: Caller = {
    call: async () => ({ session: "s2", platform: { name: "android", version: "16", form: "phone" } }),
  } as unknown as Caller;
  assert.equal((await Session.start(android)).platform.name, "android");
});

test("lifecycle sends app.lifecycle for the session", async () => {
  const calls: [string, unknown][] = [];
  const daemon = {
    call: async (method: string, params: unknown) => {
      calls.push([method, params]);
      return method === "session.new" ? { session: "s1" } : { version: 3, seq: 9 };
    },
  } as unknown as Caller;
  const session = await Session.start(daemon);
  assert.deepEqual(await session.lifecycle({ event: "open_link", url: "checkout://cart" }), { version: 3, seq: 9 });
  assert.deepEqual(calls[1], ["app.lifecycle", { session: "s1", event: "open_link", url: "checkout://cart" }]);
});

test("send and mount call http.send and component.mount for the session", async () => {
  const calls: [string, unknown][] = [];
  const daemon = {
    call: async (method: string, params: unknown) => {
      calls.push([method, params]);
      if (method === "session.new") return { session: "s1", client: "none" };
      if (method === "http.send") return { outcome: "answered", status: 201, headers: {}, seq: 2, bytes: 0, handles: [] };
      return { version: 1, url: "http://plumb.test/components/badge", seq: 3 };
    },
  } as unknown as Caller;
  const session = await Session.start(daemon, { client: "none" });
  assert.equal(session.client, "none");
  const sent = await session.send("cart", { method: "POST", path: "/orders", body: { cart: "c-17" } });
  assert.equal(sent.outcome === "answered" && sent.status, 201);
  assert.deepEqual(calls[1], ["http.send", { session: "s1", service: "cart", method: "POST", path: "/orders", body: { cart: "c-17" } }]);
  await session.mount("badge", { outcome: "fail" });
  assert.deepEqual(calls[2], ["component.mount", { session: "s1", component: "badge", props: { outcome: "fail" } }]);
});
