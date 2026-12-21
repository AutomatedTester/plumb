# The Node.js service probe

Plumb loads this probe into each Node.js service it starts with a probe
(`runtime = "node"` in `[services]`, see `spec/services.md`), by adding
`--import=<dist/probe.js>` to the service's `NODE_OPTIONS`. It needs no
change to the application and runs on Node.js 20.6 or later. What it does
is fixed by `spec/probe.md`, "Service probes"; `probe/conformance` checks it.

- **Connecting.** With `PLUMB_PROBE_URL`, `PLUMB_PROBE_TOKEN` and
  `PLUMB_SERVICE` set, it opens a WebSocket to the daemon, says `hello` and
  holds the application back (a top-level `await`) until the daemon answers
  `welcome`. Without them, or if the daemon cannot be reached or refuses it,
  the service runs unchanged.
- **Work.** Each request an `http` or `https` server is handling, each call
  the service has made with `http`, `https` or `fetch` and not had answered,
  each timer due now and each piece of declared work, sent as `work`
  whenever it changes.
- **Records.** Each request, when received and when answered, and each
  query run through `pg` (`Client` and `Pool`), once answered, with its
  statement, database, rows and duration. A query is work while it runs.
  `pg` is patched when the service loads it, by `require` or by `import`
  (an `import` only from Node.js 22.15, which has `module.registerHooks`).
- **The trace.** A request's `traceparent` is kept in an
  `AsyncLocalStorage` while it is served and added to every call made
  meanwhile that has none of its own.
- **The clock.** Under a virtual clock: `Date`, `performance.now`,
  `process.hrtime`, `process.uptime`, `setTimeout`, `setInterval`,
  `setImmediate` (also in `node:timers` and `timers/promises`), and
  `Math.random`, `crypto.getRandomValues` and `crypto.randomUUID`, seeded
  with the page's generator. Timers that Node.js's bundled libraries set
  for themselves, such as fetch's, stay on real time. A worker thread's
  clock, `AbortSignal.timeout` and `timers/promises`' `setInterval` are
  reported as `escaped`. If the daemon goes away, the clock is handed to
  real time: it runs on from where it was, and waiting timers run after
  what is left of their delay.

An application declares work the probe cannot see, such as a message it
waits on, with `declare`:

```js
import { declare } from "@plumb/probe-node";
const done = declare("order-email-retry");
// ...
done();
```

or, without the package, through `globalThis.__plumbService?.declare(id)`.
Both do nothing when the service runs without Plumb.

Not yet: job records (`job` in `ServiceBody`), `pg` cursors and streams,
and `http2` servers.

```sh
npm run build -w probe/node     # dist/probe.js, what Plumb loads
npm test -w probe/node          # unit tests
npm test -w probe/conformance   # the shared contract suite
```
