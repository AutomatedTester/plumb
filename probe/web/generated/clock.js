// Generated from probe/web/src/clock.ts by `npm run bundle -w probe/web`. Do not edit.
"use strict";
var __plumbClock = (() => {
  var __defProp = Object.defineProperty;
  var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
  var __getOwnPropNames = Object.getOwnPropertyNames;
  var __hasOwnProp = Object.prototype.hasOwnProperty;
  var __export = (target, all) => {
    for (var name in all)
      __defProp(target, name, { get: all[name], enumerable: true });
  };
  var __copyProps = (to, from, except, desc) => {
    if (from && typeof from === "object" || typeof from === "function") {
      for (let key of __getOwnPropNames(from))
        if (!__hasOwnProp.call(to, key) && key !== except)
          __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
    }
    return to;
  };
  var __toCommonJS = (mod) => __copyProps(__defProp({}, "__esModule", { value: true }), mod);

  // src/clock.ts
  var clock_exports = {};
  __export(clock_exports, {
    FRAME_MS: () => FRAME_MS,
    TIMER: () => TIMER,
    VirtualClock: () => VirtualClock,
    installClock: () => installClock,
    installClockOn: () => installClockOn,
    seededRandom: () => seededRandom
  });

  // src/probe.ts
  function probeGlobal(win) {
    const g = win;
    return g.__plumbProbe ??= {
      handlers: {},
      call(command) {
        const handle = this.handlers[command.type];
        if (!handle) throw new Error(`the probe has no handler for ${command.type}`);
        return handle(command);
      }
    };
  }
  function clockLink(win) {
    return probeGlobal(win).clock ??= {
      virtual: false,
      reasons: () => [],
      changed: () => {
      },
      mark: () => {
      }
    };
  }

  // src/clock.ts
  var TIMER = "timer";
  var FRAME_MS = 1e3 / 60;
  var NESTING_LIMIT = 5;
  var CLAMP_MS = 4;
  var MAX_DELAY_MS = 2 ** 31 - 1;
  var VirtualClock = class {
    #start;
    #hooks;
    #now;
    #timers = /* @__PURE__ */ new Map();
    #frame;
    #nextId = 1;
    #seq = 0;
    /** The nesting level of the timer running now, 0 outside timers. */
    #nesting = 0;
    #running = false;
    #advancing = false;
    #kicked = false;
    constructor(nowMs, hooks) {
      this.#start = nowMs;
      this.#now = nowMs;
      this.#hooks = hooks;
    }
    /** The clock's position, a `Date.now` value (may have a fraction). */
    get now() {
      return this.#now;
    }
    /** Milliseconds since the document's start: `performance.now()`. */
    get sinceStart() {
      return this.#now - this.#start;
    }
    /** Sets a timer; `period` makes it an interval. Returns its id. */
    setTimer(run, ms, period, idle = false) {
      const nesting = this.#nesting + 1;
      const delay = clampDelay(ms, nesting);
      const id = this.#nextId++;
      const timer = { id, due: this.#now + delay, seq: this.#seq++, nesting, idle, run };
      if (period) timer.period = delay;
      this.#timers.set(id, timer);
      if (timer.due <= this.#now) this.#kick();
      return id;
    }
    /** Clears a timer or interval (`idle` for an idle callback). */
    clearTimer(id, idle = false) {
      const timer = this.#timers.get(Number(id));
      if (!timer || timer.idle !== idle) return;
      this.#timers.delete(timer.id);
      if (timer.due <= this.#now) this.#hooks.changed();
    }
    /** Asks for the next animation frame. Returns the request's id. */
    requestFrame(cb) {
      const id = this.#nextId++;
      if (!this.#frame) {
        let index = Math.floor(this.sinceStart / FRAME_MS) + 1;
        if (this.#start + index * FRAME_MS <= this.#now) index++;
        this.#frame = { index, seq: this.#seq++, callbacks: /* @__PURE__ */ new Map() };
      }
      this.#frame.callbacks.set(id, cb);
      return id;
    }
    cancelFrame(id) {
      const frame = this.#frame;
      if (!frame) return;
      frame.callbacks.delete(Number(id));
      if (frame.callbacks.size === 0) this.#frame = void 0;
    }
    /** `timer` while a timer due now waits or runs, or an advance runs. */
    reasons() {
      const due = this.#running || this.#advancing || [...this.#timers.values()].some((t) => t.due <= this.#now);
      return due ? [TIMER] : [];
    }
    /** The clock as `clock.now` reports it; `fired` is what the command ran. */
    state(fired = 0) {
      const next = this.#next();
      return {
        now_ms: this.#now,
        fired,
        pending: this.#timers.size + (this.#frame ? 1 : 0),
        next_due_ms: next ? next.due : null
      };
    }
    /**
     * Moves the clock to `to` (a `Date.now` value), running every timer and
     * animation frame due on the way, in due order, each as a task of its
     * own with the clock at its due time. Throws for a `to` before the
     * clock's position.
     */
    async advance(to) {
      if (!(to >= this.#now)) {
        throw new Error(`cannot move the clock to ${to}: that is before its position, ${this.#now}`);
      }
      if (this.#advancing) throw new Error("the clock is already moving");
      let fired = 0;
      let next = this.#next();
      if (next && next.due <= to) {
        this.#advancing = true;
        this.#hooks.mark(TIMER);
      }
      try {
        while (next && next.due <= to) {
          if (next.due > this.#now) {
            this.#now = next.due;
            this.#hooks.moved();
          }
          next.run();
          fired++;
          await new Promise((resolve) => this.#hooks.task(resolve));
          next = this.#next();
        }
      } finally {
        this.#advancing = false;
      }
      this.#now = to;
      this.#hooks.moved();
      if (fired > 0) this.#hooks.changed();
      return this.state(fired);
    }
    /** The earliest timer or frame, and how to run it. */
    #next() {
      let first;
      for (const t of this.#timers.values()) {
        if (!first || t.due < first.due || t.due === first.due && t.seq < first.seq) first = t;
      }
      const frame = this.#frame;
      const frameDue = frame ? this.#start + frame.index * FRAME_MS : Infinity;
      if (frame && (!first || frameDue < first.due || frameDue === first.due && frame.seq < first.seq)) {
        return { due: frameDue, run: () => this.#runFrame(frame) };
      }
      return first && { due: first.due, run: () => this.#runTimer(first) };
    }
    #runTimer(timer) {
      if (timer.period === void 0) {
        this.#timers.delete(timer.id);
      } else {
        const nesting = timer.nesting + 1;
        timer.period = clampDelay(timer.period, nesting);
        timer.nesting = nesting;
        timer.due += timer.period;
        timer.seq = this.#seq++;
      }
      this.#call(timer.nesting, timer.run);
    }
    #runFrame(frame) {
      this.#frame = void 0;
      const t = frame.index * FRAME_MS;
      for (const cb of frame.callbacks.values()) this.#call(0, () => cb(t));
    }
    #call(nesting, run) {
      const outer = this.#nesting;
      this.#nesting = nesting;
      this.#running = true;
      try {
        run();
      } catch (e) {
        this.#hooks.report(e);
      } finally {
        this.#running = false;
        this.#nesting = outer;
      }
    }
    /** Runs what is due now, one timer per task, unless an advance is. */
    #kick() {
      this.#hooks.changed();
      if (this.#kicked) return;
      this.#kicked = true;
      this.#hooks.task(() => {
        this.#kicked = false;
        if (this.#advancing) return;
        const next = this.#next();
        if (next && next.due <= this.#now) {
          next.run();
          const after = this.#next();
          if (after && after.due <= this.#now) {
            this.#kick();
            return;
          }
        }
        this.#hooks.changed();
      });
    }
  };
  function clampDelay(ms, nesting) {
    let delay = Number(ms);
    if (!(delay > 0) || delay > MAX_DELAY_MS) delay = 0;
    if (nesting > NESTING_LIMIT && delay < CLAMP_MS) delay = CLAMP_MS;
    return delay;
  }
  function seededRandom(seed) {
    let x = seed >>> 0;
    const split = () => {
      x = x + 2654435769 >>> 0;
      let z = x;
      z = Math.imul(z ^ z >>> 16, 2246822507) >>> 0;
      z = Math.imul(z ^ z >>> 13, 3266489909) >>> 0;
      return (z ^ z >>> 16) >>> 0;
    };
    const s = [split(), split(), split(), split()];
    const rotl = (v, k) => (v << k | v >>> 32 - k) >>> 0;
    return () => {
      const result = Math.imul(rotl(Math.imul(s[1], 5) >>> 0, 7), 9) >>> 0;
      const t = s[1] << 9 >>> 0;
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
  function installClockOn(win, send, config, task) {
    const link = clockLink(win);
    link.native ??= {
      setTimeout: win.setTimeout.bind(win),
      requestAnimationFrame: win.requestAnimationFrame.bind(win)
    };
    const report = (e) => {
      if (win.reportError) win.reportError(e);
      else queueMicrotask(() => {
        throw e;
      });
    };
    const animations = driveAnimations(win, () => clock.now);
    const clock = new VirtualClock(config.now_ms, {
      task: task ?? messageTask(win),
      report,
      changed: () => link.changed(),
      mark: (reason) => link.mark(reason),
      moved: animations
    });
    link.virtual = true;
    link.reasons = () => {
      animations();
      return clock.reasons();
    };
    installDate(win, () => Math.floor(clock.now));
    if (win.performance) {
      Object.defineProperty(win.performance, "now", {
        value: () => clock.sinceStart,
        configurable: true,
        writable: true
      });
    }
    const handler = (cb, args) => typeof cb === "function" ? () => void cb.apply(win, args) : () => void (0, eval)(String(cb));
    win.setTimeout = (cb, ms, ...args) => clock.setTimer(handler(cb, args), ms, false);
    win.setInterval = (cb, ms, ...args) => clock.setTimer(handler(cb, args), ms, true);
    win.clearTimeout = (id) => clock.clearTimer(id);
    win.clearInterval = (id) => clock.clearTimer(id);
    win.requestAnimationFrame = (cb) => clock.requestFrame(cb);
    win.cancelAnimationFrame = (id) => clock.cancelFrame(id);
    win.requestIdleCallback = (cb) => clock.setTimer(() => cb({ didTimeout: false, timeRemaining: () => 50 }), 0, false, true);
    win.cancelIdleCallback = (id) => clock.clearTimer(id, true);
    installRandom(win, seededRandom(config.seed));
    installEscapes(win, send);
    const probe = probeGlobal(win);
    probe.handlers["clock.advance"] = (command) => clock.advance(Number(command.to_ms));
    probe.handlers["clock.now"] = () => clock.state();
    return clock;
  }
  function installClock(send, config) {
    return installClockOn(globalThis, send, config);
  }
  function messageTask(win) {
    const Channel = win.MessageChannel ?? globalThis.MessageChannel;
    const channel = new Channel();
    const queue = [];
    channel.port1.onmessage = () => queue.shift()?.();
    return (cb) => {
      queue.push(cb);
      channel.port2.postMessage(null);
    };
  }
  function installDate(win, now) {
    const NativeDate = win.Date;
    function VirtualDate(...args) {
      if (!new.target) return new NativeDate(now()).toString();
      return Reflect.construct(NativeDate, args.length === 0 ? [now()] : args, new.target);
    }
    Object.setPrototypeOf(VirtualDate, NativeDate);
    VirtualDate.prototype = NativeDate.prototype;
    Object.defineProperty(VirtualDate, "name", { value: "Date" });
    Object.defineProperty(VirtualDate, "length", { value: 7 });
    Object.defineProperty(VirtualDate, "now", { value: now, configurable: true, writable: true });
    win.Date = VirtualDate;
    const proto = win.Intl?.DateTimeFormat?.prototype;
    if (!proto) return;
    const format = Object.getOwnPropertyDescriptor(proto, "format");
    const get = format?.get;
    if (get) {
      Object.defineProperty(proto, "format", {
        ...format,
        get() {
          const f = get.call(this);
          return (d) => f(d === void 0 ? now() : d);
        }
      });
    }
    const toParts = proto.formatToParts;
    proto.formatToParts = function(d) {
      return toParts.call(this, d === void 0 ? now() : d);
    };
  }
  function installRandom(win, next) {
    win.Math.random = () => ((next() >>> 5) * 67108864 + (next() >>> 6)) / 9007199254740992;
    const crypto = win.crypto;
    if (!crypto) return;
    const fill = (bytes) => {
      for (let i = 0; i < bytes.length; i += 4) {
        const word = next();
        for (let j = 0; j < 4 && i + j < bytes.length; j++) bytes[i + j] = word >>> 8 * j & 255;
      }
    };
    const getRandomValues = crypto.getRandomValues;
    Object.defineProperty(crypto, "getRandomValues", {
      configurable: true,
      writable: true,
      value(array) {
        getRandomValues.call(crypto, array);
        if (array) fill(new Uint8Array(array.buffer, array.byteOffset, array.byteLength));
        return array;
      }
    });
    if (typeof crypto.randomUUID !== "function") return;
    Object.defineProperty(crypto, "randomUUID", {
      configurable: true,
      writable: true,
      value() {
        const b = new Uint8Array(16);
        fill(b);
        b[6] = b[6] & 15 | 64;
        b[8] = b[8] & 63 | 128;
        const hex = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
        return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
      }
    });
  }
  function installEscapes(win, send) {
    const seen = /* @__PURE__ */ new Set();
    const escaped = (api, detail) => {
      if (seen.has(api)) return;
      seen.add(api);
      send({ type: "clock.escaped", api, detail: String(detail) });
    };
    const w = win;
    for (const api of ["Worker", "SharedWorker"]) {
      const Native = w[api];
      if (typeof Native !== "function") continue;
      const Escaping = function(...args) {
        if (!new.target) throw new TypeError(`Failed to construct '${api}': Please use the 'new' operator`);
        escaped(api, args[0]);
        return Reflect.construct(Native, args, new.target);
      };
      Escaping.prototype = Native.prototype;
      Object.defineProperty(Escaping, "name", { value: api });
      w[api] = Escaping;
    }
    const container = win.navigator?.serviceWorker;
    const register = container?.register;
    if (container && typeof register === "function") {
      container.register = function(...args) {
        escaped("ServiceWorker", args[0]);
        return register.apply(this, args);
      };
    }
  }
  function driveAnimations(win, now) {
    const driven = /* @__PURE__ */ new Map();
    return () => {
      const all = win.document?.getAnimations?.();
      if (!all) return;
      for (const a of all) {
        if (a.playState !== "running") continue;
        const c0 = Number(a.currentTime ?? 0) || 0;
        a.pause();
        driven.set(a, { t0: now(), c0 });
      }
      for (const [a, { t0, c0 }] of driven) {
        if (a.playState !== "paused") {
          driven.delete(a);
          continue;
        }
        const t = c0 + (now() - t0) * a.playbackRate;
        const end = Number(a.effect?.getComputedTiming?.().endTime ?? Infinity);
        if (a.playbackRate >= 0 && t >= end || a.playbackRate < 0 && t <= 0) {
          driven.delete(a);
          a.finish();
        } else {
          a.currentTime = t;
        }
      }
    };
  }
  return __toCommonJS(clock_exports);
})();
