// The idle signal (workstream W5).
//
// The probe tells the daemon when the page is busy and when it is idle, so
// the daemon settles on a signal instead of a sleep. The page is idle when
// nothing is pending: no fetch or XHR, no timer due, no frame requested, no
// finite animation running, no registered one-off work. Declared periodic
// work (setInterval, infinite animations, `register(work, true)`) never
// keeps it busy.
//
// Every committing input (pointerdown, keydown, wheel) is reported at once
// as busy with reason "input", before the page's own handlers run, so the
// daemon can tell the idle that follows an input from an older one.

export type IdleMessage =
  | { type: "busy"; reasons: string[] }
  | { type: "idle"; version: number };

/** The busy reason the daemon waits on after an input. */
export const INPUT = "input";

/**
 * Timers further out than this are background work (a session timeout, a
 * poll), not something a user waits for, and do not keep the page busy.
 */
export const TIMER_HORIZON_MS = 5000;

/** Tracks pending work and reports each change of busy or idle. */
export class IdleTracker {
  readonly #send: (m: IdleMessage) => void;
  readonly #version: () => number;
  readonly #defer: (cb: () => void) => void;
  readonly #work = new Map<number, string>();
  readonly #checks: Array<() => string[]> = [];
  #nextId = 1;
  #scheduled = false;
  /** What was last reported: "idle", the busy reasons, or nothing yet. */
  #last: string | undefined = "idle";

  /**
   * @param send posts a message on the probe channel
   * @param version the current tree version, sent with idle
   * @param defer runs the re-check once the page has had a chance to start
   *   any work the last change caused
   */
  constructor(
    send: (m: IdleMessage) => void,
    version: () => number,
    defer: (cb: () => void) => void,
  ) {
    this.#send = send;
    this.#version = version;
    this.#defer = defer;
  }

  /** Whether nothing is pending right now. */
  get idle(): boolean {
    return this.#reasons().length === 0;
  }

  /** Marks work as pending. Call the returned function when it ends. */
  begin(reason: string): () => void {
    const id = this.#nextId++;
    this.#work.set(id, reason);
    this.#schedule();
    return () => {
      if (this.#work.delete(id)) this.#schedule();
    };
  }

  /** Reports an input at once, then re-checks. */
  input(): void {
    this.#send({ type: "busy", reasons: [INPUT] });
    this.#last = JSON.stringify([INPUT]);
    this.#schedule();
  }

  /** App-declared work. Periodic work is ignored. */
  register(work: string, periodic: boolean): () => void {
    return periodic ? () => {} : this.begin(`work ${work}`);
  }

  /** Adds a source of reasons that is polled on every check. */
  addCheck(check: () => string[]): void {
    this.#checks.push(check);
  }

  /** Re-checks soon, for sources that cannot say when they change. */
  recheck(): void {
    this.#schedule();
  }

  /** Reports the current state on the next check even if unchanged. */
  announce(): void {
    this.#last = undefined;
    this.#schedule();
  }

  #reasons(): string[] {
    return [...this.#work.values(), ...this.#checks.flatMap((c) => c())];
  }

  #schedule(): void {
    if (this.#scheduled) return;
    this.#scheduled = true;
    this.#defer(() => {
      this.#scheduled = false;
      this.#evaluate();
    });
  }

  #evaluate(): void {
    const reasons = this.#reasons();
    const key = reasons.length > 0 ? JSON.stringify(reasons) : "idle";
    if (key === this.#last) return;
    this.#last = key;
    this.#send(
      reasons.length > 0
        ? { type: "busy", reasons }
        : { type: "idle", version: this.#version() },
    );
  }
}

/** The parts of a window the instrumentation touches. */
interface IdleWindow {
  fetch?: (input: unknown, init?: { method?: string }) => Promise<unknown>;
  XMLHttpRequest?: { prototype: XMLHttpRequest };
  setTimeout: (cb: unknown, ms?: number, ...args: unknown[]) => number;
  clearTimeout: (id: number | undefined) => void;
  requestAnimationFrame: (cb: (t: number) => void) => number;
  cancelAnimationFrame: (id: number) => void;
  addEventListener: (type: string, cb: () => void, options?: unknown) => void;
  document?: {
    readyState?: string;
    getAnimations?: () => Array<{
      playState: string;
      effect: { getComputedTiming?: () => { iterations?: number | null } } | null;
    }>;
  };
}

/** Inputs that commit something, as opposed to a bare pointer move. */
const COMMITTING_INPUTS = ["pointerdown", "keydown", "wheel"];

/**
 * Instruments a window so the tracker sees its pending work. Run it before
 * any page script, from the preload script.
 */
export function installIdle(target: Window, tracker: IdleTracker): void {
  const win = target as unknown as IdleWindow;
  const raf = win.requestAnimationFrame.bind(win);

  if (win.document?.readyState !== undefined && win.document.readyState !== "complete") {
    const end = tracker.begin("load");
    win.addEventListener("load", end, { once: true });
  }

  const fetch = win.fetch;
  if (fetch) {
    win.fetch = function (input, init) {
      const end = tracker.begin(`fetch ${describeRequest(input, init)}`);
      try {
        return fetch.call(win, input, init).then(
          (r) => {
            end();
            return r;
          },
          (e: unknown) => {
            end();
            throw e;
          },
        );
      } catch (e) {
        end();
        throw e;
      }
    };
  }

  const xhr = win.XMLHttpRequest?.prototype;
  if (xhr) {
    const open = xhr.open;
    const send = xhr.send;
    const what = new WeakMap<XMLHttpRequest, string>();
    xhr.open = function (this: XMLHttpRequest, ...args: unknown[]) {
      what.set(this, `${String(args[0]).toUpperCase()} ${String(args[1])}`);
      return (open as (...a: unknown[]) => void).apply(this, args);
    } as typeof xhr.open;
    xhr.send = function (this: XMLHttpRequest, body?: Document | XMLHttpRequestBodyInit | null) {
      const end = tracker.begin(`xhr ${what.get(this) ?? "request"}`);
      this.addEventListener("loadend", end, { once: true });
      try {
        return send.call(this, body);
      } catch (e) {
        end();
        throw e;
      }
    };
  }

  const setTimeout = win.setTimeout.bind(win);
  const clearTimeout = win.clearTimeout.bind(win);
  const timers = new Map<number, () => void>();
  win.setTimeout = (cb: unknown, ms?: number, ...args: unknown[]) => {
    const delay = Number(ms ?? 0) || 0;
    if (typeof cb !== "function" || delay > TIMER_HORIZON_MS) {
      return setTimeout(cb, ms, ...args);
    }
    const end = tracker.begin(`timer ${delay}ms`);
    const id = setTimeout(
      (...a: unknown[]) => {
        timers.delete(id);
        try {
          (cb as (...a: unknown[]) => void)(...a);
        } finally {
          end();
        }
      },
      ms,
      ...args,
    );
    timers.set(id, end);
    return id;
  };
  win.clearTimeout = (id) => {
    if (id !== undefined) {
      timers.get(id)?.();
      timers.delete(id);
    }
    clearTimeout(id);
  };

  const cancelAnimationFrame = win.cancelAnimationFrame.bind(win);
  const frames = new Map<number, () => void>();
  win.requestAnimationFrame = (cb) => {
    const end = tracker.begin("render");
    const id = raf((t) => {
      frames.delete(id);
      try {
        cb(t);
      } finally {
        end();
      }
    });
    frames.set(id, end);
    return id;
  };
  win.cancelAnimationFrame = (id) => {
    frames.get(id)?.();
    frames.delete(id);
    cancelAnimationFrame(id);
  };

  const getAnimations = win.document?.getAnimations;
  if (getAnimations) {
    tracker.addCheck(() => {
      const running = (win.document?.getAnimations?.() ?? []).some(
        (a) =>
          a.playState === "running" &&
          Number.isFinite(a.effect?.getComputedTiming?.().iterations ?? 1),
      );
      // Animations say nothing when they end: look again next frame.
      if (running) raf(() => tracker.recheck());
      return running ? ["animation"] : [];
    });
  }

  for (const type of COMMITTING_INPUTS) {
    win.addEventListener(type, () => tracker.input(), { capture: true, passive: true });
  }

  tracker.announce();
}

function describeRequest(input: unknown, init?: { method?: string }): string {
  const req = typeof input === "object" && input !== null ? (input as { method?: unknown; url?: unknown }) : {};
  const method = String(init?.method ?? req.method ?? "GET").toUpperCase();
  const url = typeof input === "string" ? input : String(req.url ?? input);
  return `${method} ${url}`;
}

/**
 * The page's tracker, wired for a real browser: it re-checks after the next
 * frame and a task, so work started by event handlers or during rendering
 * is pending by the time it looks.
 */
export function startIdle(
  target: Window,
  send: (m: IdleMessage) => void,
  version: () => number,
): IdleTracker {
  const raf = target.requestAnimationFrame.bind(target);
  const channel = new MessageChannel();
  const queue: Array<() => void> = [];
  channel.port1.onmessage = () => queue.shift()?.();
  const afterFrame = (cb: () => void) =>
    raf(() => {
      queue.push(cb);
      channel.port2.postMessage(null);
    });
  const tracker = new IdleTracker(send, version, afterFrame);
  installIdle(target, tracker);
  return tracker;
}
