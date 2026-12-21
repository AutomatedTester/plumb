// The scripted agent client closes one unexercised finding of graph.gaps
// end to end, the way an agent would (spec/agents.md): it follows the
// finding's next call into a session, drives the app with a script,
// promotes the session to a test, runs the tests and asks for the gaps
// again. Every call is checked against the protocol schema.
import { test } from "node:test";
import assert from "node:assert/strict";
import { closeFinding, PlumbFailure, type GapFinding, type Session } from "../src/index.ts";
import { FakeDaemon } from "./fake.ts";

const elsewhere: GapFinding = {
  id: "g-1",
  target: "@x/app",
  line: "the Help link on /checkout is never followed",
  next: [{ method: "session.fork", params: { run: "r0", seq: 4 } }],
};
const payByCard: GapFinding = {
  id: "g-2",
  target: "@x/app",
  line: "the new Pay by card button on /checkout is never pressed",
  next: [{ method: "session.fork", params: { run: "r0", seq: 9 }, why: "from the nearest snapshot" }],
};
const actPass = { outcome: "pass", received_by: "n2", diff: { from_version: 1, to_version: 2, ops: [] } };
const promoted = { path: "app/promoted/pays-by-card.test.ts", test: "@x/app::pays by card", run: "r1", code: "// code\n" };

const script = {
  base: "trunk",
  pick: (f: GapFinding) => f.line.includes("Pay by card"),
  name: () => "pays by card",
  exercise: async (session: Session) => {
    await session.app.button("Pay by card").tap();
  },
};

/** The daemon's answers up to and including session.end. */
function upToEnd(daemon: FakeDaemon) {
  daemon.answers.push(
    { base: "abc123", unexercised: [elsewhere], bytes: 300, handles: ["h:s.e.1.1"] },
    { value: [payByCard], bytes: 200, handles: [] },
    { session: "s1", run: "r1", from: { run: "r0", seq: 9 }, replayed: 2, capabilities: ["promote", "fork"] },
    actPass,
    promoted,
    {},
  );
}

test("a finding is closed: forked, exercised, promoted, run and gone from the gaps", async () => {
  const daemon = new FakeDaemon();
  upToEnd(daemon);
  daemon.answers.push(
    { outcome: "pass", run: "r2", items: [{ name: "@x/app::pays by card", outcome: "pass" }] },
    { base: "abc123", unexercised: [elsewhere], bytes: 200, handles: [] },
  );
  const closed = await closeFinding(daemon, script);
  assert.equal(closed.finding.id, "g-2");
  assert.deepEqual(closed.from, { run: "r0", seq: 9 });
  assert.deepEqual(closed.promoted, promoted);
  assert.deepEqual(closed.test, { name: "@x/app::pays by card", outcome: "pass" });
  assert.equal(closed.closed, true);
  assert.deepEqual(
    daemon.calls.map((c) => [c.method, c.params]),
    [
      ["graph.gaps", { base: "trunk", lists: ["unexercised"] }],
      ["handle.read", { handle: "h:s.e.1.1" }],
      ["session.fork", { run: "r0", seq: 9 }],
      ["act.perform", { session: "s1", locator: { role: "button", name: "Pay by card" }, intent: "tap" }],
      ["session.promote", { session: "s1", name: "pays by card", language: "typescript" }],
      ["session.end", { session: "s1" }],
      ["test.run", { selection: "affected" }],
      // The same base the first answer resolved to, so the gaps compare.
      ["graph.gaps", { base: "abc123", lists: ["unexercised"] }],
    ],
  );
});

test("a finding still listed after its test ran is not closed", async () => {
  const daemon = new FakeDaemon();
  upToEnd(daemon);
  daemon.answers.push(
    { outcome: "pass", run: "r2", items: [{ name: "@x/app::pays by card", outcome: "pass" }] },
    { base: "abc123", unexercised: [elsewhere, payByCard], bytes: 400, handles: [] },
  );
  const closed = await closeFinding(daemon, script);
  assert.equal(closed.closed, false);
});

test("a promoted test that fails, or is not run, does not close its finding", async () => {
  for (const items of [[{ name: "@x/app::pays by card", outcome: "fail" }], []]) {
    const daemon = new FakeDaemon();
    upToEnd(daemon);
    daemon.answers.push(
      { outcome: "fail", run: "r2", items },
      { base: "abc123", unexercised: [elsewhere], bytes: 200, handles: [] },
    );
    const closed = await closeFinding(daemon, script);
    assert.equal(closed.closed, false, JSON.stringify(items));
    assert.deepEqual(closed.test, items[0]);
  }
});

test("when the script fails the session still ends, and nothing is promoted", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push(
    { base: "abc123", unexercised: [payByCard], bytes: 200, handles: [] },
    { session: "s1", run: "r1", from: { run: "r0", seq: 9 }, replayed: 2, capabilities: ["promote"] },
    {},
  );
  await assert.rejects(
    closeFinding(daemon, {
      ...script,
      exercise: async () => {
        throw new PlumbFailure("Pay by card is disabled");
      },
    }),
    PlumbFailure,
  );
  assert.deepEqual(
    daemon.calls.map((c) => c.method),
    ["graph.gaps", "session.fork", "session.end"],
  );
});

test("a finding with no session call starts a session for the script's test", async () => {
  const daemon = new FakeDaemon();
  const bare: GapFinding = { ...payByCard, next: [] };
  daemon.answers.push(
    { base: "abc123", unexercised: [bare], bytes: 200, handles: [] },
    { session: "s1", run: "r1" },
    actPass,
    promoted,
    {},
    { outcome: "pass", run: "r2", items: [{ name: "@x/app::pays by card", outcome: "pass" }] },
    { base: "abc123", unexercised: [], bytes: 100, handles: [] },
  );
  const closed = await closeFinding(daemon, { ...script, test: "@x/app::checkout" });
  assert.equal(closed.closed, true);
  assert.equal(closed.from, undefined);
  assert.deepEqual(daemon.calls[1], { method: "session.new", params: { test: "@x/app::checkout" } });
});

test("no finding to close is said plainly, with no session started", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push({ base: "abc123", unexercised: [elsewhere], bytes: 200, handles: [] });
  await assert.rejects(closeFinding(daemon, script), /no unexercised finding/);
  assert.deepEqual(daemon.calls.map((c) => c.method), ["graph.gaps"]);
});
