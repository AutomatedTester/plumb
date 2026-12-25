// The commands a service sends to Redis through ioredis: each one that
// Redis answers is recorded, in the trace of the request it serves, with its
// keys but never a value, and how many values the answer holds. Each is work
// until it is answered, but for a read that waits for something to come.
//
// Such a read waits by the session's clock: Redis is told to wait without
// end, and when the clock gets there, another connection has it give up.
//
// What the client and a queue library (BullMQ) ask for themselves is neither.

import type { AsyncLocalStorage } from "node:async_hooks";
import type { VirtualClock } from "./clock.ts";
import type { Trace } from "./http.ts";
import type { QueryBody } from "./pg.ts";
import type { Work } from "./work.ts";

/** What the instrumentation needs from the rest of the probe. */
export interface RedisProbe {
  work: Work;
  trace: AsyncLocalStorage<Trace | undefined>;
  record(body: QueryBody, trace: Trace | undefined): void;
  now(): number;
  clock: VirtualClock | undefined;
  own: { setTimeout: typeof setTimeout };
  /** Whether a key is a library's, which keeps what it does with it to itself. */
  quiet(key: string): boolean;
}

interface Command {
  name: string;
  args: unknown[];
  promise: Promise<unknown>;
  resolve(value: unknown): void;
  reject(error: Error): void;
  getKeys(): unknown[];
}

interface Client {
  options: { host?: string; port?: number; path?: string | null };
  stream?: { localPort?: number };
  scriptsSet?: Record<string, { sha: string; lua: string }>;
  sendCommand(command: Command, stream?: unknown): unknown;
  duplicate(options: object): Client & { call(...args: string[]): Promise<unknown>; disconnect(): void; on(event: string, listener: () => void): void };
}

/** What of ioredis is used. Before version 5 the client is all that it exports, with the rest on it. */
export interface RedisModules {
  Redis?: { prototype: object };
  prototype?: object;
  Pipeline: { prototype: object };
}

/** A command of the service's own. */
interface Asked {
  statement: string;
  trace: Trace | undefined;
  started: number;
}

/** What a client sends to set up its connection, whoever uses it. */
const HOUSEKEEPING = new Set(["AUTH", "HELLO", "SELECT", "CLIENT", "INFO", "READONLY", "READWRITE", "ASKING", "QUIT", "RESET", "MONITOR"]);
const TRANSACTION = new Set(["MULTI", "EXEC", "DISCARD"]);
const SUBSCRIPTION = /^[PS]?(?:UN)?SUBSCRIBE$/;
/** Commands whose first argument is a part of their name. */
const CONTAINERS = new Set(["ACL", "CLUSTER", "COMMAND", "CONFIG", "FUNCTION", "LATENCY", "MEMORY", "MODULE", "OBJECT", "PUBSUB", "SCRIPT", "SLOWLOG", "XGROUP", "XINFO"]);

/** Where a command has the time that it waits at most, and how many ms its unit is. */
const LAST = new Set(["BLPOP", "BRPOP", "BRPOPLPUSH", "BLMOVE", "BZPOPMIN", "BZPOPMAX"]);
const FIRST = new Set(["BLMPOP", "BZMPOP"]);
function waitOf(name: string, args: unknown[]): { at: number; ms: number } | undefined {
  const found = (at: number, unit: number) => ({ at, ms: Number(args[at]) * unit });
  if (LAST.has(name)) return found(args.length - 1, 1000);
  if (FIRST.has(name)) return found(0, 1000);
  if (name !== "XREAD" && name !== "XREADGROUP") return undefined;
  // Its options come before the streams, whose names can be anything. A
  // group's name can be too, and comes first.
  for (let at = name === "XREADGROUP" ? 3 : 0; at < args.length; at++) {
    const option = String(args[at]).toUpperCase();
    if (option === "STREAMS") return undefined;
    if (option === "BLOCK") return found(at + 1, 1);
    if (option === "COUNT") at++;
  }
  return undefined;
}

/** How many values an answer holds. */
function valuesOf(answer: unknown): number {
  if (answer === null || answer === undefined) return 0;
  if (Array.isArray(answer)) return answer.length;
  if (answer instanceof Map) return answer.size * 2;
  if (answer instanceof Set) return answer.size;
  return 1;
}

/** How long a read is asked to give up, in ms of real time, and how often. */
const PATIENCE = 5_000;
const ASK_EVERY = 10;

/** Patches ioredis's client. Throws when this version has not got what is used. */
export function instrumentIoredis({ Redis, prototype, Pipeline }: RedisModules, probe: RedisProbe): void {
  const proto = (Redis?.prototype ?? prototype) as { sendCommand?: Client["sendCommand"] } | undefined;
  const pipeline = Pipeline?.prototype as { sendCommand?: (command: Command) => unknown } | undefined;
  const { sendCommand } = proto ?? {};
  const add = pipeline?.sendCommand;
  if (!proto || !pipeline || !sendCommand || !add) throw new Error("this version sends its commands another way");

  // A pipeline sends its commands later, maybe for others as well.
  const traces = new WeakMap<Command, Trace | undefined>();
  pipeline.sendCommand = function (this: unknown, command) {
    traces.set(command, probe.trace.getStore());
    return add.call(this, command);
  };

  /** Those under way: a client sends a command again after it had to connect again. */
  const underWay = new WeakSet<Command>();
  /** The transaction that a client has open: its commands, by what is known of each. */
  const open = new WeakMap<Client, Array<Asked | undefined>>();
  /** The connections that are the probe's. */
  const helpers = new WeakSet<Client>();

  const record = (client: Client, { statement, trace, started }: Asked, answer: unknown) => {
    try {
      const { host = "localhost", port = 6379, path } = client.options;
      const database = path || `${host}:${port}`;
      probe.record({ kind: "query", database, statement, rows: valuesOf(answer), duration_ms: Math.max(0, probe.now() - started) }, trace);
    } catch {
      // Recording never breaks the service.
    }
  };

  /** Calls one of these once the command is answered, before the service hears of it. */
  const answered = (command: Command, done: (answer: unknown) => void, failed: () => void) => {
    underWay.add(command);
    const { resolve, reject } = command;
    const settle = () => {
      underWay.delete(command);
      Object.assign(command, { resolve, reject });
    };
    command.resolve = (answer) => {
      settle();
      done(answer);
      resolve.call(command, answer);
    };
    command.reject = (error) => {
      settle();
      failed();
      reject.call(command, error);
    };
  };

  /** What the service asks for with a command, or nothing if it is not the service that asks. */
  const askedBy = (client: Client, command: Command, name: string): Asked | undefined => {
    if (HOUSEKEEPING.has(name) || helpers.has(client)) return undefined;
    let keys: string[] = [];
    try {
      keys = command.getKeys().map(String);
    } catch {
      // Not a command that Redis will take, or one that ioredis does not know.
    }
    if (keys.some((key) => probe.quiet(key))) return undefined;
    const words = [name];
    const [first] = command.args;
    if (CONTAINERS.has(name) && first !== undefined) words.push(String(first).toUpperCase());
    if (name === "EVALSHA" || name === "EVAL") {
      const script = Object.entries(client.scriptsSet ?? {}).find(([, it]) => it.sha === first || it.lua === first);
      // ioredis sends the text itself where Redis may not have it yet.
      if (script) words.splice(0, 1, "EVALSHA", script[0]);
    }
    return { statement: [...words, ...keys].join(" "), trace: traces.has(command) ? traces.get(command) : probe.trace.getStore(), started: probe.now() };
  };

  /** Has Redis end a read of `client`'s that waits, as if its time was up. */
  const giveUp = async (client: Client, waits: () => boolean) => {
    const helper = client.duplicate({ keyPrefix: "", lazyConnect: false, enableReadyCheck: false, maxRetriesPerRequest: 0, retryStrategy: () => null });
    helpers.add(helper);
    // What it is asked fails too, and says why.
    helper.on("error", () => {});
    try {
      for (let left = PATIENCE; waits(); left -= ASK_EVERY) {
        if (left <= 0) throw new Error("Redis does not list its connection");
        // The one that comes from where the client's connection does.
        const clients = String(await helper.call("CLIENT", "LIST")).split("\n");
        const mine = clients.find((it) => / addr=\S*:(\d+) /.exec(it)?.[1] === String(client.stream?.localPort));
        const id = mine && /^id=(\d+) /.exec(mine)?.[1];
        // It may not have got there yet.
        if (id && waits() && Number(await helper.call("CLIENT", "UNBLOCK", id, "TIMEOUT")) === 1) return;
        await new Promise((resolve) => probe.own.setTimeout(resolve, ASK_EVERY));
      }
    } finally {
      helper.disconnect();
    }
  };

  /** Has a read wait by the clock. What it returns calls that off. */
  const onClock = (client: Client, command: Command, wait: { at: number; ms: number }, asked: Asked): (() => void) => {
    const { clock } = probe;
    // A connection by a file's path has no port to know it by.
    if (!clock || clock.released || client.options.path || !(wait.ms > 0)) return () => {};
    const { at } = wait;
    command.args[at] = "0";
    let waits = true;
    let end = () => {};
    const timer = clock.setTimeout(() => {
      end = workOf(asked);
      giveUp(client, () => waits).catch((e: unknown) => {
        end();
        process.emitWarning(`the Spul service probe could not end ${asked.statement} in time: ${String(e)}`);
      });
    }, wait.ms);
    return () => {
      waits = false;
      clock.clear(timer);
      end();
    };
  };

  const workOf = ({ statement, trace }: Asked) => probe.work.add({ kind: "message", id: `Redis: ${statement}`, ...(trace && { trace_id: trace.trace_id }) });

  const follow = (client: Client, command: Command) => {
    const name = String(command.name).toUpperCase();
    const transaction = open.get(client);
    if (TRANSACTION.has(name)) {
      if (name === "MULTI") open.set(client, []);
      else open.delete(client);
      const asked = transaction?.some(Boolean) && name === "EXEC" ? { statement: name, trace: traces.get(command) ?? probe.trace.getStore(), started: probe.now() } : undefined;
      const end = asked ? workOf(asked) : () => {};
      answered(
        command,
        (answers) => {
          end();
          // None of them happened if there are no answers.
          if (!asked || !Array.isArray(answers)) return;
          for (const [i, it] of transaction!.entries()) if (it && !(answers[i] instanceof Error)) record(client, it, answers[i]);
        },
        end,
      );
      return;
    }
    const asked = askedBy(client, command, name);
    // Its answer comes with the others', once they have all happened.
    transaction?.push(asked);
    if (!asked) return;
    const wait = transaction ? undefined : waitOf(name, command.args);
    const end = wait ? onClock(client, command, wait, asked) : SUBSCRIPTION.test(name) ? () => {} : workOf(asked);
    answered(
      command,
      (answer) => {
        end();
        if (!transaction) record(client, asked, answer);
      },
      end,
    );
  };

  proto.sendCommand = function (this: Client, command, ...rest) {
    if (!underWay.has(command)) {
      try {
        follow(this, command);
      } catch (e) {
        process.emitWarning(`the Spul service probe could not follow a command to Redis: ${String(e)}`);
      }
    }
    return sendCommand.call(this, command, ...rest);
  };
}
