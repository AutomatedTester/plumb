import { test } from "node:test";
import assert from "node:assert/strict";
import { applyDiff, frameAt, formatTime, parseEvents, summary, treeAt, type SemanticNode } from "../src/model.ts";
import { fixture } from "./helpers.ts";

const names = (node: SemanticNode): string[] => [`${node.role} ${node.name}`, ...node.children.flatMap(names)];

test("parseEvents reads JSON lines and skips blank lines", () => {
  const events = parseEvents('{"seq":0,"t":0,"stream":"clock","run":"r","body":{}}\n\n');
  assert.equal(events.length, 1);
  assert.equal(events[0]?.stream, "clock");
});

test("treeAt is undefined before the first tree event", () => {
  const { events } = fixture("checkout-pass");
  assert.equal(treeAt(events, 2), undefined);
});

test("treeAt replays the snapshot and every diff up to the event", () => {
  const { events } = fixture("checkout-pass");
  const atDialog = treeAt(events, 8);
  assert.equal(atDialog?.version, 2);
  assert.ok(names(atDialog!.root).includes("button Pay"));

  const typed = treeAt(events, 10);
  const field = typed!.root.children[3]!.children[0]!;
  assert.equal(field.value, "4242 4242 4242 4242");

  const end = treeAt(events, events.length - 1);
  assert.equal(end?.version, 4);
  assert.ok(names(end!.root).includes("heading Order confirmed"));
  assert.ok(!names(end!.root).includes("dialog Payment"));
});

test("treeAt does not change the events it replays", () => {
  const { events } = fixture("checkout-pass");
  const before = JSON.stringify(events);
  treeAt(events, events.length - 1);
  assert.equal(JSON.stringify(events), before);
});

test("applyDiff refuses a diff from another version", () => {
  const { events } = fixture("checkout-pass");
  const tree = treeAt(events, 3)!;
  assert.throws(() => applyDiff(tree, { from_version: 7, to_version: 8, ops: [] }), /version 1.*from version 7/);
});

test("applyDiff refuses ops on nodes that do not exist", () => {
  const { events } = fixture("checkout-pass");
  const tree = treeAt(events, 3)!;
  assert.throws(() => applyDiff(tree, { from_version: 1, to_version: 2, ops: [{ op: "remove", id: "nope" }] }), /nope/);
});

test("frameAt finds the latest frame at or before the event", () => {
  const { events } = fixture("checkout-pass");
  assert.equal(frameAt(events, 3), undefined);
  assert.equal(frameAt(events, 4)?.seq, 4);
  assert.equal(frameAt(events, 7)?.seq, 4);
  assert.equal(frameAt(events, 8)?.seq, 8);
});

test("summary describes each stream in one line", () => {
  const { events } = fixture("checkout-fail");
  const lines = events.map(summary);
  assert.equal(lines[0], "wall-clock");
  assert.equal(lines[1], "open http://127.0.0.1:4100/checkout: pass");
  assert.equal(lines[2], "GET http://127.0.0.1:4100/checkout 200 (38 ms)");
  assert.equal(lines[3], "snapshot, version 1");
  assert.equal(lines[4], "frame image/svg+xml");
  assert.equal(lines[5], 'tap button "Checkout": pass');
  assert.equal(lines[7], "diff to version 2: 1 add");
  assert.equal(lines[9], 'type "4242 4242 4242 4242" into textbox "Card number" in dialog "Payment": pass');
  assert.equal(lines[13], "error from page: payment gateway unavailable");
  assert.equal(lines[16], 'assert heading "Order confirmed" visible: fail: no heading "Order confirmed" in tree version 4');
});

test("formatTime shows milliseconds since the run started", () => {
  assert.equal(formatTime(0), "0.0 ms");
  assert.equal(formatTime(1_500_000), "1.5 ms");
  assert.equal(formatTime(1_234_000_000), "1234.0 ms");
});

test("a root op replaces the whole tree, as a navigation does, even when the version starts again", () => {
  const { events } = fixture("checkout-pass");
  const tree = treeAt(events, events.length - 1)!;
  const page: SemanticNode = {
    id: "n0",
    role: "document",
    name: "Receipt",
    states: [],
    actions: [],
    bounds: { x: 0, y: 0, width: 800, height: 600 },
    children: [],
  };
  const next = applyDiff(tree, { from_version: tree.version, to_version: 1, ops: [{ op: "root", node: page }] });
  assert.equal(next.version, 1);
  assert.deepEqual(names(next.root), ["document Receipt"]);
  assert.ok(names(tree.root).includes("heading Order confirmed"), "the input tree is unchanged");
});

test("summary describes the phase 2 clock events", () => {
  const clock = (body: Record<string, unknown>) => summary({ seq: 0, t: 0, stream: "clock", run: "r", body });
  assert.equal(clock({ kind: "start", mode: "real", wall: "2026-12-20T15:00:00Z" }), "wall-clock");
  assert.equal(
    clock({ kind: "start", mode: "virtual", wall: "2026-01-01T09:00:00Z", seed: 7 }),
    "virtual clock from 2026-01-01T09:00:00Z, seed 7",
  );
  assert.equal(clock({ kind: "advance", from: 0, to: 30_000_000_000, reason: "duration", fired: 2 }), "advance 30000 ms, 2 timers fired");
  assert.equal(clock({ kind: "escaped", api: "Worker setTimeout" }), "escaped the clock: Worker setTimeout");
});
