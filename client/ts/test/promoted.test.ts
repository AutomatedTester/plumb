// A promoted test (session.promote, spec/agents.md) runs its body in a
// session of its own, ends the session whatever happens, and reports a
// tool error, including capability_denied, as a TODO, never as a pass or
// a fail of the app.
import { test } from "node:test";
import assert from "node:assert/strict";
import { runPromoted, PlumbError, PlumbFailure, PlumbToolError, type Caller, type Method, type Methods } from "../src/index.ts";

class Fake implements Caller {
  readonly calls: { method: Method; params: unknown }[] = [];
  readonly endFails: boolean;
  constructor(endFails = false) {
    this.endFails = endFails;
  }
  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    this.calls.push({ method, params });
    if (method === "session.end" && this.endFails) return Promise.reject(new PlumbToolError("daemon gone"));
    const result: unknown = method === "session.new" ? { session: "s1", run: "r1" } : {};
    return Promise.resolve(result as Methods[M]["result"]);
  }
}

function context() {
  const todos: string[] = [];
  return { todos, t: { todo: (why: string) => todos.push(why), diagnostic: () => {} } };
}

test("a promoted test runs in a session named after it and ends it", async () => {
  const caller = new Fake();
  const { t, todos } = context();
  let seen: string | undefined;
  await runPromoted(t, caller, "pays", { test: "@app::pays" }, async (session) => {
    seen = session.id;
    await session.open("http://localhost/");
  });
  assert.equal(seen, "s1");
  assert.deepEqual(
    caller.calls.map((c) => c.method),
    ["session.new", "app.open", "session.end"],
  );
  assert.deepEqual(caller.calls[0]?.params, { test: "@app::pays" });
  assert.deepEqual(todos, []);
});

test("a promoted browserless test starts a browserless session", async () => {
  const caller = new Fake();
  const { t } = context();
  await runPromoted(t, caller, "prices", { test: "@app::prices", client: "none" }, async () => {});
  assert.deepEqual(caller.calls[0]?.params, { test: "@app::prices", client: "none" });
});

test("an app failure fails the test, and the session still ends", async () => {
  const caller = new Fake();
  const { t } = context();
  await assert.rejects(
    runPromoted(t, caller, "pays", {}, async () => {
      throw new PlumbFailure("Pay is disabled");
    }),
    PlumbFailure,
  );
  assert.equal(caller.calls.at(-1)?.method, "session.end");
});

for (const [what, error] of [
  ["a tool error", new PlumbToolError("browser gone")],
  ["not_implemented", new PlumbError({ code: -32001, message: "clock.advance is not implemented", data: { kind: "not_implemented", candidates: [], next: [] } })],
  ["capability_denied", new PlumbError({ code: -32014, message: "needs pass_through", data: { kind: "capability_denied", candidates: [], choices: [{ value: "pass_through" }], next: [] } })],
] as const) {
  test(`${what} is a TODO, not a pass or a fail`, async () => {
    const caller = new Fake();
    const { t, todos } = context();
    await runPromoted(t, caller, "pays", {}, async () => {
      throw error;
    });
    assert.equal(todos.length, 1);
    assert.match(todos[0] ?? "", new RegExp(error.message));
    // How graph.gaps knows that Plumb failed the test, not the app.
    assert.match(todos[0] ?? "", /^(tool_error|not_implemented|not_idle|capability_denied): /);
    assert.equal(caller.calls.at(-1)?.method, "session.end");
  });
}

test("an app failure is not hidden by a session that then fails to end", async () => {
  const caller = new Fake(true);
  const { t, todos } = context();
  await assert.rejects(
    runPromoted(t, caller, "pays", {}, async () => {
      throw new PlumbFailure("Pay is disabled");
    }),
    PlumbFailure,
  );
  assert.deepEqual(todos, []);
});

test("a session that fails to end after a passing body is a TODO", async () => {
  const caller = new Fake(true);
  const { t, todos } = context();
  await runPromoted(t, caller, "pays", {}, async () => {});
  assert.equal(todos.length, 1);
  assert.match(todos[0] ?? "", /daemon gone/);
});

test("a promoted test's session records the inputs its test script runs on", async () => {
  const caller = new Fake();
  const { t } = context();
  const depHash = `sha256:${"a".repeat(64)}`;
  await runPromoted(t, caller, "pays", { test: "@app::pays", depHash }, async () => {});
  assert.deepEqual(caller.calls[0]?.params, { test: "@app::pays", dep_hash: depHash });
});
