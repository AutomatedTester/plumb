// A job queue in Postgres. A job is enqueued inside the transaction that
// makes it due, so it exists exactly when that transaction commits, and is
// claimed with FOR UPDATE SKIP LOCKED, so one worker runs it at a time. It
// runs at least once: a crash after its work but before it is marked done
// runs it again when the service restarts, so handlers are idempotent. The
// service has one worker, and start() assumes so: it queues again every
// job left running. A failed job waits for retryFailed, which the service
// runs on a schedule (its periodic work), up to MAX_ATTEMPTS attempts.
import type pg from "pg";

/** What Plumb's service probe offers while it is loaded: a job reported to
 * it is work until it ends, so a test waits for it, and is recorded at each
 * step. Without Plumb nothing is reported. */
interface Reported {
  queued(): void;
  run<T>(fn: () => Promise<T>): Promise<T>;
}

function reported(kind: string, id: string): Reported {
  const probe = (globalThis as { __plumbService?: { job(queue: string, kind: string, id: string): Reported } }).__plumbService;
  return probe?.job("jobs", kind, id) ?? { queued: () => {}, run: (fn) => fn() };
}

export type Handler = (payload: unknown) => Promise<void>;

/** Anything that runs a query: the pool, or a client inside a transaction. */
export interface Queryable {
  query(text: string, values?: unknown[]): Promise<pg.QueryResult>;
}

export class Queue {
  static readonly MAX_ATTEMPTS = 5;

  readonly #pool: pg.Pool;
  readonly #handlers: Record<string, Handler>;
  readonly #now: () => Date;
  #draining: Promise<void> | undefined;
  #again = false;

  constructor(pool: pg.Pool, handlers: Record<string, Handler>, now: () => Date = () => new Date()) {
    this.#pool = pool;
    this.#handlers = handlers;
    this.#now = now;
  }

  /** Adds a job and returns its id; it is due once `db`'s transaction
   * commits, which the caller then says at once with `queued`. */
  async enqueue(db: Queryable, kind: string, payload: unknown): Promise<string> {
    const { rows } = await db.query(
      "INSERT INTO jobs (kind, payload, created_at, updated_at) VALUES ($1, $2, $3, $3) RETURNING id",
      [kind, JSON.stringify(payload), this.#now()],
    );
    return rows[0].id;
  }

  /** Tells Plumb that the transaction that added job `id` has committed.
   * Call it before awaiting anything else: from the commit on, a drain
   * already under way can claim the job. */
  queued(kind: string, id: string): void {
    reported(kind, id).queued();
  }

  /** Queues again the jobs a crash left running, then runs what is due. */
  async start(): Promise<void> {
    await this.#pool.query("UPDATE jobs SET status = 'queued', updated_at = $1 WHERE status = 'running'", [this.#now()]);
    await this.kick();
  }

  /** Runs every due job. A kick while a drain runs makes it look again
   * before it finishes, and both resolve together. */
  kick(): Promise<void> {
    if (this.#draining) {
      this.#again = true;
      return this.#draining;
    }
    this.#draining = (async () => {
      try {
        do {
          this.#again = false;
          await this.drain();
        } while (this.#again);
      } finally {
        this.#draining = undefined;
      }
    })();
    return this.#draining;
  }

  /** Runs due jobs one at a time until none is left. */
  async drain(): Promise<void> {
    for (let job = await this.#claim(); job; job = await this.#claim()) await this.#run(job);
  }

  /** Queues again each failed job with attempts left, runs them, and says
   * how many it queued. */
  async retryFailed(): Promise<number> {
    const { rows } = await this.#pool.query(
      "UPDATE jobs SET status = 'queued', updated_at = $2 WHERE status = 'failed' AND attempts < $1 RETURNING id, kind",
      [Queue.MAX_ATTEMPTS, this.#now()],
    );
    for (const job of rows) reported(job.kind, job.id).queued();
    await this.kick();
    return rows.length;
  }

  async #claim(): Promise<{ id: string; kind: string; payload: unknown } | undefined> {
    const { rows } = await this.#pool.query(
      `UPDATE jobs SET status = 'running', attempts = attempts + 1, updated_at = $1
       WHERE id = (SELECT id FROM jobs WHERE status = 'queued' ORDER BY id FOR UPDATE SKIP LOCKED LIMIT 1)
       RETURNING id, kind, payload`,
      [this.#now()],
    );
    return rows[0];
  }

  async #run(job: { id: string; kind: string; payload: unknown }): Promise<void> {
    const handler = this.#handlers[job.kind];
    try {
      await reported(job.kind, job.id).run(async () => {
        if (!handler) throw new Error(`no handler for ${job.kind} jobs`);
        await handler(job.payload);
        await this.#pool.query("UPDATE jobs SET status = 'done', last_error = NULL, updated_at = $2 WHERE id = $1", [job.id, this.#now()]);
      });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      await this.#pool.query("UPDATE jobs SET status = 'failed', last_error = $2, updated_at = $3 WHERE id = $1", [job.id, message, this.#now()]);
    }
  }
}
