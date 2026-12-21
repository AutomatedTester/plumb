// Queries the pg driver runs, recorded in the trace of the request they serve.

import { test } from "node:test";
import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import { parseTraceparent, type Trace } from "../src/http.ts";
import { instrumentPg, type QueryBody } from "../src/pg.ts";

interface Result {
  rowCount: number | null;
  rows: unknown[];
}

type Callback = (err: Error | null, res?: Result | Result[]) => void;

/** pg's Client, as far as the probe uses it: `query` answers a promise, or calls back when given a callback. */
class Client {
  database = "shop";
  answer: Result | Result[] = { rowCount: 0, rows: [] };
  fail: Error | undefined;
  seen: unknown[][] = [];
  query(config: unknown, values?: unknown, callback?: unknown): unknown {
    this.seen.push([config, values, callback]);
    const cb = (typeof values === "function" ? values : callback) as Callback | undefined;
    if (cb) {
      setImmediate(() => (this.fail ? cb(this.fail) : cb(null, this.answer)));
      return undefined;
    }
    if (config && typeof (config as { submit?: unknown }).submit === "function") return config;
    return this.fail ? Promise.reject(this.fail) : Promise.resolve(this.answer);
  }
}

function setup() {
  const records: Array<{ body: QueryBody; trace: Trace | undefined }> = [];
  let clock = 0;
  const trace = new AsyncLocalStorage<Trace | undefined>();
  const probe = {
    trace,
    now: () => clock,
    record: (body: QueryBody, t: Trace | undefined) => records.push({ body, trace: t }),
  };
  const Patched = class extends Client {};
  instrumentPg({ Client: Patched }, probe);
  return { records, trace, Patched, tick: (ms: number) => (clock += ms) };
}

const TRACE = parseTraceparent("00-e57fce2c132181f13b920beb08962d01-4c379aa17da9771c-01")!;

test("a query is recorded with its statement, whitespace collapsed, its rows and its duration", async () => {
  const { records, Patched, tick } = setup();
  const client = new Patched();
  client.answer = { rowCount: 2, rows: [{}, {}] };
  const answer = client.query("SELECT id\n   FROM items\tWHERE id > $1 ", [1]);
  tick(4);
  assert.deepEqual(await answer, { rowCount: 2, rows: [{}, {}] });
  assert.deepEqual(records, [
    { body: { kind: "query", database: "shop", statement: "SELECT id FROM items WHERE id > $1", rows: 2, duration_ms: 4 }, trace: undefined },
  ]);
});

test("a query is recorded in the trace it was made in", async () => {
  const { records, trace, Patched } = setup();
  await trace.run(TRACE, () => new Patched().query({ text: "SELECT 1" }));
  assert.deepEqual(records.map((r) => r.trace), [TRACE]);
});

test("a query with a callback, as pg's Pool makes, is recorded before the callback runs", async () => {
  const { records, Patched } = setup();
  const client = new Patched();
  client.answer = { rowCount: 3, rows: [] };
  const seen = await new Promise<number>((resolve) =>
    client.query("UPDATE items SET name = $1", ["x"], () => resolve(records.length)),
  );
  assert.equal(seen, 1);
  assert.equal(records[0]!.body.rows, 3);
  await new Promise<void>((resolve) => client.query("DELETE FROM items", () => resolve()));
  assert.deepEqual(records.map((r) => r.body.statement), ["UPDATE items SET name = $1", "DELETE FROM items"]);
});

test("rows count every statement's rows, and a statement with no count as none", async () => {
  const { records, Patched } = setup();
  const client = new Patched();
  client.answer = [{ rowCount: 1, rows: [] }, { rowCount: 2, rows: [] }];
  await client.query("UPDATE a SET x = 1; UPDATE b SET x = 1");
  client.answer = { rowCount: null, rows: [] };
  await client.query("CREATE TABLE t (id int)");
  assert.deepEqual(records.map((r) => r.body.rows), [3, 0]);
});

test("a query that fails is not recorded, and its error reaches the caller", async () => {
  const { records, Patched } = setup();
  const client = new Patched();
  client.fail = new Error("no such table");
  await assert.rejects(client.query("SELECT * FROM nothing"), /no such table/);
  const err = await new Promise((resolve) => client.query("SELECT * FROM nothing", resolve));
  assert.equal((err as Error).message, "no such table");
  assert.deepEqual(records, []);
});

test("a submittable (a cursor, a stream) is passed on as it is", () => {
  const { records, Patched } = setup();
  const cursor = { submit() {} };
  assert.equal(new Patched().query(cursor), cursor);
  assert.deepEqual(records, []);
});
