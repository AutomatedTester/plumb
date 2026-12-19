// The live view is Plumb's own app under test, so every control must be
// findable by role and name. These tests render the view for every fixture
// and look at it the way Plumb will: through its semantic outline.
import { test } from "node:test";
import assert from "node:assert/strict";
import { find, outline, type AxNode } from "../src/outline.ts";
import type { Locator } from "../src/outline.ts";
import { formatHash, initial, loaded, parseHash, render, update, type State } from "../src/view.ts";
import { fixture, fixtureIds } from "./helpers.ts";

const blobUrl = (hash: string) => `timelines/blobs/${hash.slice(7)}`;

function withRuns(): State {
  return { ...initial(), runs: fixtureIds().map((id) => fixture(id).run) };
}

function open(id: string, seq?: number): State {
  const { run, events } = fixture(id);
  let state = loaded(withRuns(), run, events);
  if (seq !== undefined) state = update(state, { type: "event", seq });
  return state;
}

function one(ax: AxNode, locator: Locator): AxNode {
  const found = find(ax, locator);
  assert.equal(found.length, 1, `expected one ${JSON.stringify(locator)}, found ${found.length}`);
  return found[0]!;
}

const view = (state: State): AxNode => outline(render(state, blobUrl));

test("before any run is chosen the view says what to do", () => {
  const ax = view(withRuns());
  one(ax, { role: "heading", name: "Plumb live view" });
  one(ax, { role: "navigation", name: "Runs" });
  for (const id of fixtureIds()) one(ax, { role: "button", name: id, within: { role: "navigation", name: "Runs" } });
  one(ax, { role: "note", name: "Choose a run to see its timeline." });
  assert.equal(find(ax, { role: "table", name: "Events" }).length, 0);
});

test("a load error is shown as an alert", () => {
  const ax = view({ ...initial(), error: "Could not load runs: 404" });
  one(ax, { role: "alert", name: "Could not load runs: 404" });
});

test("loading a run selects it, shows its outcome and selects its last event", () => {
  const state = open("checkout-fail");
  assert.equal(state.seq, 16);
  const ax = view(state);
  assert.deepEqual(one(ax, { role: "button", name: "checkout-fail" }).states, ["current"]);
  assert.deepEqual(one(ax, { role: "button", name: "checkout-pass" }).states, []);
  one(ax, { role: "heading", name: "Run checkout-fail" });
  // Each run's outcome is part of its description, not hidden from assistive tech.
  const badge = one(ax, { role: "button", name: "checkout-fail" }).el!;
  assert.equal(badge.attrs["aria-describedby"], "run-outcome-checkout-fail");
  one(ax, { role: "status", name: "Outcome: fail" });
  one(ax, { role: "listitem", name: "live:checkout-app", within: { role: "list", name: "Declared nondeterminism" } });
  one(ax, { role: "region", name: "Event 16" });
});

for (const id of fixtureIds()) {
  test(`the live view renders every event of ${id}`, () => {
    const { events } = fixture(id);
    for (const event of events) {
      const ax = view(open(id, event.seq));
      one(ax, { role: "button", name: `Event ${event.seq}`, within: { role: "table", name: "Events" } });
      const detail = one(ax, { role: "region", name: `Event ${event.seq}` });
      one(detail, { role: "heading", name: `Event ${event.seq}` });
      assert.equal(find(detail, { role: "list", name: "Semantic tree" }).length + find(detail, { role: "note", name: "No tree recorded yet." }).length, 1);
      assert.equal(find(detail, { role: "img" }).length + find(detail, { role: "note", name: "No frame recorded yet." }).length, 1);
    }
  });
}

test("the tree at an event shows each node by role and name", () => {
  const ax = view(open("checkout-pass", 8));
  const tree = one(ax, { role: "list", name: "Semantic tree" });
  one(tree, { role: "listitem", name: 'button "Pay"', within: { role: "listitem", name: 'dialog "Payment"' } });
  one(ax, { role: "heading", name: "Semantic tree (version 2)" });
});

test("tree nodes show their value", () => {
  const ax = view(open("checkout-pass", 10));
  one(ax, { role: "listitem", name: 'textbox "Card number" = "4242 4242 4242 4242"' });
});

test("the frame at an event names the event it was recorded at", () => {
  const ax = view(open("checkout-pass", 7));
  one(ax, { role: "img", name: "Frame from event 4" });
  const node = find(outline(render(open("checkout-pass", 7), blobUrl)), { role: "img" });
  assert.equal(node.length, 1);
});

test("the network log lists every exchange with its status", () => {
  const ax = view(open("checkout-fail"));
  const log = one(ax, { role: "table", name: "Network log" });
  assert.equal(find(log, { role: "row" }).length, 4); // header and three exchanges
  // Chromium does not name rows from their content, so each row says what it is.
  one(log, { role: "row", name: "Event 12 POST /api/pay 502 31 ms" });
  one(log, { role: "cell", name: "502", within: { role: "row", name: "Event 12 POST /api/pay 502 31 ms" } });
});

test("a run with no network exchanges says so", () => {
  const { run, events } = fixture("checkout-pass");
  const ax = view(loaded(withRuns(), run, events.filter((e) => e.stream !== "network").map((e, seq) => ({ ...e, seq }))));
  one(ax, { role: "note", name: "No network exchanges recorded." });
});

test("stream checkboxes hide and show events", () => {
  let state = open("checkout-pass");
  let ax = view(state);
  assert.deepEqual(one(ax, { role: "checkbox", name: "network", within: { role: "group", name: "Streams" } }).states, ["checked"]);
  assert.equal(find(ax, { role: "button", name: "Event 2" }).length, 1);

  state = update(state, { type: "stream", stream: "network" });
  ax = view(state);
  assert.deepEqual(one(ax, { role: "checkbox", name: "network" }).states, []);
  assert.equal(find(ax, { role: "button", name: "Event 2", within: { role: "table", name: "Events" } }).length, 0);
  assert.equal(find(ax, { role: "button", name: "Event 3", within: { role: "table", name: "Events" } }).length, 1);

  state = update(state, { type: "stream", stream: "network" });
  assert.equal(find(view(state), { role: "button", name: "Event 2" }).length, 1);
});

test("selecting an event moves the detail to it and marks it current", () => {
  const ax = view(open("checkout-pass", 5));
  assert.deepEqual(one(ax, { role: "button", name: "Event 5" }).states, ["current"]);
  assert.deepEqual(one(ax, { role: "button", name: "Event 6" }).states, []);
  one(ax, { role: "region", name: "Event 5" });
});

test("an event that does not exist is ignored", () => {
  const state = open("checkout-pass");
  assert.equal(update(state, { type: "event", seq: 999 }).seq, state.seq);
});

test("a tool_error run says it is neither a pass nor a fail", () => {
  const ax = view(open("login-tool-error"));
  one(ax, { role: "status", name: "Outcome: tool_error" });
  one(ax, { role: "note", name: "Plumb itself failed during this run: this is neither a pass nor a fail." });
});

test("the location hash round-trips the selected run and event", () => {
  assert.equal(formatHash(open("checkout-fail", 3)), "#run=checkout-fail&event=3");
  assert.equal(formatHash(withRuns()), "");
  assert.deepEqual(parseHash("#run=checkout-fail&event=3"), { run: "checkout-fail", event: 3 });
  assert.deepEqual(parseHash("#run=a%20b"), { run: "a b" });
  assert.deepEqual(parseHash(""), {});
  assert.deepEqual(parseHash("#event=x"), {});
});

test("a tree event whose body is a blob reference does not break the view", () => {
  const { run, events } = fixture("checkout-pass");
  const odd = [...events, { seq: events.length, t: events.at(-1)!.t + 1, stream: "tree" as const, run: run.id, body: { blob: "sha256:" + "0".repeat(64) } }];
  const ax = view(loaded(withRuns(), run, odd));
  one(ax, { role: "region", name: `Event ${events.length}` });
  one(ax, { role: "heading", name: "Semantic tree (version 4)" });
});

test("node ids with spaces still give valid description ids", () => {
  const { run, events } = fixture("search-running");
  const renamed = events.map((e) => (e.seq === 3 ? { ...e, body: JSON.parse(JSON.stringify(e.body).replaceAll('"n1"', '"n 1"')) } : e));
  const ax = view(loaded(withRuns(), run, renamed));
  const item = one(ax, { role: "listitem", name: 'searchbox "Search parts" = "valve"' }).el!;
  assert.doesNotMatch(String(item.attrs["aria-describedby"]), /\s/);
});
