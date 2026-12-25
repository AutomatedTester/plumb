// The jobs a service queues and runs through BullMQ, without a word from the
// application: each is reported as `job(queue, kind, id)` reports one, with
// the job's name as its kind. The trace of the request that queued a job goes
// with it, in the job's own options, where BullMQ keeps what OpenTelemetry
// gives it, so a worker in another process runs it in that trace.
//
// BullMQ asks the application's clock for the time and tells Redis of it, so
// a delayed job is due when that clock says so. But a worker sleeps until
// then in Redis, on real time: once it knows of one, it looks often instead.
//
// What every version since 5 has is patched: `Job`, `Queue`, `Worker`,
// `FlowProducer` and `JobScheduler`. One without them is left as it is, with
// a warning.

import type { VirtualClock } from "./clock.ts";
import { parseTraceparent, type Trace } from "./http.ts";
import type { JobProbe, Run, Steps } from "./jobs.ts";

/** How often a worker that knows of a delayed job looks whether it is due, in seconds of real time. */
const LOOK_EVERY = 0.05;
/** Where a job's trace is kept, beside what OpenTelemetry keeps there. */
const CARRIER_KEY = "spul-traceparent";
/** Which call to BullMQ a job was added by. */
const ADDED_KEY = "spul-added";

/** What the instrumentation needs from the rest of the probe. */
export interface BullProbe extends JobProbe {
  steps: (queue: string, job: string, id: string) => Steps;
  clock: VirtualClock | undefined;
}

type Method = (this: never, ...args: never[]) => unknown;

interface Options {
  jobId?: string;
  delay?: number;
  deduplication?: { id: string };
  debounce?: { id: string };
  telemetry?: { metadata?: string; omitContext?: boolean };
}

interface Job {
  id?: string;
  name: string;
  delay?: number;
  opts: Options;
  parent?: { id: string; queueKey: string };
  finishedOn?: number | null;
  attemptsMade: number;
  queueName: string;
  getState(): Promise<string>;
}

interface Client {
  eval(script: string, keys: number, ...args: string[]): Promise<[name: string, options: string, delay: string] | null>;
  hdel(key: string, field: string): Promise<unknown>;
}

interface QueueLike {
  name: string;
  opts: { prefix?: string };
  /** In BullMQ 5. Its connection is a part of its own from 6 on. */
  client?: Promise<Client>;
  backend?: { client?: Promise<Client>; connection?: { client: Promise<Client> } };
}

const clientOf = async ({ client, backend }: QueueLike): Promise<Client> => {
  const found = await (client ?? backend?.client ?? backend?.connection?.client);
  if (!found) throw new Error("its connection to Redis was not found");
  return found;
};

interface Queue extends QueueLike {
  getJobs(types: string[], start?: number, end?: number): Promise<Array<Job | undefined>>;
  getDeduplicationJobId?(id: string): Promise<string | null>;
}

interface Node {
  name: string;
  queueName: string;
  opts?: Options;
  children?: Node[];
}

interface Tree {
  job: Job;
  children?: Tree[];
}

/** What of BullMQ is used. */
export interface BullModules {
  Job: { prototype: object; fromId(queue: QueueLike, id: string): Promise<Job | undefined> };
  Queue: { prototype: object };
  Worker: { prototype: object };
  FlowProducer: { prototype: object };
  JobScheduler?: { prototype: object };
}

/** A job that runs, or ran, in this process. */
interface Attempt {
  run: Run;
  /** What its handler, or whoever took it, has done with it. */
  over: boolean;
  /** Where its handler put it, to be run again. */
  moved?: () => void;
}

/** Marks a job that was reported queued as its last child was done. */
const RELEASED_KEY = "spul-released";
/** Gives a job that no longer waits for its children, to the first that asks. */
const RELEASED = `
if redis.call("EXISTS", KEYS[1]) == 0 or redis.call("ZSCORE", KEYS[2], ARGV[1]) then return false end
if redis.call("HSETNX", KEYS[1], "${RELEASED_KEY}", 1) == 0 then return false end
return redis.call("HMGET", KEYS[1], "name", "opts", "delay")`;

const WAITING = ["waiting", "prioritized", "delayed", "paused"];
const NEEDED: Record<"Job" | "Queue" | "Worker" | "FlowProducer", string[]> = {
  Job: ["moveToCompleted", "moveToFailed", "moveToDelayed", "promote", "retry", "changeDelay", "remove", "getState"],
  Queue: ["drain", "obliterate", "remove", "getJobs"],
  Worker: ["callProcessJob", "processJob", "getNextJob", "getBlockTimeout"],
  FlowProducer: ["add", "addBulk"],
};

function carrierOf(options: Options | undefined): Record<string, unknown> {
  try {
    const carrier = JSON.parse(options?.telemetry?.metadata ?? "{}") as unknown;
    return typeof carrier === "object" && carrier !== null && !Array.isArray(carrier) ? { ...carrier } : {};
  } catch {
    return {};
  }
}

/** Patches BullMQ's classes. Throws when this version has not got them. */
export function instrumentBullmq(modules: BullModules, probe: BullProbe): void {
  const classes = Object.entries(NEEDED) as Array<[keyof typeof NEEDED, string[]]>;
  const has = (of: object | undefined, name: string) => typeof (of as Record<string, unknown> | undefined)?.[name] === "function";
  const missing = classes.flatMap(([name, methods]) => methods.filter((it) => !has(modules[name]?.prototype, it)).map((it) => `${name}.${it}`));
  for (const name of ["create", "createBulk", "fromId"]) if (!has(modules.Job, name)) missing.push(`Job.${name}`);
  if (missing.length) throw new Error(`this version has no ${missing.join(", ")}`);

  const patch = (of: object, name: string, make: (original: (self: any, ...args: any[]) => any) => (self: any, ...args: any[]) => unknown) => {
    const proto = of as Record<string, Method>;
    const original = proto[name] as (...args: unknown[]) => unknown;
    const patched = make((self, ...args) => original.apply(self, args));
    proto[name] = function (this: unknown, ...args: unknown[]) {
      return patched(this, ...args);
    } as Method;
  };
  const steps = (job: Job) => probe.steps(job.queueName, job.name, String(job.id));
  /** BullMQ has done what it was asked by the time this looks at what came of it, so a look that fails must not fail the call. */
  const look = async <T>(fn: () => Promise<T>): Promise<T | undefined> => {
    try {
      return await fn();
    } catch (e) {
      process.emitWarning(`the Spul service probe could not follow a BullMQ job: ${String(e)}`);
      return undefined;
    }
  };

  // The calls that add jobs, or change some, and are not done: a job that
  // starts here waits for them, so that it is always recorded queued before it
  // is started. (The daemon sees to that for one another process starts.)
  const adding = new Set<Promise<unknown>>();
  const changing = async <T>(id: string, fn: () => Promise<T>): Promise<T> => {
    const end = probe.work.add({ kind: "message", id });
    const it = fn();
    const quiet = it.catch(() => {});
    adding.add(quiet);
    try {
      return await it;
    } finally {
      adding.delete(quiet);
      end();
    }
  };

  let calls = 0;
  /** The options of a job, with the trace it is added in, and which call that was. */
  const carrying = <T extends Options>(options: T | undefined, call: string): T => {
    const trace = probe.trace.getStore();
    const metadata = JSON.stringify({ ...carrierOf(options), ...(trace && { [CARRIER_KEY]: trace.header }), [ADDED_KEY]: call });
    return { ...options, telemetry: { ...options?.telemetry, metadata } } as T;
  };
  const newCall = () => `${process.pid}-${++calls}`;

  const due = (delay: unknown) => (Number(delay) > 0 ? probe.date() + Number(delay) : undefined);
  /** Says that a job is queued, unless it is another that was there before. */
  const added = async (queue: QueueLike, job: Job, call: string) => {
    if (job.id === undefined) return;
    const { jobId, deduplication, debounce } = job.opts;
    if (jobId !== undefined || deduplication || debounce) {
      const there = await look(() => modules.Job.fromId(queue, String(job.id)));
      if (there && carrierOf(there.opts)[ADDED_KEY] !== call) return;
    }
    steps(job).queued(due(job.delay));
  };

  // Queuing.

  patch(modules.Job, "create", (create) => (self, queue: Queue, name: string, data: unknown, options?: Options) =>
    changing(`a BullMQ job for ${queue.name}`, async () => {
      const call = newCall();
      const group = options?.deduplication?.id ?? options?.debounce?.id;
      const before = group && (await look(async () => queue.getDeduplicationJobId?.(group)));
      const old = before ? await look(() => modules.Job.fromId(queue, before)) : undefined;
      const job = (await create(self, queue, name, data, carrying(options, call))) as Job;
      // One that waited may have made way for this.
      if (old && old.id !== job.id && !(await look(() => modules.Job.fromId(queue, String(old.id))))) steps(old).cancelled();
      await added(queue, job, call);
      return job;
    }),
  );
  patch(modules.Job, "createBulk", (create) => (self, queue: Queue, jobs: Array<{ opts?: Options }>, ...rest: unknown[]) =>
    changing(`BullMQ jobs for ${queue.name}`, async () => {
      const call = newCall();
      const all = (await create(self, queue, jobs.map((it) => ({ ...it, opts: carrying(it.opts, call) })), ...rest)) as Job[];
      for (const job of all) await added(queue, job, call);
      return all;
    }),
  );

  // A flow's jobs run once those below them have: only the lowest are queued.
  const withTraces = (producer: { telemetry?: unknown }, node: Node): Node =>
    // One that gives its jobs OpenTelemetry's context gives them no other.
    producer.telemetry
      ? node
      : {
          ...node,
          opts: carrying(node.opts, newCall()),
          ...(node.children && { children: node.children.map((it) => withTraces(producer, it)) }),
        };
  const lowest = (tree: Tree): Job[] => (tree.children?.length ? tree.children.flatMap(lowest) : [tree.job]);
  const addFlows = (id: string, run: () => Promise<Tree[]>) =>
    changing(id, async () => {
      const trees = await run();
      for (const tree of trees) for (const job of lowest(tree)) steps(job).queued(due(job.delay));
      return trees;
    });
  patch(modules.FlowProducer.prototype, "add", (add) => async (producer, flow: Node, ...rest: unknown[]) => {
    const [tree] = await addFlows(`a BullMQ flow for ${flow?.queueName}`, async () => {
      const tree = (await add(producer, withTraces(producer, flow), ...rest)) as Tree | undefined;
      return tree ? [tree] : [];
    });
    return tree;
  });
  patch(modules.FlowProducer.prototype, "addBulk", (addBulk) => (producer, flows: Node[]) =>
    addFlows("BullMQ flows", async () => ((await addBulk(producer, flows.map((it) => withTraces(producer, it)))) as Tree[] | undefined) ?? []),
  );

  // Each run of a scheduler's job queues the next.
  if (has(modules.JobScheduler?.prototype, "upsertJobScheduler")) {
    patch(modules.JobScheduler!.prototype, "upsertJobScheduler", (upsert) => (scheduler: QueueLike, ...args: unknown[]) =>
      changing(`a BullMQ schedule for ${scheduler.name}`, async () => {
        const job = (await upsert(scheduler, ...args)) as Job | undefined;
        // Redis works out when the next is due.
        const next = job?.id === undefined ? undefined : await look(() => modules.Job.fromId(scheduler, String(job.id)));
        if (next) probe.trace.run(undefined, () => steps(next).queued(due(next.delay)));
        return job;
      }),
    );
  }

  // Changing.

  /** Runs what may take jobs off the queue, and says which it took. */
  const change = <T>(id: string, list: () => Promise<Array<Job | undefined>>, state: (job: Job) => Promise<string>, run: () => Promise<T>) =>
    changing(id, async () => {
      const before = [];
      for (const job of (await look(list)) ?? []) if (job) before.push({ job, state: await look(() => state(job)) });
      const result = await run();
      for (const { job, state: was } of before) {
        const now = await look(() => state(job));
        const waited = WAITING.includes(was ?? "");
        if (waited && !WAITING.includes(now ?? "") && now !== "active" && now !== "completed" && now !== "failed") steps(job).cancelled();
      }
      return result;
    });
  const queueProto = modules.Queue.prototype;
  const jobs = modules.Job.prototype;
  const stateOf = (job: Job) => job.getState();
  patch(jobs, "remove", (remove) => (job: Job, ...args: unknown[]) => change(`a BullMQ job of ${job.queueName}`, async () => [job], stateOf, () => remove(job, ...args)));
  // Only one that is over can be, and by now it may be again.
  patch(jobs, "retry", (retry) => (job: Job, ...args: unknown[]) =>
    changing(`a BullMQ job of ${job.queueName}`, async () => {
      const result = await retry(job, ...args);
      steps(job).queued();
      return result;
    }),
  );
  // It waits before and after, but for another time.
  for (const method of ["promote", "changeDelay"]) {
    patch(jobs, method, (run) => (job: Job, ...args: unknown[]) =>
      changing(`a BullMQ job of ${job.queueName}`, async () => {
        const result = await run(job, ...args);
        const [name, delay] = [steps(job), method === "promote" ? 0 : args[0]];
        name.cancelled();
        name.queued(due(delay));
        return result;
      }),
    );
  }
  patch(queueProto, "remove", (remove) => (queue: Queue, id: string, ...rest: unknown[]) =>
    change(`a BullMQ job of ${queue.name}`, async () => [await modules.Job.fromId(queue, id)], stateOf, () => remove(queue, id, ...rest)),
  );
  for (const method of ["drain", "obliterate"]) {
    patch(queueProto, method, (run) => (queue: Queue, ...args: unknown[]) =>
      change(`the BullMQ queue ${queue.name}`, () => queue.getJobs(WAITING), stateOf, () => run(queue, ...args)),
    );
  }
  for (const [method, from] of [["promoteJobs", ["delayed"]], ["retryJobs", ["failed", "completed"]]] as const) {
    if (!has(queueProto, method)) continue;
    patch(queueProto, method, (run) => (queue: Queue, ...args: unknown[]) =>
      changing(`the BullMQ queue ${queue.name}`, async () => {
        const before = (await look(() => queue.getJobs([...from]))) ?? [];
        const result = await run(queue, ...args);
        for (const job of before) {
          const now = job && (await look(() => modules.Job.fromId(queue, String(job.id))));
          const state = now && (await look(() => now.getState()));
          // One that has run again by now may be as it was.
          if (!job || !now || (now.attemptsMade === job.attemptsMade && (from as readonly unknown[]).includes(state))) continue;
          if (method === "promoteJobs") steps(job).cancelled();
          steps(job).queued();
        }
        return result;
      }),
    );
  }

  // Running.

  const attempts = new WeakMap<object, Attempt>();
  const traceOf = (job: Pick<Job, "opts">): Trace | undefined => {
    const header = carrierOf(job.opts)[CARRIER_KEY];
    return typeof header === "string" ? parseTraceparent(header) : undefined;
  };
  const start = (job: Job) => {
    const attempt: Attempt = { run: steps(job).started(traceOf(job)), over: false };
    attempts.set(job, attempt);
    return attempt;
  };
  /** A job whose last child is done is queued then, by Redis. */
  const parentOf = async (queue: QueueLike, job: Job) => {
    const { parent } = job;
    if (!parent) return;
    await look(async () => {
      const client = await clientOf(queue);
      const found = await client.eval(RELEASED, 2, `${parent.queueKey}:${parent.id}`, `${parent.queueKey}:waiting-children`, parent.id);
      if (!found) return;
      const [name, options, delay] = found;
      const its = { telemetry: { metadata: (JSON.parse(options) as { tm?: string }).tm ?? "{}" } };
      const queueName = parent.queueKey.slice(parent.queueKey.lastIndexOf(":") + 1);
      probe.trace.run(traceOf({ opts: its }), () => probe.steps(queueName, name, parent.id).queued(due(delay)));
    });
  };
  const queueBehind = (job: Job) => (job as unknown as { queue: QueueLike }).queue;

  patch(modules.Worker.prototype, "callProcessJob", (call) => async (worker, job: Job, ...rest: unknown[]) => {
    while (adding.size) await Promise.all(adding);
    const { run } = attempts.get(job) ?? start(job);
    return probe.trace.run(run.trace, () => call(worker, job, ...rest));
  });
  patch(modules.Worker.prototype, "processJob", (process) => async (worker, job: Job, ...rest: unknown[]) => {
    try {
      return await process(worker, job, ...rest);
    } finally {
      const attempt = attempts.get(job);
      if (attempt) {
        // One that puts itself back has done what it could for now.
        if (!attempt.over) attempt.run.finished();
        attempt.over = true;
        attempt.run.end();
        attempt.moved?.();
      }
    }
  });
  // An application that takes jobs off a queue itself settles them itself
  // too: what it does meanwhile is its own work.
  patch(modules.Worker.prototype, "getNextJob", (next) => async (worker, ...args: unknown[]) => {
    const job = (await next(worker, ...args)) as Job | undefined;
    if (job && !attempts.has(job)) start(job).run.end();
    return job;
  });
  if (probe.clock) {
    patch(modules.Worker.prototype, "getBlockTimeout", (timeout) => (worker, until: unknown) => {
      const seconds = timeout(worker, until) as number;
      return until && seconds > LOOK_EVERY ? LOOK_EVERY : seconds;
    });
  }

  /** What is still to say of a job that its process ends itself, once that is done. */
  const again = (job: Job, attempt: Attempt, delay: unknown) => {
    attempt.moved = () => probe.trace.run(attempt.run.trace, () => steps(job).queued(due(delay)));
  };
  /** Settles a job, which can queue the one above it: that one is to start only once this has been said. */
  const settling = <T>(job: Job, fn: () => Promise<T>) => (job.parent ? changing(`a BullMQ job of ${job.queueName}`, fn) : fn());
  patch(jobs, "moveToCompleted", (complete) => (job: Job, ...args: unknown[]) => {
    const attempt = attempts.get(job) ?? start(job);
    return settling(job, async () => {
      const result = await complete(job, ...args);
      attempt.over = true;
      attempt.run.finished();
      await parentOf(queueBehind(job), job);
      attempt.run.end();
      return result;
    });
  });
  patch(jobs, "moveToFailed", (fail) => (job: Job, error: unknown, ...args: unknown[]) => {
    // One refused before its handler was called never started.
    const attempt = attempts.get(job) ?? start(job);
    return settling(job, async () => {
      // Told apart from the delay it was queued with.
      const { delay } = job;
      job.delay = 0;
      try {
        const result = await fail(job, error, ...args);
        if (!job.finishedOn) again(job, attempt, job.delay);
        return result;
      } finally {
        if (!job.delay && delay !== undefined) job.delay = delay;
        attempt.over = true;
        attempt.run.failed(error);
        if (job.finishedOn) await parentOf(queueBehind(job), job);
        attempt.run.end();
        attempt.moved?.();
        delete attempt.moved;
      }
    });
  });
  patch(jobs, "moveToDelayed", (move) => async (job: Job, timestamp: number, ...args: unknown[]) => {
    const result = await move(job, timestamp, ...args);
    const attempt = attempts.get(job);
    if (attempt) again(job, attempt, timestamp - probe.date());
    return result;
  });
  if (has(jobs, "moveToWaitingChildren")) {
    // Its last child, whichever that is, says that it is queued.
    patch(jobs, "moveToWaitingChildren", (move) => async (job: Job, ...args: unknown[]) => {
      await look(async () => (await clientOf(queueBehind(job))).hdel(`${(job as unknown as { toKey(id: unknown): string }).toKey(job.id)}`, RELEASED_KEY));
      return move(job, ...args);
    });
  }
  if (has(jobs, "moveToWait")) {
    patch(jobs, "moveToWait", (move) => async (job: Job, ...args: unknown[]) => {
      const result = await move(job, ...args);
      const attempt = attempts.get(job);
      if (attempt) again(job, attempt, 0);
      return result;
    });
  }
}
