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

test("every blob is stored under its own SHA-256", () => {
  for (const name of readdirSync(join(timelines, "blobs"))) {
    const digest = createHash("sha256").update(readFileSync(join(timelines, "blobs", name))).digest("hex");
    assert.equal(name, digest);
  }
});
