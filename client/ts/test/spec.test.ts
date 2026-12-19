// The spec's examples must also hold under an independent JSON Schema
// implementation, and the TypeScript protocol constants must match the spec.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormatsModule from "ajv-formats";
import { METHODS, request } from "../src/index.ts";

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
