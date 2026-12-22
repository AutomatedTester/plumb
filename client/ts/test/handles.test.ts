// A bounded reply leaves what it cut behind handles (spec/agents.md,
// "Bounded replies"); readAll follows them, and the handles each read
// leaves, until a list is whole.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readAll } from "../src/index.ts";
import { FakeDaemon } from "./fake.ts";

test("readAll reads each handle in order, and the handles its reads leave", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push(
    { value: [3, 4], bytes: 40, handles: ["h:s.e.1.4"] },
    { value: [5], bytes: 30, handles: [] },
    { value: [6], bytes: 30, handles: [] },
  );
  assert.deepEqual(await readAll<number>(daemon, ["h:s.e.1.2", "h:s.e.2.0"]), [3, 4, 5, 6]);
  assert.deepEqual(
    daemon.calls.map((c) => c.params),
    [{ handle: "h:s.e.1.2" }, { handle: "h:s.e.1.4" }, { handle: "h:s.e.2.0" }],
  );
});

test("readAll passes max_bytes on to every read", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push({ value: [1], bytes: 20, handles: [] });
  await readAll(daemon, ["h:s.e.1.0"], { maxBytes: 4096 });
  assert.deepEqual(daemon.calls[0]?.params, { handle: "h:s.e.1.0", max_bytes: 4096 });
});

test("a handle that reads back something other than a list is Plumb's failure", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push({ value: { id: "n1" }, bytes: 20, handles: [] });
  await assert.rejects(readAll(daemon, ["h:t.1.2.0.x"]), /not a list/);
});

test("no handles is no calls", async () => {
  const daemon = new FakeDaemon();
  assert.deepEqual(await readAll(daemon, []), []);
  assert.deepEqual(daemon.calls, []);
});
