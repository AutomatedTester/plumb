// Jobs on a queue, as the application reports them: the probe cannot tell
// a job queue from any other table or list. A job is work from when it is
// queued until it starts, and while it runs; each step is recorded in the
// trace the job was queued in, which the job also runs in, so the calls it
// makes carry that trace on.

import type { AsyncLocalStorage } from "node:async_hooks";
import type { Trace } from "./http.ts";
import type { Work } from "./work.ts";

export type JobBody =
  | { kind: "job"; phase: "queued" | "started" | "finished"; queue: string; job: string; id: string }
  | { kind: "job"; phase: "failed"; queue: string; job: string; id: string; error: string };

/** What the job API needs from the rest of the probe. */
export interface JobProbe {
  work: Work;
  trace: AsyncLocalStorage<Trace | undefined>;
  record(body: JobBody, trace: Trace | undefined): void;
}

/** One job, as the application reports it. */
export interface Job {
  /** The job is queued: work until it starts here. */
  queued(): void;
  /** Runs the job: recorded started, then finished, or failed with what `fn` threw, which is thrown on. */
  run<T>(fn: () => T | Promise<T>): Promise<T>;
}

function text(name: string, value: unknown): string {
  if (typeof value !== "string" && typeof value !== "number") throw new TypeError(`a job's ${name} must be a string`);
  const s = String(value);
  if (!s) throw new TypeError(`a job's ${name} must not be empty`);
  return s;
}

function why(error: unknown): string {
  if (error instanceof Error) return error.message || error.name;
  return String(error) || "failed";
}

/** The `job(queue, kind, id)` call the probe offers the application. */
export function jobs(probe: JobProbe): (queue: string, job: string, id: string) => Job {
  const queued = new Map<string, { end: () => void; trace: Trace | undefined }>();
  return (q, k, i) => {
    const queue = text("queue", q);
    const job = text("kind", k);
    const id = text("id", i);
    const key = `${queue}\0${id}`;
    const body = { kind: "job", queue, job, id } as const;
    const item = (trace: Trace | undefined): Parameters<Work["add"]>[0] => {
      const it: Parameters<Work["add"]>[0] = { kind: "job", id: `${queue} ${id}`, detail: job };
      if (trace) it.trace_id = trace.trace_id;
      return it;
    };
    return {
      queued() {
        const trace = probe.trace.getStore();
        if (!queued.has(key)) queued.set(key, { end: probe.work.add(item(trace)), trace });
        probe.record({ ...body, phase: "queued" }, trace);
      },
      async run<T>(fn: () => T | Promise<T>): Promise<T> {
        const waiting = queued.get(key);
        queued.delete(key);
        const trace = waiting ? waiting.trace : probe.trace.getStore();
        // The running job is work before the queued one ends, so the
        // service is never idle in between.
        const end = probe.work.add(item(trace));
        waiting?.end();
        probe.record({ ...body, phase: "started" }, trace);
        try {
          const result = await probe.trace.run(trace, fn);
          probe.record({ ...body, phase: "finished" }, trace);
          return result;
        } catch (error) {
          probe.record({ ...body, phase: "failed", error: why(error) }, trace);
          throw error;
        } finally {
          end();
        }
      },
    };
  };
}

/** The job API with no daemon: it only runs the job. */
export function idleJob(): Job {
  return { queued() {}, run: async (fn) => fn() };
}
