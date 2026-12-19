import { test } from "node:test";
import assert from "node:assert/strict";
import { IdleTracker, installIdle, type IdleMessage } from "../src/idle.ts";

/** Lets queued microtasks (the tracker's re-check) run. */
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

function tracker(version = 1) {
  const sent: IdleMessage[] = [];
  const t = new IdleTracker((m) => sent.push(m), () => version, queueMicrotask);
  return { t, sent };
}

test("work that starts and ends reports busy then idle with the tree version", async () => {
  const { t, sent } = tracker(7);
  const end = t.begin("fetch GET /api/orders");
  await tick();
  end();
  await tick();
  assert.deepEqual(sent, [
    { type: "busy", reasons: ["fetch GET /api/orders"] },
    { type: "idle", version: 7 },
  ]);
});

test("every input reports busy with reason input at once, then idle", async () => {
  const { t, sent } = tracker();
  t.input();
  assert.deepEqual(sent, [{ type: "busy", reasons: ["input"] }]);
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("an input that starts work stays busy until the work ends", async () => {
  const { t, sent } = tracker();
  t.input();
  const end = t.begin("fetch POST /api/pay");
  await tick();
  assert.deepEqual(sent, [
    { type: "busy", reasons: ["input"] },
    { type: "busy", reasons: ["fetch POST /api/pay"] },
  ]);
  end();
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("all pending reasons are named together", async () => {
  const { t, sent } = tracker();
  t.begin("fetch GET /a");
  t.begin("timer 300ms");
  await tick();
  assert.deepEqual(sent, [{ type: "busy", reasons: ["fetch GET /a", "timer 300ms"] }]);
});

test("ending the same work twice is harmless", async () => {
  const { t, sent } = tracker();
  const end = t.begin("x");
  end();
  end();
  await tick();
  assert.deepEqual(sent, []);
  assert.equal(t.idle, true);
});

test("declared periodic work is ignored, one-off registered work is not", async () => {
  const { t, sent } = tracker();
  t.register("analytics-flush", true);
  await tick();
  assert.deepEqual(sent, []);
  const done = t.register("checkout-sync", false);
  await tick();
  assert.deepEqual(sent, [{ type: "busy", reasons: ["work checkout-sync"] }]);
  done();
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

/** Just enough of a window for the instrumentation. */
function fakeWindow() {
  const listeners = new Map<string, Array<() => void>>();
  const timers = new Map<number, () => void>();
  const frames = new Map<number, () => void>();
  let nextId = 1;
  let resolveFetch: (r: unknown) => void = () => {};
  const win = {
    fetch: (_input: unknown, _init?: unknown) =>
      new Promise((resolve) => {
        resolveFetch = resolve;
      }),
    setTimeout: (cb: () => void, _ms?: number) => {
      const id = nextId++;
      timers.set(id, cb);
      return id;
    },
    clearTimeout: (id: number) => {
      timers.delete(id);
    },
    requestAnimationFrame: (cb: () => void) => {
      const id = nextId++;
      frames.set(id, cb);
      return id;
    },
    cancelAnimationFrame: (id: number) => {
      frames.delete(id);
    },
    addEventListener: (type: string, cb: () => void) => {
      listeners.set(type, [...(listeners.get(type) ?? []), cb]);
    },
    document: { getAnimations: () => [] as Array<{ playState: string; effect: unknown }> },
  };
  return {
    win,
    fire: (type: string) => (listeners.get(type) ?? []).forEach((cb) => cb()),
    runTimer: (id: number) => {
      const cb = timers.get(id);
      timers.delete(id);
      cb?.();
    },
    runFrames: () => {
      const due = [...frames.values()];
      frames.clear();
      due.forEach((cb) => cb());
    },
    resolveFetch: () => resolveFetch({ ok: true }),
  };
}

function installed() {
  const w = fakeWindow();
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  return { ...w, t, sent };
}

test("a pending fetch is busy until it settles, named by method and URL", async () => {
  const p = installed();
  const pending = p.win.fetch("/api/orders", { method: "POST" });
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["fetch POST /api/orders"] }]);
  p.resolveFetch();
  await pending;
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a timer that is due is busy until it fires or is cleared", async () => {
  const p = installed();
  const a = p.win.setTimeout(() => {}, 300);
  const b = p.win.setTimeout(() => {}, 10);
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["timer 300ms", "timer 10ms"] }]);
  p.runTimer(a);
  p.win.clearTimeout(b);
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a pending animation frame is a pending render", async () => {
  const p = installed();
  p.win.requestAnimationFrame(() => {});
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["render"] }]);
  p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a committing input is seen before the page's own handlers", async () => {
  const p = installed();
  for (const type of ["pointerdown", "keydown", "wheel"]) {
    p.fire(type);
  }
  assert.equal(p.sent.filter((m) => m.type === "busy").length, 3);
  p.fire("pointermove");
  assert.equal(p.sent.filter((m) => m.type === "busy").length, 3);
});

test("a running finite animation is busy; an infinite one is periodic and ignored", async () => {
  const w = fakeWindow();
  let animations = [
    { playState: "running", effect: { getComputedTiming: () => ({ iterations: 1 }) } },
    { playState: "running", effect: { getComputedTiming: () => ({ iterations: Infinity }) } },
  ];
  w.win.document.getAnimations = () => animations;
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  t.input();
  await tick();
  assert.deepEqual(sent.at(-1), { type: "busy", reasons: ["animation"] });
  animations = [];
  w.runFrames();
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});
