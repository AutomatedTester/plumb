// The cart service's job queue: jobs live in Postgres, are enqueued in the
// transaction that makes them due, and run once each.
import assert from "node:assert/strict";
import { after, before, beforeEach, test } from "node:test";
import pg from "pg";
import { Queue } from "../cart/src/queue.ts";
import { findPostgres, startPostgres, type Postgres } from "../scripts/postgres.ts";

const found = findPostgres();
const skip = "missing" in found && process.env["PLUMB_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;

let server: Postgres | undefined;
let pool: pg.Pool;

before(() => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  return startPostgres(found.bin).then((started) => {
    server = started;
    server.createDatabase("cart");
    pool = new pg.Pool({ connectionString: server.url("cart") });
  });
});

after(async () => {
  await pool?.end();
  server?.stop();
});

beforeEach(async () => {
  if (!skip) await pool.query("TRUNCATE jobs");
});

const NOW = new Date("2026-01-01T09:00:00Z");

/** A queue whose one kind of job records what it ran, and fails while `failing` holds. */
function queue(failing: () => boolean = () => false): { queue: Queue; ran: unknown[] } {
  const ran: unknown[] = [];
  const q = new Queue(pool, {
    "say-hello": async (payload) => {
      if (failing()) throw new Error("the mail provider said 503");
      ran.push(payload);
    },
  }, () => NOW);
  return { queue: q, ran };
}

async function statuses(): Promise<{ status: string; attempts: number; last_error: string | null }[]> {
  const { rows } = await pool.query("SELECT status, attempts, last_error FROM jobs ORDER BY id");
  return rows;
}

test("a job enqueued in a committed transaction runs once", { skip }, async () => {
  const { queue: q, ran } = queue();
  const client = await pool.connect();
  await client.query("BEGIN");
  await q.enqueue(client, "say-hello", { to: "sam" });
  await client.query("COMMIT");
  client.release();
  await q.drain();
  await q.drain();
  assert.deepEqual(ran, [{ to: "sam" }]);
  assert.deepEqual(await statuses(), [{ status: "done", attempts: 1, last_error: null }]);
});

test("a job enqueued in a rolled-back transaction never runs", { skip }, async () => {
  const { queue: q, ran } = queue();
  const client = await pool.connect();
  await client.query("BEGIN");
  await q.enqueue(client, "say-hello", { to: "sam" });
  await client.query("ROLLBACK");
  client.release();
  await q.drain();
  assert.deepEqual(ran, []);
  assert.deepEqual(await statuses(), []);
});

test("a failed job waits for the retry, then runs", { skip }, async () => {
  let failing = true;
  const { queue: q, ran } = queue(() => failing);
  await q.enqueue(pool, "say-hello", { to: "sam" });
  await q.drain();
  assert.deepEqual(await statuses(), [{ status: "failed", attempts: 1, last_error: "the mail provider said 503" }]);
  await q.drain();
  assert.deepEqual(ran, [], "a failed job is not retried until the retry runs");
  failing = false;
  assert.equal(await q.retryFailed(), 1);
  assert.deepEqual(ran, [{ to: "sam" }]);
  assert.deepEqual(await statuses(), [{ status: "done", attempts: 2, last_error: null }]);
});

test("a job that has failed its last attempt stays failed", { skip }, async () => {
  const { queue: q } = queue(() => true);
  await q.enqueue(pool, "say-hello", { to: "sam" });
  await q.drain();
  for (let i = 1; i < Queue.MAX_ATTEMPTS; i++) await q.retryFailed();
  assert.equal(await q.retryFailed(), 0);
  assert.deepEqual(await statuses(), [{ status: "failed", attempts: Queue.MAX_ATTEMPTS, last_error: "the mail provider said 503" }]);
});

test("a job of a kind nothing handles fails with that reason", { skip }, async () => {
  const { queue: q } = queue();
  await q.enqueue(pool, "say-goodbye", {});
  await q.drain();
  assert.deepEqual(await statuses(), [{ status: "failed", attempts: 1, last_error: "no handler for say-goodbye jobs" }]);
});

test("jobs left running by a crash are queued again on start", { skip }, async () => {
  await pool.query(
    "INSERT INTO jobs (kind, payload, status, attempts, created_at, updated_at) VALUES ('say-hello', '{\"to\":\"sam\"}', 'running', 1, $1, $1)",
    [NOW],
  );
  const { queue: q, ran } = queue();
  await q.start();
  assert.deepEqual(ran, [{ to: "sam" }]);
  assert.deepEqual(await statuses(), [{ status: "done", attempts: 2, last_error: null }]);
});

test("kicks while a drain runs are folded into it", { skip }, async () => {
  const { queue: q, ran } = queue();
  await q.enqueue(pool, "say-hello", { n: 1 });
  const first = q.kick();
  await q.enqueue(pool, "say-hello", { n: 2 });
  const second = q.kick();
  await Promise.all([first, second]);
  assert.deepEqual(ran, [{ n: 1 }, { n: 2 }]);
});

test("the queue tells Plumb's probe each step of a job, once its transaction has committed", { skip }, async (t) => {
  const told: string[] = [];
  const scope = globalThis as { __plumbService?: unknown };
  scope.__plumbService = {
    job: (name: string, kind: string, id: string) => ({
      queued: () => void told.push(`queued ${name} ${kind} ${id}`),
      run: async (fn: () => Promise<unknown>) => {
        told.push(`started ${id}`);
        try {
          const result = await fn();
          told.push(`finished ${id}`);
          return result;
        } catch (error) {
          told.push(`failed ${id}`);
          throw error;
        }
      },
    }),
  };
  t.after(() => delete scope.__plumbService);
  let failing = true;
  const { queue: q } = queue(() => failing);
  const client = await pool.connect();
  await client.query("BEGIN");
  const id = await q.enqueue(client, "say-hello", { to: "sam" });
  assert.deepEqual(told, [], "not yet committed, so not yet queued");
  await client.query("COMMIT");
  client.release();
  q.queued("say-hello", id);
  await q.kick();
  failing = false;
  await q.retryFailed();
  const first = [`queued jobs say-hello ${id}`, `started ${id}`];
  assert.deepEqual(told, [...first, `failed ${id}`, ...first, `finished ${id}`]);
});

test("a job whose result could not be stored is told to Plumb as failed, as its row says", { skip }, async (t) => {
  const told: string[] = [];
  const scope = globalThis as { __plumbService?: unknown };
  scope.__plumbService = {
    job: () => ({
      queued: () => {},
      run: async (fn: () => Promise<unknown>) => {
        await fn().then(() => told.push("finished"), (error: Error) => { told.push(`failed: ${error.message}`); throw error; });
      },
    }),
  };
  t.after(() => delete scope.__plumbService);
  const dropping = {
    query: (text: string, values?: unknown[]) =>
      text.includes("'done'") ? Promise.reject(new Error("the connection dropped")) : pool.query(text, values),
  } as unknown as pg.Pool;
  const q = new Queue(dropping, { "say-hello": async () => {} }, () => NOW);
  await q.enqueue(pool, "say-hello", {});
  await q.drain();
  assert.deepEqual(told, ["failed: the connection dropped"]);
  assert.equal((await statuses())[0]!.status, "failed");
});
