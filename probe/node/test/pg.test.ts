// Queries the pg driver runs, recorded in the trace of the request they serve.

import { test } from "node:test";
import assert from "node:assert/strict";
import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";
import { parseTraceparent, type Trace } from "../src/http.ts";
import { instrumentPg, type QueryBody } from "../src/pg.ts";
import { Work } from "../src/work.ts";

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
  /** An answer comes from the connection, so where that was opened. */
  readonly #answer = AsyncResource.bind((fn: () => void) => fn());
  query(config: unknown, values?: unknown, callback?: unknown): unknown {
    this.seen.push([config, values, callback]);
    const inConfig = config && typeof config === "object" ? (config as { callback?: unknown }).callback : undefined;
    const cb = (typeof values === "function" ? values : (callback ?? inConfig)) as Callback | undefined;
    if (cb) {
      setImmediate(() => this.#answer(() => (this.fail ? cb(this.fail) : cb(null, this.answer))));
      return undefined;
    }
    if (config && typeof (config as { submit?: unknown }).submit === "function") return config;
    return this.fail ? Promise.reject(this.fail) : Promise.resolve(this.answer);
  }
}

/** pg's Pool with one client, as far as the probe uses it: whoever waits for that is called by whoever gives it back. */
class Pool {
  static client: Client;
  waiting: Array<() => void> = [];
  busy = false;
  connect(callback?: (client: Client, release: () => void) => void): unknown {
    if (!callback) return new Promise((resolve) => this.connect((client, release) => resolve({ client, release })));
    const give = () => {
      this.busy = true;
      callback((this.constructor as typeof Pool).client, () => {
        this.busy = false;
        this.waiting.shift()?.();
      });
    };
    if (this.busy) this.waiting.push(give);
    else give();
    return undefined;
  }
  query(text: string): Promise<unknown> {
    return new Promise((resolve, reject) =>
      this.connect((client, release) =>
        client.query(text, (err: Error | null, res?: Result) => {
          release();
          if (err) reject(err);
          else resolve(res);
        }),
      ),
    );
  }
}

function setup() {
  const records: Array<{ body: QueryBody; trace: Trace | undefined }> = [];
  let clock = 0;
  const trace = new AsyncLocalStorage<Trace | undefined>();
  const work = new Work(new Set(), () => {});
  const probe = {
    work,
    trace,
    now: () => clock,
    record: (body: QueryBody, t: Trace | undefined) => records.push({ body, trace: t }),
  };
  const Patched = class extends Client {};
  // pg's own Pool extends the one of pg-pool, for its Client.
  const Base = class extends Pool {};
  const PatchedPool = class extends Base {
    static client = new Patched();
  };
  instrumentPg({ Client: Patched, Pool: PatchedPool }, probe);
  return { records, trace, work, Patched, PatchedPool, tick: (ms: number) => (clock += ms) };
}

const TRACE = parseTraceparent("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01")!;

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

test("a query that waits for one of the pool's connections is recorded in the trace it was made in", async () => {
  const { records, trace, PatchedPool } = setup();
  const pool = new PatchedPool();
  await Promise.all([pool.query("SELECT 1"), trace.run(TRACE, () => pool.query("SELECT 2")), pool.query("SELECT 3")]);
  assert.deepEqual(
    records.map((r) => [r.body.statement, r.trace]),
    [["SELECT 1", undefined], ["SELECT 2", TRACE], ["SELECT 3", undefined]],
  );
});

test("a query's callback runs in the trace the query was made in", async () => {
  const { trace, Patched } = setup();
  const client = new Patched();
  const seen = await new Promise((resolve) => trace.run(TRACE, () => client.query("SELECT 1", () => resolve(trace.getStore()))));
  assert.deepEqual(seen, TRACE);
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
  await assert.rejects(client.query("SELECT * FROM nothing") as Promise<unknown>, /no such table/);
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

test("a query is work, in its trace, until it is answered", async () => {
  const { work, trace, Patched } = setup();
  const client = new Patched();
  const answer = trace.run(TRACE, () => client.query("SELECT  1") as Promise<unknown>);
  assert.deepEqual(work.items(), [{ kind: "message", id: "query shop: SELECT 1", trace_id: TRACE.trace_id }]);
  await answer;
  assert.deepEqual(work.items(), []);
  const called = new Promise((resolve) => client.query("SELECT 2", [], resolve));
  assert.deepEqual(work.items(), [{ kind: "message", id: "query shop: SELECT 2" }]);
  await called;
  assert.deepEqual(work.items(), []);
});

test("a query that fails is no longer work", async () => {
  const { work, Patched } = setup();
  const client = new Patched();
  client.fail = new Error("gone");
  await assert.rejects(client.query("SELECT 1") as Promise<unknown>);
  await new Promise((resolve) => client.query("SELECT 1", resolve));
  assert.deepEqual(work.items(), []);
});

test("a query with its callback in its config is work until it is answered, then recorded", async () => {
  const { work, records, Patched } = setup();
  const client = new Patched();
  client.answer = { rowCount: 1, rows: [] };
  const config = { text: "SELECT 1", callback: (() => {}) as Callback };
  const answered = new Promise<number>((resolve) => {
    config.callback = () => resolve(records.length);
    client.query(config);
  });
  assert.deepEqual(work.items(), [{ kind: "message", id: "query shop: SELECT 1" }]);
  assert.equal(await answered, 1);
  assert.deepEqual(work.items(), []);
  assert.equal(typeof config.callback, "function");
});

test("whitespace inside a quoted literal or name stays as it is", async () => {
  const { records, Patched } = setup();
  await new Patched().query(`SELECT  "a  b" FROM t\n WHERE name = 'x  ''y''\tz'  AND n > $1`);
  assert.equal(records[0]!.body.statement, `SELECT "a  b" FROM t WHERE name = 'x  ''y''\tz' AND n > $1`);
});
