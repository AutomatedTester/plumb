// The idle signal (workstream W5).
//
// The probe tells the daemon when the page is busy and when it is idle, so
// the daemon settles on a signal instead of a sleep. The page is idle when
// nothing is pending: no fetch or XHR, no timer due, no frame requested, no
// finite animation running, no registered one-off work. Declared periodic
// work (setInterval, infinite animations, `register(work, true)`) never
// keeps it busy.
//
// Every committing input (pointerdown, keydown, wheel) is marked at once
// with a busy whose only reason is "input", before the page's own handlers
// run. The daemon counts the marks for the inputs it sent and only accepts
// the idle after the last one. A pressed button or key stays pending until
// it is released, so the click or keyup handlers run before idle.
//
// Only the top-level document reports: frames share the channel and their
// messages could not be told apart. A frame's probe posts its committing
// inputs to the top window instead, which marks them. Leaving the page is
// busy until the next page's probe takes over. A fetch stays pending until
// its body is read. A wheel stays pending until the scroll it starts ends.
//
// Work re-armed from its own callback (a polling setTimeout, an animation
// loop) counts as periodic, so it cannot keep the page busy forever. Timers
// further out than TIMER_HORIZON_MS are background work too.

export type IdleMessage =
  | { type: "busy"; reasons: string[] }
  | { type: "idle"; version: number };

/** The busy reason the daemon waits on after an input. */
export const INPUT = "input";

/** The busy reason a fresh page starts with, until its load event. */
export const LOAD = "load";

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

  /**
   * Marks the page as loading, reported at once: the daemon tells a new
   * page's signals from the last page's by this mark. Call the returned
   * function on the load event.
   */
  loading(): () => void {
    this.#send({ type: "busy", reasons: [LOAD] });
    this.#last = JSON.stringify([LOAD]);
    return this.begin(LOAD);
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
  addEventListener: (type: string, cb: (e?: unknown) => void, options?: unknown) => void;
  top?: unknown;
  CSS?: { supports?: (property: string, value: string) => boolean };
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

/** How many quiet frames a wheel that has scrolled nothing stays pending. */
export const WHEEL_FRAMES = 2;

/** In Gecko, how many frames without a scroll event end a scroll. */
export const SCROLL_QUIET_FRAMES = 5;

/** Whether the page runs in Gecko (Firefox), which knows -moz- properties. */
function isGecko(win: IdleWindow): boolean {
  return win.CSS?.supports?.("-moz-appearance", "none") === true;
}

/** What a frame's probe posts to the top window for each committing input. */
const FORWARDED_INPUT = { plumbInput: true } as const;

function isForwardedInput(data: unknown): boolean {
  return (
    typeof data === "object" &&
    data !== null &&
    (data as Record<string, unknown>)["plumbInput"] === true
  );
}

/**
 * In a frame, which does not report on the shared channel: posts each
 * committing input to the top window, whose probe marks it. Posting works
 * across origins. Only the mark crosses over: work the frame starts (its
 * fetches, timers, frames) is not tracked, so an action in a frame settles
 * once the top-level page is quiet. A page that posts the same message adds
 * a mark, which can end a wait one input early; if the top's probe is not
 * installed (mid-navigation), the mark is lost and the wait ends not_idle.
 */
function forwardInputs(win: IdleWindow): void {
  const top = win.top as { postMessage?: (data: unknown, origin: string) => void };
  if (typeof top?.postMessage !== "function") return;
  for (const type of COMMITTING_INPUTS) {
    win.addEventListener(type, () => top.postMessage!(FORWARDED_INPUT, "*"), {
      capture: true,
      passive: true,
    });
  }
}

/**
 * Instruments a window so the tracker sees its pending work. Run it before
 * any page script, from the preload script.
 */
export function installIdle(target: Window, tracker: IdleTracker): void {
  const win = target as unknown as IdleWindow;
  if (win.top !== undefined && win.top !== target) {
    forwardInputs(win);
    return;
  }
  const raf = win.requestAnimationFrame.bind(win);

  // Every fresh probe marks its page, even one that has already loaded:
  // the daemon waits for the mark after each navigation.
  if (win.document?.readyState !== undefined) {
    const end = tracker.loading();
    if (win.document.readyState === "complete") end();
    else win.addEventListener("load", end, { once: true });
  }

  const fetch = win.fetch;
  if (fetch) {
    win.fetch = function (input, init) {
      const what = describeRequest(input, init);
      const end = tracker.begin(`fetch ${what}`);
      try {
        return fetch.call(win, input, init).then(
          (r) => {
            trackBody(r, what, tracker);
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
  let inTimer = false;
  win.setTimeout = (cb: unknown, ms?: number, ...args: unknown[]) => {
    const delay = Number(ms ?? 0) || 0;
    if (typeof cb !== "function" || delay > TIMER_HORIZON_MS || inTimer) {
      return setTimeout(cb, ms, ...args);
    }
    const end = tracker.begin(`timer ${delay}ms`);
    const id = setTimeout(
      (...a: unknown[]) => {
        timers.delete(id);
        inTimer = true;
        try {
          (cb as (...a: unknown[]) => void)(...a);
        } finally {
          inTimer = false;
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
  let inFrame = false;
  win.requestAnimationFrame = (cb) => {
    if (inFrame) return raf(cb);
    const end = tracker.begin("render");
    const id = raf((t) => {
      frames.delete(id);
      inFrame = true;
      try {
        cb(t);
      } finally {
        inFrame = false;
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

  const capture = { capture: true, passive: true };
  for (const type of COMMITTING_INPUTS) {
    win.addEventListener(type, () => tracker.input(), capture);
  }
  // A frame's probe forwards its inputs here, to be marked like ours.
  win.addEventListener(
    "message",
    (e?: unknown) => {
      const event = e as { data?: unknown; stopImmediatePropagation?: () => void } | undefined;
      if (!isForwardedInput(event?.data)) return;
      event?.stopImmediatePropagation?.();
      tracker.input();
    },
    { capture: true },
  );
  // A pressed button or key is pending until released, so idle cannot
  // fall between pointerdown and the click, or keydown and keyup.
  const held = (press: string, releases: string[], reason: string) => {
    let release: (() => void) | undefined;
    win.addEventListener(
      press,
      () => {
        release ??= tracker.begin(reason);
      },
      capture,
    );
    for (const type of releases) {
      win.addEventListener(
        type,
        () => {
          release?.();
          release = undefined;
        },
        capture,
      );
    }
  };
  held("pointerdown", ["pointerup", "pointercancel"], "pointer pressed");
  held("keydown", ["keyup"], "key pressed");
  // A scroll is pending until scrollend. Headless Firefox (no async
  // pan-zoom) sends none after a wheel scroll, so in Gecko a scroll also
  // ends once the page has gone SCROLL_QUIET_FRAMES frames without a scroll
  // event. Chrome always waits for scrollend: an app may act on it, and
  // scroll snapping starts after it. Each hold has its own watcher, so a
  // scroll that ends and starts again is not counted twice. A hidden page
  // runs no frames; there, as before, only scrollend ends a scroll.
  const quietEnds = isGecko(win);
  let scroll: { end: () => void; frames: number } | undefined;
  const endScroll = () => {
    scroll?.end();
    scroll = undefined;
  };
  const watchScroll = (held: NonNullable<typeof scroll>) => {
    if (scroll !== held) return;
    if (++held.frames >= SCROLL_QUIET_FRAMES) endScroll();
    else raf(() => watchScroll(held));
  };
  win.addEventListener(
    "scroll",
    () => {
      if (scroll) {
        scroll.frames = 0;
        return;
      }
      const held = { end: tracker.begin("scroll"), frames: 0 };
      scroll = held;
      if (quietEnds) raf(() => watchScroll(held));
    },
    capture,
  );
  win.addEventListener("scrollend", endScroll, capture);

  // A wheel is pending until the scroll it starts takes over: under load
  // the first scroll event can come frames after the wheel. A wheel that
  // scrolls nothing is let go after WHEEL_FRAMES quiet frames.
  let wheel: { end: () => void; frames: number } | undefined;
  const watchWheel = () => {
    if (!wheel) return;
    if (++wheel.frames >= WHEEL_FRAMES) {
      wheel.end();
      wheel = undefined;
    } else {
      raf(watchWheel);
    }
  };
  win.addEventListener(
    "wheel",
    () => {
      if (wheel) {
        wheel.frames = 0;
        return;
      }
      wheel = { end: tracker.begin("wheel"), frames: 0 };
      raf(watchWheel);
    },
    capture,
  );
  // Registered after the scroll hold, so "scroll" is pending before the
  // wheel lets go.
  win.addEventListener(
    "scroll",
    () => {
      wheel?.end();
      wheel = undefined;
    },
    capture,
  );

  // The next page's probe reports from its own load.
  win.addEventListener("pagehide", () => void tracker.begin("navigation"), capture);

  tracker.announce();
}

const BODY_READERS = ["json", "text", "arrayBuffer", "blob", "formData", "bytes"];

/** Keeps a response pending while the app reads its body. */
function trackBody(response: unknown, what: string, tracker: IdleTracker): void {
  if (typeof response !== "object" || response === null) return;
  const r = response as Record<string, unknown>;
  for (const name of BODY_READERS) {
    const read = r[name];
    if (typeof read !== "function") continue;
    r[name] = (...args: unknown[]) => {
      const end = tracker.begin(`read ${what}`);
      try {
        const reading = (read as (...a: unknown[]) => Promise<unknown>).apply(response, args);
        reading.then(end, end);
        return reading;
      } catch (e) {
        end();
        throw e;
      }
    };
  }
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
  const task = (cb: () => void) => {
    queue.push(cb);
    channel.port2.postMessage(null);
  };
  // A hidden page gets no frames: fall back to a task.
  const afterFrame = (cb: () => void) =>
    target.document.hidden ? task(cb) : void raf(() => task(cb));
  const tracker = new IdleTracker(send, version, afterFrame);
  installIdle(target, tracker);
  if (target.top === target || target.top === undefined) {
    const g = globalThis as { __plumbProbe?: ProbeHandlers };
    const probe = (g.__plumbProbe ??= {
      handlers: {},
      call(command: { type: string }) {
        const handle = this.handlers[command.type];
        if (!handle) throw new Error(`the probe has no handler for ${command.type}`);
        return handle(command);
      },
    } as ProbeHandlers);
    registerIdleHandlers(probe, tracker);
  }
  return tracker;
}

/** The part of `globalThis.__plumbProbe` the idle probe adds to. */
export interface ProbeHandlers {
  handlers: Record<string, (command: unknown) => unknown>;
  call?(command: { type: string }): unknown;
}

/**
 * Adds the idle probe's commands to the shared probe object: `mark` marks
 * an input the page may not have seen as one, such as a hover, and replies
 * null.
 */
export function registerIdleHandlers(probe: ProbeHandlers, tracker: IdleTracker): void {
  probe.handlers["mark"] = () => {
    tracker.input();
    return null;
  };
}
