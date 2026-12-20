// Generated from probe/web/src/idle.ts by `npm run bundle -w probe/web`. Do not edit.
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
// messages could not be told apart. Leaving the page is busy until the next
// page's probe takes over. A fetch stays pending until its body is read.
//
// Work re-armed from its own callback (a polling setTimeout, an animation
// loop) counts as periodic, so it cannot keep the page busy forever. Timers
// further out than TIMER_HORIZON_MS are background work too.

                         
                                       
                                      

/** The busy reason the daemon waits on after an input. */
const INPUT = "input";

/** The busy reason a fresh page starts with, until its load event. */
const LOAD = "load";

/**
 * Timers further out than this are background work (a session timeout, a
 * poll), not something a user waits for, and do not keep the page busy.
 */
const TIMER_HORIZON_MS = 5000;

/** Tracks pending work and reports each change of busy or idle. */
class IdleTracker {
           #send                          ;
           #version              ;
           #defer                          ;
           #work = new Map                ();
           #checks                        = [];
  #nextId = 1;
  #scheduled = false;
  /** What was last reported: "idle", the busy reasons, or nothing yet. */
  #last                     = "idle";

  /**
   * @param send posts a message on the probe channel
   * @param version the current tree version, sent with idle
   * @param defer runs the re-check once the page has had a chance to start
   *   any work the last change caused
   */
  constructor(
    send                          ,
    version              ,
    defer                          ,
  ) {
    this.#send = send;
    this.#version = version;
    this.#defer = defer;
  }

  /** Whether nothing is pending right now. */
  get idle()          {
    return this.#reasons().length === 0;
  }

  /** Marks work as pending. Call the returned function when it ends. */
  begin(reason        )             {
    const id = this.#nextId++;
    this.#work.set(id, reason);
    this.#schedule();
    return () => {
      if (this.#work.delete(id)) this.#schedule();
    };
  }

  /** Reports an input at once, then re-checks. */
  input()       {
    this.#send({ type: "busy", reasons: [INPUT] });
    this.#last = JSON.stringify([INPUT]);
    this.#schedule();
  }

  /**
   * Marks the page as loading, reported at once: the daemon tells a new
   * page's signals from the last page's by this mark. Call the returned
   * function on the load event.
   */
  loading()             {
    this.#send({ type: "busy", reasons: [LOAD] });
    this.#last = JSON.stringify([LOAD]);
    return this.begin(LOAD);
  }

  /** App-declared work. Periodic work is ignored. */
  register(work        , periodic         )             {
    return periodic ? () => {} : this.begin(`work ${work}`);
  }

  /** Adds a source of reasons that is polled on every check. */
  addCheck(check                )       {
    this.#checks.push(check);
  }

  /** Re-checks soon, for sources that cannot say when they change. */
  recheck()       {
    this.#schedule();
  }

  /** Reports the current state on the next check even if unchanged. */
  announce()       {
    this.#last = undefined;
    this.#schedule();
  }

  #reasons()           {
    return [...this.#work.values(), ...this.#checks.flatMap((c) => c())];
  }

  #schedule()       {
    if (this.#scheduled) return;
    this.#scheduled = true;
    this.#defer(() => {
      this.#scheduled = false;
      this.#evaluate();
    });
  }

  #evaluate()       {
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
                      
                                                                           
                                                 
                                                                       
                                                 
                                                             
                                             
                                                                              
                
              
                        
                                 
                        
                                                                                  
       
    
 

/** Inputs that commit something, as opposed to a bare pointer move. */
const COMMITTING_INPUTS = ["pointerdown", "keydown", "wheel"];

/**
 * Instruments a window so the tracker sees its pending work. Run it before
 * any page script, from the preload script.
 */
function installIdle(target        , tracker             )       {
  const win = target                         ;
  if (win.top !== undefined && win.top !== target) return;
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
          (e         ) => {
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
    const what = new WeakMap                        ();
    xhr.open = function (                      ...args           ) {
      what.set(this, `${String(args[0]).toUpperCase()} ${String(args[1])}`);
      return (open                             ).apply(this, args);
    }                   ;
    xhr.send = function (                      body                                           ) {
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
  const timers = new Map                    ();
  let inTimer = false;
  win.setTimeout = (cb         , ms         , ...args           ) => {
    const delay = Number(ms ?? 0) || 0;
    if (typeof cb !== "function" || delay > TIMER_HORIZON_MS || inTimer) {
      return setTimeout(cb, ms, ...args);
    }
    const end = tracker.begin(`timer ${delay}ms`);
    const id = setTimeout(
      (...a           ) => {
        timers.delete(id);
        inTimer = true;
        try {
          (cb                             )(...a);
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
  const frames = new Map                    ();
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
  // A pressed button or key is pending until released, so idle cannot
  // fall between pointerdown and the click, or keydown and keyup.
  const held = (press        , releases          , reason        ) => {
    let release                          ;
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
  held("scroll", ["scrollend"], "scroll");

  // The next page's probe reports from its own load.
  win.addEventListener("pagehide", () => void tracker.begin("navigation"), capture);

  tracker.announce();
}

const BODY_READERS = ["json", "text", "arrayBuffer", "blob", "formData", "bytes"];

/** Keeps a response pending while the app reads its body. */
function trackBody(response         , what        , tracker             )       {
  if (typeof response !== "object" || response === null) return;
  const r = response                           ;
  for (const name of BODY_READERS) {
    const read = r[name];
    if (typeof read !== "function") continue;
    r[name] = (...args           ) => {
      const end = tracker.begin(`read ${what}`);
      try {
        const reading = (read                                         ).apply(response, args);
        reading.then(end, end);
        return reading;
      } catch (e) {
        end();
        throw e;
      }
    };
  }
}

function describeRequest(input         , init                      )         {
  const req = typeof input === "object" && input !== null ? (input                                       ) : {};
  const method = String(init?.method ?? req.method ?? "GET").toUpperCase();
  const url = typeof input === "string" ? input : String(req.url ?? input);
  return `${method} ${url}`;
}

/**
 * The page's tracker, wired for a real browser: it re-checks after the next
 * frame and a task, so work started by event handlers or during rendering
 * is pending by the time it looks.
 */
function startIdle(
  target        ,
  send                          ,
  version              ,
)              {
  const raf = target.requestAnimationFrame.bind(target);
  const channel = new MessageChannel();
  const queue                    = [];
  channel.port1.onmessage = () => queue.shift()?.();
  const task = (cb            ) => {
    queue.push(cb);
    channel.port2.postMessage(null);
  };
  // A hidden page gets no frames: fall back to a task.
  const afterFrame = (cb            ) =>
    target.document.hidden ? task(cb) : void raf(() => task(cb));
  const tracker = new IdleTracker(send, version, afterFrame);
  installIdle(target, tracker);
  return tracker;
}
