// A fake daemon for the client's tests: it checks every call's params
// against the protocol schema, records the call and answers from a script.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormatsModule from "ajv-formats";
import type { Caller, Method, Methods } from "../src/index.ts";

const spec = join(import.meta.dirname, "../../../spec");
const read = (path: string): unknown => JSON.parse(readFileSync(path, "utf8"));
const addFormats = addFormatsModule as unknown as (ajv: Ajv2020) => void;
const ajv = new Ajv2020({ strict: false, allErrors: true });
addFormats(ajv);
ajv.addSchema(read(join(spec, "protocol.schema.json")) as object);
ajv.addSchema(read(join(spec, "timeline.schema.json")) as object);
ajv.addSchema(read(join(spec, "world.schema.json")) as object);
ajv.addSchema(read(join(spec, "services.schema.json")) as object);

const paramsDef: Record<Method, string> = {
  "session.new": "SessionNewParams",
  "session.end": "SessionRef",
  "app.open": "AppOpenParams",
  "act.perform": "ActPerformParams",
  "tree.get": "TreeGetParams",
  "assert.state": "AssertStateParams",
  "assert.history": "AssertHistoryParams",
  "timeline.query": "TimelineQueryParams",
  "build.run": "BuildRunParams",
  "test.run": "TestRunParams",
  "clock.advance": "ClockAdvanceParams",
  "clock.now": "SessionRef",
  "snapshot.save": "SnapshotSaveParams",
  "snapshot.restore": "SnapshotRestoreParams",
  "timeline.diverge": "DivergeParams",
  "contract.check": "ContractCheckParams",
  "handle.read": "HandleReadParams",
  "session.fork": "SessionForkParams",
  "session.promote": "SessionPromoteParams",
  "graph.gaps": "GraphGapsParams",
  "app.lifecycle": "AppLifecycleParams",
};

interface Call {
  method: Method;
  params: unknown;
}

/** A fake daemon that records each call, checks it against the schema and
 * answers from a script. */
export class FakeDaemon implements Caller {
  readonly calls: Call[] = [];
  readonly answers: unknown[] = [];

  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    const validate = ajv.getSchema(`https://plumb.dev/spec/protocol.schema.json#/$defs/${paramsDef[method]}`);
    assert.ok(validate, `no params definition for ${method}`);
    assert.ok(validate(params), `${method} params: ${JSON.stringify(validate.errors)}`);
    this.calls.push({ method, params });
    const answer = this.answers.shift();
    if (answer instanceof Error) return Promise.reject(answer);
    return Promise.resolve(answer as Methods[M]["result"]);
  }
}

