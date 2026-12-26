// Jobs the application reports: work while queued and running, recorded at
// each step in the trace they were queued in.

import { test } from "node:test";
import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import { parseTraceparent, type Trace } from "../src/http.ts";
import { jobs, type JobBody } from "../src/jobs.ts";
import { Work } from "../src/work.ts";

const TRACE = parseTraceparent("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01")!;

function setup() {
  const records: Array<{ body: JobBody; trace: string | undefined }> = [];
  const work = new Work(new Set(), () => {});
  const trace = new AsyncLocalStorage<Trace | undefined>();
  const job = jobs({ work, trace, record: (body, t) => records.push({ body, trace: t?.trace_id }) });
  return { records, work, trace, job };
}

const JOB = { kind: "job", queue: "jobs", job: "send-receipt", id: "7" } as const;

test("a queued job is work in its trace until it starts, then until it finishes", async () => {
  const { records, work, trace, job } = setup();
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued());
  const item = { kind: "job", id: "jobs 7", detail: "send-receipt", trace_id: TRACE.trace_id };
  assert.deepEqual(work.items(), [{ ...item, queued: true }]);
  let seen: unknown;
  const result = await job("jobs", "send-receipt", "7").run(async () => {
    seen = [work.items(), trace.getStore()?.trace_id];
    return 42;
  });
  assert.equal(result, 42);
  assert.deepEqual(seen, [[item], TRACE.trace_id], "running is work, in the trace it was queued in");
  assert.deepEqual(work.items(), []);
  assert.deepEqual(records, [
    { body: { ...JOB, phase: "queued" }, trace: TRACE.trace_id },
    { body: { ...JOB, phase: "started" }, trace: TRACE.trace_id },
    { body: { ...JOB, phase: "finished" }, trace: TRACE.trace_id },
  ]);
});

test("a job that throws is recorded failed with its message, and the error reaches the caller", async () => {
  const { records, work, job } = setup();
  await assert.rejects(
    job("jobs", "send-receipt", "7").run(() => {
      throw new Error("boom");
    }),
    /boom/,
  );
  assert.deepEqual(work.items(), []);
  assert.deepEqual(records.map((r) => r.body), [
    { ...JOB, phase: "started" },
    { ...JOB, phase: "failed", error: "boom" },
  ]);
});

test("a job queued elsewhere runs in the trace it runs in, or none", async () => {
  const { records, trace, job } = setup();
  await trace.run(TRACE, () => job("jobs", "send-receipt", "8").run(() => undefined));
  await job("jobs", "send-receipt", "9").run(() => undefined);
  assert.deepEqual(records.map((r) => r.trace), [TRACE.trace_id, TRACE.trace_id, undefined, undefined]);
});

test("a job queued twice is one piece of work", () => {
  const { records, work, job } = setup();
  job("jobs", "send-receipt", "7").queued();
  job("jobs", "send-receipt", "7").queued();
  assert.equal(work.items().length, 1);
  assert.equal(records.length, 2);
});

test("a job queued again while it runs here is recorded but is not work", async () => {
  const { records, work, job } = setup();
  let during: unknown;
  await job("jobs", "send-receipt", "7").run(() => {
    job("jobs", "send-receipt", "7").queued();
    during = work.items().length;
  });
  assert.equal(during, 1);
  assert.deepEqual(work.items(), []);
  assert.deepEqual(records.map((r) => r.body.phase), ["started", "queued", "finished"]);
});

test("a job queued again after it failed, to be retried, is work again", async () => {
  const { work, job } = setup();
  await assert.rejects(
    job("jobs", "send-receipt", "7").run(() => {
      throw new Error("boom");
    }),
  );
  job("jobs", "send-receipt", "7").queued();
  assert.deepEqual(work.items(), [{ kind: "job", id: "jobs 7", detail: "send-receipt", queued: true }]);
  await job("jobs", "send-receipt", "7").run(() => undefined);
  assert.deepEqual(work.items(), []);
});

test("a job queued twice keeps the latest trace for its work, records and run", async () => {
  const { records, work, trace, job } = setup();
  job("jobs", "send-receipt", "7").queued();
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued());
  assert.deepEqual(work.items().map((i) => i.trace_id), [TRACE.trace_id]);
  await job("jobs", "send-receipt", "7").run(() => undefined);
  assert.deepEqual(records.map((r) => r.trace), [undefined, TRACE.trace_id, TRACE.trace_id, TRACE.trace_id]);
});

test("a job's queue, kind and id are checked with or without Spul", async () => {
  const { idleJob, checkJob } = await import("../src/jobs.ts");
  assert.equal(typeof checkJob, "function");
  assert.throws(() => checkJob("jobs", "", "7"), TypeError);
  assert.throws(() => checkJob("jobs", "x", Number.NaN as never), TypeError);
  assert.equal(typeof idleJob, "function");
});
