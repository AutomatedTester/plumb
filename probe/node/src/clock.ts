// The service's virtual clock. Under `clock = "virtual"` in `welcome`, the
// probe takes over `Date`, `performance.now`, `process.hrtime` (and
// `hrtime.bigint`), `setTimeout`, `setInterval`, `setImmediate` and
// `Math.random`, so that time moves only when the daemon sends
// `clock.advance`. See spec/probe.md, "Service probes".
//
// - A timer due at or before the clock's position, such as
//   `setTimeout(f, 0)` or `setImmediate(f)`, runs as an ordinary task on the
//   runtime's own `setImmediate`, and is the service's work until it has
//   run.
// - A timer due later waits for `clock.advance`, which runs every timer due
//   at or before `to_ms` in due order (ties in the order they were set),
//   with the clock at each one's due time, letting the event loop turn
//   after each, then leaves the clock at `to_ms`.
// - While a timer that keeps the process alive (one not `unref`ed) waits,
//   the probe keeps its connection to the daemon referenced, so a process
//   with nothing but timers left does not exit before the daemon moves the
//   clock.

/** The reply to `clock.advance` and `clock.now` (`ProbeClockState`). */
export interface ClockState {
  now_ms: number;
  fired: number;
  pending: number;
  next_due_ms: number | null;
}

/** The runtime's own time and timers, taken before the probe replaces them. */
export interface Natives {
  Date: DateConstructor;
  setImmediate: typeof setImmediate;
  clearImmediate: typeof clearImmediate;
  setTimeout: typeof setTimeout;
  clearTimeout: typeof clearTimeout;
  clearInterval: typeof clearInterval;
  random: () => number;
}

/** Takes the runtime's own time and timers. Call it before installing. */
export function natives(): Natives {
  return {
    Date: globalThis.Date,
    setImmediate: globalThis.setImmediate,
    clearImmediate: globalThis.clearImmediate,
    setTimeout: globalThis.setTimeout,
    clearTimeout: globalThis.clearTimeout,
    clearInterval: globalThis.clearInterval,
    random: Math.random,
  };
}

/** What the clock tells the rest of the probe. */
export interface ClockHooks {
  /** A due timer is waiting to run: it is work until `end` is called. */
  due(id: string): () => void;
  /** The pending timers changed, so `nextDue` may have. */
  changed(): void;
  /** Whether a waiting timer should keep the process alive. */
  keepAlive(on: boolean): void;
  /** A callback threw: report it as the runtime would. */
  error(e: unknown): void;
}

type Kind = "setTimeout" | "setInterval" | "setImmediate";

interface Timer {
  id: number;
  kind: Kind;
  due: number;
  seq: number;
  /** For an interval, its period; for a timeout, its delay. */
  delay: number;
  callback: (...args: unknown[]) => unknown;
  args: unknown[];
  ref: boolean;
  /** Waiting for `clock.advance` (in `pending`), queued to run now, or done. */
  state: "pending" | "queued" | "done";
  handle: VirtualTimer;
}

const MAX_DELAY_MS = 2 ** 31 - 1;

/**
 * What `setTimeout`, `setInterval` and `setImmediate` return under the
 * virtual clock: the methods of Node.js's own `Timeout` and `Immediate`.
 */
export class VirtualTimer {
  #clock: VirtualClock;
  #timer: () => Timer;
  constructor(clock: VirtualClock, timer: () => Timer) {
    this.#clock = clock;
    this.#timer = timer;
  }
  ref(): this {
    this.#clock.setRef(this.#timer(), true);
    return this;
  }
  unref(): this {
    this.#clock.setRef(this.#timer(), false);
    return this;
  }
  hasRef(): boolean {
    return this.#timer().ref;
  }
  refresh(): this {
    this.#clock.refresh(this.#timer());
    return this;
  }
  close(): this {
    this.#clock.clear(this);
    return this;
  }
  [Symbol.toPrimitive](): number {
    return this.#timer().id;
  }
  [Symbol.dispose](): void {
    this.#clock.clear(this);
  }
  /** Not Node.js's: the timer's id, for `clearTimeout` with a number. */
  get id(): number {
    return this.#timer().id;
  }
}

export class VirtualClock {
  /** The clock's position, a `Date.now` value. */
  now: number;
  /** Where the clock started: `performance.now()` is `now - start`. */
  readonly start: number;
  readonly random: () => number;
  #natives: Natives;
  #hooks: ClockHooks;
  #pending: Timer[] = [];
  #queued = 0;
  #byId = new Map<number, Timer>();
  #nextId = 1;
  #seq = 0;
  #refs = 0;

  constructor(nowMs: number, seed: number, natives: Natives, hooks: ClockHooks) {
    this.now = nowMs;
    this.start = nowMs;
    this.random = seededFloat(seed);
    this.#natives = natives;
    this.#hooks = hooks;
  }

  setTimeout = (callback: unknown, ms?: unknown, ...args: unknown[]): VirtualTimer =>
    this.#add("setTimeout", callback, clampDelay(ms, 0), args);

  setInterval = (callback: unknown, ms?: unknown, ...args: unknown[]): VirtualTimer =>
    this.#add("setInterval", callback, clampDelay(ms, 1), args);

  setImmediate = (callback: unknown, ...args: unknown[]): VirtualTimer =>
    this.#add("setImmediate", callback, 0, args);

  /** `clearTimeout`, `clearInterval` and `clearImmediate`, for any of them. */
  clear = (handle: unknown): void => {
    const timer =
      handle instanceof VirtualTimer
        ? this.#byId.get(handle.id)
        : typeof handle === "number" || typeof handle === "string"
          ? this.#byId.get(Number(handle))
          : undefined;
    if (!timer) {
      // One the runtime set before the clock was installed.
      if (handle != null) this.#natives.clearTimeout(handle as Parameters<typeof clearTimeout>[0]);
      return;
    }
    this.#finish(timer);
  };

  /** When the earliest timer that is not due yet falls due, or `null`. */
  nextDue(): number | null {
    return this.#pending[0]?.due ?? null;
  }

  /** The clock's state, counting `fired` timers. */
  state(fired = 0): ClockState {
    return { now_ms: this.now, fired, pending: this.#pending.length + this.#queued, next_due_ms: this.nextDue() };
  }

  /**
   * Runs every timer due at or before `to`, in due order, then leaves the
   * clock at `to`. Throws when `to` is before the clock's position.
   */
  async advance(to: number): Promise<ClockState> {
    if (!Number.isFinite(to)) throw new Error(`clock.advance needs a finite to_ms, not ${to}`);
    if (to < this.now) throw new Error(`clock.advance to ${to} is before the clock's position, ${this.now}`);
    let fired = 0;
    for (;;) {
      const timer = this.#pending[0];
      if (!timer || timer.due > to) break;
      this.#pending.shift();
      if (timer.due > this.now) this.now = timer.due;
      fired++;
      this.#run(timer);
      this.#hooks.changed();
      // Let the event loop turn, so what the callback started (promises,
      // due-now timers, I/O already waiting) runs at this time too.
      await new Promise<void>((resolve) => this.#natives.setImmediate(resolve));
    }
    this.now = to;
    this.#hooks.changed();
    return this.state(fired);
  }

  setRef(timer: Timer, on: boolean): void {
    if (timer.ref === on) return;
    timer.ref = on;
    if (timer.state === "pending") this.#countRef(on ? 1 : -1);
  }

  /** Node.js's `refresh()`: starts the delay again, even after it ran. */
  refresh(timer: Timer): void {
    if (timer.state === "queued") return;
    if (timer.state === "pending") this.#remove(timer);
    this.#byId.set(timer.id, timer);
    this.#schedule(timer, this.now + timer.delay);
  }

  #add(kind: Kind, callback: unknown, delay: number, args: unknown[]): VirtualTimer {
    if (typeof callback !== "function") {
      throw new TypeError(`The "callback" argument must be of type function. Received ${typeof callback}`);
    }
    const id = this.#nextId++;
    const timer: Timer = {
      id,
      kind,
      due: 0,
      seq: 0,
      delay,
      callback: callback as Timer["callback"],
      args,
      ref: true,
      state: "done",
      handle: undefined as unknown as VirtualTimer,
    };
    timer.handle = new VirtualTimer(this, () => timer);
    this.#byId.set(id, timer);
    this.#schedule(timer, this.now + delay);
    return timer.handle;
  }

  #schedule(timer: Timer, due: number): void {
    timer.due = due;
    timer.seq = this.#seq++;
    if (due <= this.now) {
      this.#queue(timer);
      return;
    }
    timer.state = "pending";
    const at = this.#pending.findIndex((t) => t.due > due);
    if (at < 0) this.#pending.push(timer);
    else this.#pending.splice(at, 0, timer);
    if (timer.ref) this.#countRef(1);
    this.#hooks.changed();
  }

  /** A timer due now runs as an ordinary task, and is work until it has. */
  #queue(timer: Timer): void {
    timer.state = "queued";
    this.#queued++;
    const end = this.#hooks.due(`${timer.kind}#${timer.id}`);
    const immediate = this.#natives.setImmediate(() => {
      if (timer.state !== "queued") return;
      this.#queued--;
      try {
        this.#run(timer);
      } finally {
        end();
      }
    });
    if (!timer.ref) immediate.unref();
    const finish = () => {
      this.#natives.clearImmediate(immediate);
      end();
    };
    queuedCancels.set(timer, finish);
  }

  #run(timer: Timer): void {
    queuedCancels.delete(timer);
    if (timer.kind === "setInterval") {
      timer.state = "done";
      this.#schedule(timer, timer.due + timer.delay);
    } else {
      timer.state = "done";
      this.#byId.delete(timer.id);
    }
    try {
      timer.callback.apply(timer.handle, timer.args);
    } catch (e) {
      this.#hooks.error(e);
    }
  }

  #finish(timer: Timer): void {
    if (timer.state === "pending") {
      this.#remove(timer);
      this.#hooks.changed();
    } else if (timer.state === "queued") {
      this.#queued--;
      queuedCancels.get(timer)?.();
      queuedCancels.delete(timer);
    }
    timer.state = "done";
    this.#byId.delete(timer.id);
  }

  #remove(timer: Timer): void {
    const at = this.#pending.indexOf(timer);
    if (at >= 0) this.#pending.splice(at, 1);
    if (timer.ref) this.#countRef(-1);
    timer.state = "done";
  }

  #countRef(delta: number): void {
    const before = this.#refs > 0;
    this.#refs += delta;
    const after = this.#refs > 0;
    if (before !== after) this.#hooks.keepAlive(after);
  }
}

const queuedCancels = new WeakMap<Timer, () => void>();

/** Node.js's delays: whole milliseconds, out-of-range ones read as `min`. */
function clampDelay(ms: unknown, min: number): number {
  const delay = Math.trunc(Number(ms));
  if (!(delay > 0) || delay > MAX_DELAY_MS) return min;
  return Math.max(delay, min);
}

/**
 * The page's generator (probe/web's `seededRandom`): xoshiro128** seeded
 * through splitmix32, so one seed gives the same numbers in the page and
 * in a Node.js service.
 */
export function seededRandom(seed: number): () => number {
  let x = seed >>> 0;
  const split = () => {
    x = (x + 0x9e3779b9) >>> 0;
    let z = x;
    z = Math.imul(z ^ (z >>> 16), 0x85ebca6b) >>> 0;
    z = Math.imul(z ^ (z >>> 13), 0xc2b2ae35) >>> 0;
    return (z ^ (z >>> 16)) >>> 0;
  };
  const s = [split(), split(), split(), split()] as [number, number, number, number];
  const rotl = (v: number, k: number) => ((v << k) | (v >>> (32 - k))) >>> 0;
  return () => {
    const result = Math.imul(rotl(Math.imul(s[1], 5) >>> 0, 7), 9) >>> 0;
    const t = (s[1] << 9) >>> 0;
    s[2] ^= s[0];
    s[3] ^= s[1];
    s[1] ^= s[2];
    s[0] ^= s[3];
    s[2] ^= t;
    s[3] = rotl(s[3], 11);
    s[0] >>>= 0;
    s[1] >>>= 0;
    s[2] >>>= 0;
    return result;
  };
}

/** `Math.random` from `seededRandom`, as the page's clock probe makes it. */
export function seededFloat(seed: number): () => number {
  const next = seededRandom(seed);
  return () => ((next() >>> 5) * 67108864 + (next() >>> 6)) / 9007199254740992;
}

/** A `Date` whose `now()` and argument-less constructor read `now`. */
export function virtualDate(RealDate: DateConstructor, now: () => number): DateConstructor {
  function VirtualDate(this: unknown, ...args: unknown[]): unknown {
    if (!new.target) return new RealDate(now()).toString();
    return Reflect.construct(RealDate, args.length ? args : [now()], new.target);
  }
  Object.setPrototypeOf(VirtualDate, RealDate);
  VirtualDate.prototype = RealDate.prototype;
  VirtualDate.now = () => now();
  return VirtualDate as unknown as DateConstructor;
}

/**
 * Puts the clock in place of the runtime's: globals, and the `timers`
 * module, which the caller passes so the clock stays testable.
 */
export function installClock(clock: VirtualClock, RealDate: DateConstructor, timers: Record<string, unknown>): void {
  const g = globalThis as Record<string, unknown>;
  g.Date = virtualDate(RealDate, () => clock.now);
  const perf = globalThis.performance as { now: () => number };
  perf.now = () => clock.now - clock.start;
  const hrtime = ((prev?: [number, number]) => {
    const ns = BigInt(Math.round((clock.now - clock.start) * 1e6));
    let s = Number(ns / 1_000_000_000n);
    let n = Number(ns % 1_000_000_000n);
    if (prev) {
      s -= prev[0];
      n -= prev[1];
      if (n < 0) {
        s--;
        n += 1e9;
      }
    }
    return [s, n];
  }) as NodeJS.HRTime;
  hrtime.bigint = () => BigInt(Math.round((clock.now - clock.start) * 1e6));
  process.hrtime = hrtime;
  Math.random = clock.random;
  for (const target of [g, timers]) {
    target.setTimeout = clock.setTimeout;
    target.setInterval = clock.setInterval;
    target.setImmediate = clock.setImmediate;
    target.clearTimeout = clock.clear;
    target.clearInterval = clock.clear;
    target.clearImmediate = clock.clear;
  }
}
