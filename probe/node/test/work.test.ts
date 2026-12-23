// The service's pending work and its trace context.

import { test } from "node:test";
import assert from "node:assert/strict";
import { parseTraceparent } from "../src/http.ts";
import { Work } from "../src/work.ts";

test("work ends once, and the tracker says when it changed", () => {
  let changes = 0;
  const work = new Work(new Set(), () => changes++);
  const end = work.add({ kind: "request", id: "GET /" });
  assert.deepEqual(work.items(), [{ kind: "request", id: "GET /" }]);
  assert.equal(work.idle(), false);
  end();
  end();
  assert.deepEqual(work.items(), []);
  assert.equal(changes, 2);
});

test("declared work named as periodic is periodic, and does not keep the service busy", () => {
  const work = new Work(new Set(["sweep"]), () => {});
  work.declare("sweep");
  assert.deepEqual(work.items(), [{ kind: "other", id: "sweep", periodic: true }]);
  assert.equal(work.idle(), true);
  work.declare("email", "order 7");
  assert.equal(work.idle(), false);
  assert.deepEqual(work.items()[1], { kind: "other", id: "email", detail: "order 7" });
  assert.throws(() => work.declare(""), TypeError);
});

test("traceparent is read as W3C Trace Context reads it", () => {
  const header = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01";
  assert.deepEqual(parseTraceparent(header), {
    header,
    trace_id: "a21624277586e6a45bcb144877366f07",
    span_id: "fa0a615d3301a694",
  });
  assert.equal(parseTraceparent([header])?.trace_id, "a21624277586e6a45bcb144877366f07");
  assert.equal(parseTraceparent(undefined), undefined);
  assert.equal(parseTraceparent("00-00000000000000000000000000000000-fa0a615d3301a694-01"), undefined);
  assert.equal(parseTraceparent("00-a21624277586e6a45bcb144877366f07-0000000000000000-01"), undefined);
  assert.equal(parseTraceparent("ff-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"), undefined);
  assert.equal(parseTraceparent(`${header}-extra`), undefined, "version 00 has nothing after the flags");
  assert.equal(parseTraceparent("01-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01-extra")?.span_id, "fa0a615d3301a694");
});
