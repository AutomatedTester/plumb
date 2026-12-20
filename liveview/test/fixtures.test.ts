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
    assert.ok(run.nondeterminism.includes("wall-clock"), "phase 1 runs declare the wall clock");

    const lines = readFileSync(join(timelines, id, "events.jsonl"), "utf8").split("\n").filter(Boolean);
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

test("every blob is stored under its own SHA-256", () => {
  for (const name of readdirSync(join(timelines, "blobs"))) {
    const digest = createHash("sha256").update(readFileSync(join(timelines, "blobs", name))).digest("hex");
    assert.equal(name, digest);
  }
});
