// The timeline fixtures in testdata/timelines are what the live view shows in
// Plumb's own end-to-end tests, so they must be valid timelines: every run and
// event matches spec/timeline.schema.json, sequence numbers have no gaps, and
// every blob is stored under its own SHA-256.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormatsModule from "ajv-formats";

const root = join(import.meta.dirname, "../..");
const timelines = join(root, "testdata/timelines");
const read = (path: string): unknown => JSON.parse(readFileSync(path, "utf8"));

const addFormats = addFormatsModule as unknown as (ajv: Ajv2020) => void;
const ajv = new Ajv2020({ strict: false, allErrors: true });
addFormats(ajv);
ajv.addSchema(read(join(root, "spec/protocol.schema.json")) as object);
ajv.addSchema(read(join(root, "spec/timeline.schema.json")) as object);
ajv.addSchema(read(join(root, "spec/world.schema.json")) as object);
ajv.addSchema(read(join(root, "spec/services.schema.json")) as object);
const def = (schema: string, name: string) => {
  const fn = ajv.getSchema(`https://plumb.dev/spec/${schema}.schema.json#/$defs/${name}`);
  assert.ok(fn, `no definition ${schema}#${name}`);
  return fn;
};
const validRun = def("timeline", "Run");
const validEvent = def("timeline", "Event");
const validNode = def("protocol", "Node");
const validDiff = def("protocol", "TreeDiff");
const validSnapshotState = def("protocol", "SnapshotState");
const validDivergence = def("protocol", "DivergeResult");

interface Index {
  runs: string[];
}

test("the index lists at least three runs, each with a directory", () => {
  const index = read(join(timelines, "index.json")) as Index;
  assert.ok(index.runs.length >= 3);
  const dirs = readdirSync(timelines, { withFileTypes: true })
    .filter((d) => d.isDirectory() && d.name !== "blobs")
    .map((d) => d.name)
    .sort();
  assert.deepEqual([...index.runs].sort(), dirs);
});

test("the fixtures include a run in a gated world on a virtual clock", () => {
  const events = readFileSync(join(timelines, "runs-gated", "events.jsonl"), "utf8");
  assert.match(events, /"kind":"start","mode":"virtual"/);
  assert.match(events, /"answered_by":\{"kind":"tape"/);
  assert.match(events, /"phase":"refused"/);
});

test("the fixtures include a run whose services, queries and spans share an action's trace", () => {
  const events = readFileSync(join(timelines, "discount-fail", "events.jsonl"), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l) as { stream: string; origin: { process: string; trace_id?: string } });
  const processes = new Set(events.map((e) => e.origin.process));
  assert.deepEqual([...processes].sort(), ["browser", "plumb", "service:cart", "service:pricing"]);
  const traces = new Set(events.filter((e) => e.stream === "service" || e.stream === "span").map((e) => e.origin.trace_id));
  assert.equal(traces.size, 1);
});

test("the fixtures cover every outcome a run can have", () => {
  const index = read(join(timelines, "index.json")) as Index;
  const outcomes = new Set(index.runs.map((id) => (read(join(timelines, id, "run.json")) as { outcome: string }).outcome));
  assert.deepEqual([...outcomes].sort(), ["fail", "pass", "running", "tool_error"]);
});

const index = read(join(timelines, "index.json")) as Index;
for (const id of index.runs) {
  test(`run ${id} is a valid timeline`, () => {
    const run = read(join(timelines, id, "run.json")) as { id: string; nondeterminism: string[] };
    assert.ok(validRun(run), JSON.stringify(validRun.errors));
    assert.equal(run.id, id);
    const lines = readFileSync(join(timelines, id, "events.jsonl"), "utf8").split("\n").filter(Boolean);
    if (lines.some((line) => line.includes('"kind":"start","mode":"real"'))) {
      assert.ok(run.nondeterminism.includes("wall-clock"), "a run on the wall clock declares it");
    }
    let lastT = 0;
    lines.forEach((line, seq) => {
      const event = JSON.parse(line) as { seq: number; t: number; run: string; stream: string; body: Record<string, unknown> };
      assert.ok(validEvent(event), `${id}#${seq}: ${JSON.stringify(validEvent.errors)}`);
      assert.equal(event.seq, seq, `${id}: sequence numbers start at 0 with no gaps`);
      assert.equal(event.run, id);
      assert.ok(event.t >= lastT, `${id}#${seq}: time runs forward`);
      lastT = event.t;
      if (event.stream === "tree") {
        if ("root" in event.body) assert.ok(validNode(event.body["root"]), `${id}#${seq}: ${JSON.stringify(validNode.errors)}`);
        else assert.ok(validDiff(event.body["diff"]), `${id}#${seq}: ${JSON.stringify(validDiff.errors)}`);
      }
      if (event.stream === "action" && event.body["event"] === "snapshot.restored") {
        const hex = String(event.body["state"]).slice("sha256:".length);
        const path = join(timelines, "blobs", hex);
        assert.ok(existsSync(path), `${id}#${seq}: the snapshot's state ${hex} is stored`);
        assert.equal(readFileSync(path).length, event.body["bytes"], `${id}#${seq}: bytes is the state blob's size`);
        assert.ok(validSnapshotState(read(path)), `${id}#${seq}: ${JSON.stringify(validSnapshotState.errors)}`);
      }
      if (typeof event.body["blob"] === "string") {
        const hex = event.body["blob"].slice("sha256:".length);
        assert.ok(existsSync(join(timelines, "blobs", hex)), `${id}#${seq}: blob ${hex} is stored`);
      }
    });
  });
}

test("a run's diverge.json is a valid divergence whose events and frames are the runs' own", () => {
  const found = index.runs.filter((id) => existsSync(join(timelines, id, "diverge.json")));
  assert.ok(found.length >= 1, "at least one run records its first divergence");
  const eventOf = (run: string, seq: number): unknown => JSON.parse(readFileSync(join(timelines, run, "events.jsonl"), "utf8").split("\n")[seq]!);
  for (const id of found) {
    const result = read(join(timelines, id, "diverge.json")) as {
      run: string;
      baseline: string;
      first?: { event?: { seq: number }; counterpart?: { seq: number }; frames: Record<string, { run: string; seq: number; blob: string }> };
    };
    assert.ok(validDivergence(result), `${id}: ${JSON.stringify(validDivergence.errors)}`);
    assert.equal(result.run, id);
    assert.ok(index.runs.includes(result.baseline), `${id}: its baseline ${result.baseline} is a fixture run`);
    const first = result.first;
    if (!first) continue;
    if (first.event) assert.deepEqual(first.event, eventOf(id, first.event.seq));
    if (first.counterpart) assert.deepEqual(first.counterpart, eventOf(result.baseline, first.counterpart.seq));
    for (const frame of Object.values(first.frames)) {
      assert.deepEqual((eventOf(frame.run, frame.seq) as { body: { blob: string } }).body.blob, frame.blob);
    }
  }
});

/** The first divergence as spec/diverge.md defines it, walked here so the
 * fixtures say what timeline.diverge would. A wall-clock run's clock
 * start leaves out `wall`, as plumb-diverge does, or two such runs would
 * always differ at their first event. */
function firstDivergence(run: Ev[], baseline: Ev[]): { aligned: number; kind?: string; seq?: number } {
  const takesPart = (e: Ev) => e.stream !== "frame" && e.body["periodic"] !== true && !(e.stream === "clock" && e.body["kind"] === "escaped");
  const comparable = (e: Ev): unknown => {
    const body = { ...e.body };
    if (e.stream === "network") for (const k of ["request", "duration_ms", "from_cache"]) delete body[k];
    if (e.stream === "clock" && body["kind"] === "start" && body["mode"] === "real") delete body["wall"];
    return [e.stream, body];
  };
  const a = run.filter(takesPart);
  const b = baseline.filter(takesPart);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    const x = a[i];
    const y = b[i];
    if (!x) return { aligned: i, kind: "missing" };
    if (!y) return { aligned: i, kind: "extra", seq: x.seq };
    if (JSON.stringify(comparable(x)) !== JSON.stringify(comparable(y))) return { aligned: i, kind: "changed", seq: x.seq };
  }
  return { aligned: a.length };
}

interface Ev {
  seq: number;
  stream: string;
  body: Record<string, unknown>;
}

/** A difference in a run with services is followed across processes, which
 * only plumb-diverge does: their diverge.json is its output, not checked
 * against the plain walk below. */
const hasServices = (run: string): boolean => eventsOf(run).some((e) => e.stream === "service");

const eventsOf = (run: string): Ev[] =>
  readFileSync(join(timelines, run, "events.jsonl"), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l) as Ev);

test("each diverge.json says what the divergence contract gives for its two runs", () => {
  for (const id of index.runs.filter((r) => existsSync(join(timelines, r, "diverge.json")) && !hasServices(r))) {
    const result = read(join(timelines, id, "diverge.json")) as { baseline: string; outcome: string; aligned: number; first?: { kind: string; event?: { seq: number } } };
    const want = firstDivergence(eventsOf(id), eventsOf(result.baseline));
    assert.deepEqual(
      { outcome: result.outcome, aligned: result.aligned, kind: result.first?.kind, seq: result.first?.event?.seq },
      { outcome: want.kind ? "diverged" : "same", aligned: want.aligned, kind: want.kind, seq: want.seq },
      id,
    );
  }
});

test("every blob is stored under its own SHA-256", () => {
  for (const name of readdirSync(join(timelines, "blobs"))) {
    const digest = createHash("sha256").update(readFileSync(join(timelines, "blobs", name))).digest("hex");
    assert.equal(name, digest);
  }
});
