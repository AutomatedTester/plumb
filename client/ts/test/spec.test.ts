// The spec's examples must also hold under an independent JSON Schema
// implementation, and the TypeScript protocol constants must match the spec.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormatsModule from "ajv-formats";
import { BUSY_REASONS, METHODS, PROBE_CHANNEL, PROBE_GLOBAL, request } from "../src/index.ts";
import type { ProbeCommand, ProbeHitTest, ProbeHook, ProbeMessage, ProbeSnapshot } from "../src/index.ts";

const spec = join(import.meta.dirname, "../../../spec");
const read = (path: string): unknown => JSON.parse(readFileSync(path, "utf8"));

const addFormats = addFormatsModule as unknown as (ajv: Ajv2020) => void;
const ajv = new Ajv2020({ strict: false, allErrors: true });
addFormats(ajv);
ajv.addSchema(read(join(spec, "protocol.schema.json")) as object);
ajv.addSchema(read(join(spec, "timeline.schema.json")) as object);

function validate(schema: string, def: string, value: unknown): boolean {
  const fn = ajv.getSchema(`https://plumb.dev/spec/${schema}.schema.json#/$defs/${def}`);
  assert.ok(fn, `no definition ${schema}#${def}`);
  return fn(value) as boolean;
}

for (const schema of ["protocol", "timeline"]) {
  for (const file of readdirSync(join(spec, "examples", schema))) {
    test(`${schema}/${file} is valid`, () => {
      const def = file.split(".")[0]!;
      assert.ok(validate(schema, def, read(join(spec, "examples", schema, file))));
    });
  }
}

for (const file of readdirSync(join(spec, "examples", "invalid"))) {
  test(`invalid/${file} is rejected`, () => {
    const [schema, def] = file.split(".") as [string, string];
    assert.equal(validate(schema, def, read(join(spec, "examples", "invalid", file))), false);
  });
}

test("METHODS matches the schema's Method enum in order", () => {
  const schema = read(join(spec, "protocol.schema.json")) as { $defs: { Method: { enum: string[] } } };
  assert.deepEqual([...METHODS], schema.$defs.Method.enum);
});

test("request() builds schema-valid requests", () => {
  const msg = request(3, "act.perform", {
    session: "s1",
    intent: "tap",
    locator: { role: "button", name: "Pay", within: { role: "dialog", name: "Payment" } },
  });
  assert.ok(validate("protocol", "Request", msg));
  assert.ok(validate("protocol", "ActPerformParams", msg.params));
});

test("the probe channel and global match the schema", () => {
  const schema = read(join(spec, "protocol.schema.json")) as {
    $defs: { ProbeChannel: { const: string }; ProbeGlobal: { const: string }; ProbeBusyReason: { enum: string[] } };
  };
  assert.equal(PROBE_CHANNEL, schema.$defs.ProbeChannel.const);
  assert.equal(PROBE_GLOBAL, schema.$defs.ProbeGlobal.const);
  assert.deepEqual([...BUSY_REASONS], schema.$defs.ProbeBusyReason.enum);
});

test("the probe types describe schema-valid messages, commands and replies", () => {
  const messages: ProbeMessage[] = [
    { type: "idle", version: 3 },
    { type: "busy", reasons: ["fetch /api"] },
    { type: "log", level: "warn", text: "slow" },
    { type: "version", version: 4 },
    { type: "tree.diff", diff: { from_version: 3, to_version: 4, ops: [{ op: "remove", id: "n2" }] } },
  ];
  for (const m of messages) assert.ok(validate("protocol", "ProbeMessage", m), JSON.stringify(m));
  const commands: ProbeCommand[] = [
    { type: "snapshot" },
    { type: "hitTest", x: 1, y: 2 },
    { type: "register", work: "upload", periodic: false },
  ];
  for (const c of commands) assert.ok(validate("protocol", "ProbeCommand", c), JSON.stringify(c));
  const snapshot: ProbeSnapshot = {
    version: 1,
    root: { id: "n1", role: "document", name: "", states: [], actions: [], bounds: { x: 0, y: 0, width: 1, height: 1 }, children: [] },
  };
  assert.ok(validate("protocol", "ProbeSnapshot", snapshot));
  const hits: ProbeHitTest[] = ["n1", null];
  for (const h of hits) assert.ok(validate("protocol", "ProbeHitTest", h));
});

test("ProbeHook types each handler by its command and reply", () => {
  // A compile-time check: a handler gets its own command type and must
  // answer with its reply type. The real dispatcher lives in the probes.
  const hook: ProbeHook = {
    version: 1,
    handlers: { hitTest: (c) => (c.x > 0 ? "n1" : null), register: () => null },
    call: () => null,
  };
  // @ts-expect-error snapshot must answer with a ProbeSnapshot
  hook.handlers.snapshot = () => "n1";
  assert.equal(hook.handlers.hitTest?.({ type: "hitTest", x: 1, y: 1 }), "n1");
});
