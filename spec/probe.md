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

## Service probes

A service probe runs inside a service (see [`services.md`](services.md)),
loaded at start-up with no change to the application: Node.js through
`--import`, Python through a `.pth` hook. Probes for different languages
follow this one contract, and one conformance suite checks each. The
messages are `ServiceProbeMessage` (probe to daemon) and
`ServiceProbeCommand` (daemon to probe).

### Connecting

The probe connects outward and never opens a port. Plumb starts the
service with three variables (`ServiceProbeEnv`):

- `PLUMB_PROBE_URL`: the daemon's WebSocket URL for service probes;
- `PLUMB_PROBE_TOKEN`: a token the daemon signed for this session and this
  service, which admits the probe once;
- `PLUMB_SERVICE`: the service's name in `[services]`.

Each message is one JSON text frame. The probe's first message is `hello`,
with the token, the service's name, its runtime, its process id and the
probe's own name and version. The daemon answers `welcome` with the
session, the world's clock (`virtual` or `real`), the clock's position as
a `Date.now` value and the seed, or closes the connection when the token
is wrong, used already or for another service. A probe that cannot
connect, or whose variables are missing, leaves the service running
unchanged and reports nothing: the daemon then treats the service as one
without a probe.

### What the probe reports

- `work`: the service's pending work (`ServiceWork`), sent whenever it
  changes, and once at once after `welcome`. Each item is a request it is
  handling, a job queued or running, a timer due at or before the clock's
  position that has not finished, a message sent and not yet acknowledged,
  or work the application declared. The service is idle when `items` is
  empty; declared periodic work is marked `periodic` and never keeps it
  busy. `next_due_ms` is when the earliest timer not yet due falls due.
  The daemon settles an action when the client and every service in the
  slice are idle, and cross-checks each probe's claim against its own count
  of the service's traffic still open in the world.
- `record`: something the service did, for the service stream: a request
  received or answered, a query, a job's step (`ServiceBody`), with its
  origin. The probe takes the trace from the `traceparent` header of the
  request it serves.
- `escaped`: a time source, thread or native extension the probe could not
  take over, once per kind. The daemon records it on the clock stream and
  declares it as nondeterminism.
- `log`: as in the page.

### What the daemon asks

- `clock.advance` with `to_ms` runs every timer due at or before `to_ms`
  in due order, then leaves the clock there, as in the page; `clock.now`
  reads the clock. Both are answered by a `reply` with the same `id` and a
  `ProbeClockState`. The daemon moves every service's clock and the
  page's to the same position, the services first, and settles after.
- Under a virtual clock the probe takes over the runtime's clock and
  timers (in Node.js `Date`, timers and `performance.now`; in Python
  `time` and the asyncio loop's clock and timers) and seeds its random
  numbers with `seed`, as the page's clock probe does. Under a real clock
  it takes nothing over and only reports.
- A `reply` with `error` instead of `result` is a tool error, never a pass
  or a fail.

## Changing it

The channel name and the global's name are fixed, as are the service
probe's variables. Adding a command means adding a `ProbeCommand` or
`ServiceProbeCommand` variant and its reply shape here and in the schema,
in a contract pull request. Command types are names like `hitTest` or, for a
family of commands, dotted names like `clock.advance`.
