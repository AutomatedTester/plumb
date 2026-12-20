# The probe contract

The probe is the script Plumb runs inside the app under test. In a web page
it builds the semantic tree (`probe/web/src/tree.ts`) and reports when the
page is idle (`probe/web/src/idle.ts`). This file fixes how the daemon and
the probe reach each other over WebDriver BiDi. The message shapes are in
[`protocol.schema.json`](protocol.schema.json); the names below are its
`$defs`.

## Installing: the preload function

The daemon installs each probe with `script.addPreloadScript`, so it runs
before any page script on every load.

- The script is a JavaScript function declaration, such as
  `(send) => { ... }`, not a bare script.
- It is called with exactly one argument, `send`: a BiDi channel value on
  the channel `plumb.probe` (`ProbeChannel`).
- Calling `send(message)` with a `ProbeMessage` delivers it to the daemon
  as a `script.message` event on that channel. The daemon reads it without
  a depth limit, so a message may nest as deeply as the tree does.
- A probe in a child frame shares the channel with the top-level page. A
  probe that sends something the daemon must not confuse with the page's,
  such as a tree diff, runs only in the top-level document.

## Calling: `globalThis.__plumbProbe`

Every probe in a page shares one hook object, `globalThis.__plumbProbe`
(`ProbeGlobal`):

```js
globalThis.__plumbProbe = {
  handlers: { /* command type -> (command) => reply */ },
  call(command) { /* dispatches on command.type */ },
  version: 1, // only while the tree probe is installed
};
```

- A probe creates the object if it is missing and adds its own handlers to
  `handlers`. It never replaces the object or another probe's handlers.
- `version`, when the tree probe is installed, is the version of the
  latest tree it built or diffed to. Other probes, such as the idle probe,
  read it to report `idle` at the right version. Only the tree probe
  writes it. Its first tree is version 1; with no tree probe installed,
  an idle probe reports version 0.
- `call(command)` takes a `ProbeCommand`, looks up
  `handlers[command.type]` and returns what the handler returns. It throws
  when there is no handler for that type.
- The daemon calls it with `script.callFunction`, passing the command as
  JSON text and awaiting the result, so a handler may return a value or a
  promise of one.
- The reply must survive `JSON.stringify`. `undefined` is read as `null`.
  Each command has one reply shape:

  | Command | Reply |
  | --- | --- |
  | `snapshot` | `ProbeSnapshot`: `{ version, root }` |
  | `hitTest` | `ProbeHitTest`: a node id, or `null` |
  | `register` | `null` |
  | `mark` | `null` |
  | `clock.advance` | `ProbeClockState`: `{ now_ms, fired, pending, next_due_ms }` |
  | `clock.now` | `ProbeClockState` |

  `hitTest`'s `x` and `y` are viewport CSS pixels, the same space as a
  `Node`'s `bounds`. `register` declares app work: periodic work is never
  waited for. The hook has no command that ends work, so non-periodic
  work registered through it keeps the page busy until the page unloads;
  the daemon sends `register` only for periodic work. Non-periodic work is
  declared by the app in the page, where it gets a function that ends it.

- A missing hook, a missing handler, a thrown error or a rejected promise
  is a tool error, never a pass or a fail.

## Busy reasons

A `busy` message lists why the page is not settled. Most reasons are free
text for people to read, such as `fetch GET /api/cart`. Four have a fixed
meaning (`ProbeBusyReason`), and the daemon's settling depends on them:

- `load`: the probe is fresh and its page has not fired `load`. The first
  message a fresh probe sends is exactly `{"type": "busy", "reasons":
  ["load"]}`, even on a page that has already loaded, so the daemon can
  tell the new page's signals from the old page's. Later `busy` messages
  may list `load` among other reasons until the load event.
- `input`: the probe has seen an input that the page has not finished
  handling. Each committing input (`pointerdown`, `keydown`, `wheel`)
  produces exactly one `busy` whose only reason is `input`, sent at once,
  before the page's own handlers run. The daemon counts these against the
  inputs it sent.
- `timer`: a timer is due at or before the clock's position and has not
  finished running. Under a virtual clock this holds only while
  `clock.advance` runs what fell due; under a real clock it covers a timer
  the event loop has not reached yet. Idle's last condition is that no
  timer is due.
- `clock`: the daemon has just called `clock.advance` in the top-level
  document. Each such call that does not fail produces exactly one `busy`
  whose only reason is `clock`, sent at once, before anything that fell
  due runs, and whether or not anything did (`to_ms` may equal the
  clock's position). The daemon settles on the idle after it, as it does
  after an input's mark. No other signal uses this reason, so a due-now
  timer's `timer` busy cannot be taken for the clock's move. Only the
  top-level document sends it: a frame's advance reports only what it
  then has pending, which reaches the daemon as a `frame …` reason. The
  daemon advances every frame before the top-level document, and settles
  after that.

## The clock probe

Under a virtual clock (`clock.mode = "virtual"` in `[world]`, see
[`world.md`](world.md)), the clock probe takes over `Date`,
`performance.now`, `setTimeout`, `setInterval`, `requestAnimationFrame`,
the animations the page drives, `Math.random` and
`crypto.getRandomValues`, so that time moves only when the daemon moves it.

- **Starting.** The daemon writes a `ProbeClockConfig`, `{ now_ms, seed }`,
  into the clock probe's preload function text, such as
  `(send) => installClock(send, {"now_ms": 946684800000, "seed": 0})`.
  `now_ms` is the clock's current position as a `Date.now` value, so a
  document loaded after the clock moved starts where the clock is. The
  daemon replaces this preload script each time the clock moves.
  `performance.now()` is 0 at the document's start. Random numbers come
  from a fixed generator seeded with `seed` in each document.
- **Due now.** A timer due at or before the clock's position, such as
  `setTimeout(f, 0)`, runs as an ordinary task without waiting for the
  clock to move, and the probe reports busy with `timer` until it has
  finished. `requestIdleCallback` callbacks are timers due now. A timer due
  later waits for `clock.advance`, and does not keep the page busy.
- **Moving.** `clock.advance` with `to_ms` runs every timer and animation
  frame due at or before `to_ms`, in due order (ties in the order they were
  scheduled), with the clock set to each one's due time while it runs, then
  leaves the clock at `to_ms`. Animation frames fall due every 1000/60 ms
  while a callback is waiting. A `to_ms` before the clock's position is a
  tool error. `clock.now` reads the clock and runs nothing. Every document
  of the page has its own probe; the daemon advances each one to the same
  `to_ms`: the frames first, in document order, then the top-level
  document last. So what a frame's advance leaves pending has been
  reported to the top-level document before its advance sends the
  `clock` mark, and the idle after the mark covers the frames too.
- **Replies.** Both reply `ProbeClockState`: the clock's position, the
  number of timers and frames this command ran, the number still pending,
  and when the earliest is due (`null` when none is).
- **What escapes.** Time the probe cannot take over, such as a worker's
  timers or the compositor's own animations, keeps running on real time.
  The probe reports each kind once per document as
  `{"type": "clock.escaped", "api": ..., "detail": ...}`, and the daemon
  records it on the clock stream and declares it as nondeterminism.

## Changing it

The channel name and the global's name are fixed. Adding a command means
adding a `ProbeCommand` variant and its reply shape here and in the schema,
in a contract pull request. Command types are names like `hitTest` or, for a
family of commands, dotted names like `clock.advance`.
