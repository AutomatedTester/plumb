# The services contract

A client rarely works alone: behind it are services, a database and queues,
written in whatever languages their teams chose. This file fixes how
`plumb.toml` declares them, what Plumb gives each service when it starts
one, and how every process's events join one causal timeline. The shapes
are in [`services.schema.json`](services.schema.json) (the tables),
[`timeline.schema.json`](timeline.schema.json) (`Origin`, `ServiceBody`) and
[`protocol.schema.json`](protocol.schema.json) (the service probe's
messages); the names below are their `$defs`. How a service probe talks to
the daemon is in [`probe.md`](probe.md).

## The tables

`plumb.toml` declares services in `[services]`, named sets of them in
`[slices]` and the databases they use in `[databases]`
(`ServicesConfig`). All three are optional, and nothing changes for a
repository without them.

```toml
[services.cart]
start = ["node", "src/server.js"]
dir = "examples/checkout/cart"
runtime = "node"
port = 4001
database = "checkout"
periodic = [{ name = "order-email-retry", every_ms = 600000 }]

[services.pricing]
start = ["python", "-m", "pricing"]
dir = "examples/checkout/pricing"
runtime = "python"
port = 4002
ready = "/healthz"

[slices.checkout]
services = ["cart", "pricing"]

[databases.checkout]
engine = "postgres"
migrations = "examples/checkout/db/migrations"
```

A service (`Service`) says how to start it (`start`, a program and its
arguments run without a shell in `dir`), what it runs on (`runtime`), the
port it listens on, the database it uses, its declared periodic work and
whether it carries a probe.

| Field | Default | Means |
| --- | --- | --- |
| `start` | required | The program and its arguments. |
| `dir` | the directory of `plumb.toml` | Where `start` runs. |
| `runtime` | required | `node`, `python` or `other`: which probe Plumb loads. |
| `port` | required | The port it listens on; Plumb also sets `PORT`. |
| `ready` | none | A path Plumb polls with `GET` until it answers 2xx; without it, the service is ready once its port accepts connections. |
| `env` | none | Extra environment variables. |
| `database` | none | A key of `[databases]`; Plumb sets `DATABASE_URL`. |
| `probe` | `true` for `node` and `python`, `false` for `other` | Whether Plumb loads its service probe. |
| `periodic` | none | Work on a schedule, which settling never waits for. |

A probe is loaded with no change to the application (see
[`probe.md`](probe.md) for how): Node.js through `--import` in
`NODE_OPTIONS`, Python through a `sitecustomize` module on `PYTHONPATH`. A
probe's `hello` does not make a service ready, since the probe loads
before the application binds its port: a service is ready when `ready`
answers 2xx, or, without `ready`, when its port accepts connections. A
service with `probe = false`, or whose runtime has no probe, still runs:
its traffic passes through the world as every service's does (tapes, the
hold, faults and trace ids), it is settled on that traffic (no response is
due from it), and every run that starts it declares
`service:<name> has no probe` as nondeterminism instead of failing.
`runtime = "other"` with `probe = true` is rejected. A slice or a
service that names a service or database not declared is a tool error.

A slice (`Slice`) names the services that run for real in a test. A call to
a service outside the slice is answered by the world from fixtures and
tapes, exactly as a client's request is, so a test can run against one
service with its neighbours taped. Which slice a test runs against is part
of its world.

A database (`Database`) is a Postgres database built by applying the files
in `migrations` in name order. Plumb runs one Postgres server for a slice
and gives each service that names the database its URL.

### What Plumb sets in a service

Plumb starts each service in the slice with its `env` and these variables,
which `env` cannot set (the schema rejects them there):

| Variable | Value |
| --- | --- |
| `PORT` | The service's `port`. |
| `DATABASE_URL` | Its database's URL, when it names one. |
| `PLUMB_SERVICE_<NAME>_URL` | For each other service, the URL that reaches it through the world. `<NAME>` is the service's name upper-cased, with `-` read as `_`. |
| `PLUMB_PROBE_URL`, `PLUMB_PROBE_TOKEN`, `PLUMB_SERVICE` | For a service with a probe: where its probe connects, the token that admits it, and the service's name (`ServiceProbeEnv`, [`probe.md`](probe.md)). |
| `NODE_OPTIONS`, `PYTHONPATH` | For a service with a probe: the existing value with the probe added, so it loads before the application. |
| `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_EXPORTER_OTLP_PROTOCOL` | The daemon's OTLP receiver and `http/protobuf`, so a service that already uses OpenTelemetry sends its spans to Plumb (see "Spans from OpenTelemetry"). |

A service reaches another through `PLUMB_SERVICE_<NAME>_URL` and nothing
else, so every call between services passes through the world, whatever
language either is written in.

## One causal timeline

Every event can carry an `origin` (`Origin`): the process it happened in
and the trace it belongs to.

- `process` is `browser` for the client in a browser, `plumb` for Plumb's
  own records, and `service:<name>` for a service.
- `trace_id`, `span_id` and `parent_span_id` are W3C Trace Context ids, so
  any language's HTTP stack, and any OpenTelemetry instrumentation already
  in the service, carries them without Plumb's help.

Each user action (an event's `cause`) starts a trace. Its ids are derived,
not random, so that a run replayed with the same seed and the same causes
carries the same ids. Causes come from the client and can differ between
runs, which is why divergence never compares trace ids:

- `trace_id` is the first 32 hex digits of the SHA-256 of the UTF-8 text
  `plumb.trace.v1\n<seed>\n<cause>`, where `<seed>` is the world's seed in
  decimal (`0` by default);
- the action's own span, the parent of each request the client sends for
  the action, is the
  first 16 hex digits of the SHA-256 of `plumb.span.v1\n<seed>\n<cause>`.

With seed `0` and cause `a1` they are `e57fce2c132181f13b920beb08962d01`
and `4c379aa17da9771c`; with seed `1234` and cause `a7`,
`733fd853e598177dc98905af8c095bdc` and `5d0e85c9f2bae11e`.
`timeline::trace_context` in Rust and `traceContext` in `client/ts` compute
them.

The world adds `traceparent: 00-<trace_id>-<span_id>-01` to each request the
client sends for an action. A service probe reads it on each request the
service receives, keeps it in the runtime's async context
(`AsyncLocalStorage` in Node.js, `contextvars` in Python) and adds it to
every HTTP call the service makes while serving that request, so the
world sees each call between services with its trace. Every event the
probe records (`ServiceBody`: requests, queries and jobs) carries the
trace. Spans the services create themselves keep their own ids; only the
trace id is Plumb's. A service without a probe carries the header only if
its own instrumentation does; otherwise the world records its calls with
an origin that has no `trace_id`.

`timeline.diverge` follows the trace: when the first differing event has
an origin, the reply names its `process`, and `causes` lists the earlier
events in the same trace that differ too, down to the deepest, such as the
call to the pricing service and then the query behind it. See
[`diverge.md`](diverge.md).

### Spans from OpenTelemetry

A service that already uses OpenTelemetry exports its spans to the daemon,
which receives OTLP over HTTP at the endpoint it sets. Each span becomes a
`span` event (`SpanBody`) whose origin is the service's process and the
span's own ids. It hangs under the Plumb event in the same trace whose
span is its parent, such as the request that caused it, or else under the
trace's first event, and takes that event's `t`. A span whose trace Plumb
did not start is kept under the run's first event.

Spans are detail, not evidence. They run on real time and may be sampled,
so divergence skips them ([diverge.md](diverge.md)) and nothing settles on
them: the probe still owns control and determinism. For a service without
a probe, its spans are the only view inside it. Attribute values are
scalars; OTLP arrays and maps are kept as their JSON text.

## Browserless sessions and API tests

`session.new` with `client: "none"` (`Client`) starts a browserless
session: no browser starts, the test's slice runs in its world as it would
behind a browser, and the session's run records the same streams except
`tree` and `frame`. A browserless session has no tree, so `app.open`,
`act.perform`, `tree.get`, `assert.state`, `app.lifecycle` and
`component.mount` fail with `invalid_params`.

`http.send` (`HttpSendParams`) sends one request in at the edge of the
slice, to a named service, through the world: it is held, taped, faulted
and traced like any call between services. Plumb records it on the action
stream first (`HttpSentBody`, with the next action id as its `cause`), so
its trace id follows the rule above and every service event it leads to
carries that trace. The call answers once the whole slice has settled
after the response, so jobs the request queued have run or are waiting
on the virtual clock. Its reply is bounded like any other
([agents.md](agents.md)).

`assert.history` then checks what each service did. An `EventMatcher` on
the `service` stream names the process (`service:pricing`), the kind
(`request`, `query`, `job`), the phase, and the path, job or database:

```json
{ "predicate": "once", "subject": { "stream": "service", "process": "service:pricing", "kind": "request", "phase": "received", "path": "/quote*" } }
```

A unit test that touches time, randomness or the network runs the same
way: its runner's process loads the service probe, and a browserless
session gives it a world, a virtual clock, tapes and a timeline.

## Contracts between services

`contract.check` (`ContractCheckParams`, `ContractCheckResult`) checks a
service's contracts without running any client test, in either direction:

- `receiver`: each recorded request the service answered (tape entries
  whose provenance names it) is replayed against the service as it is
  now, starting from the world of the test that recorded it (its snapshot,
  databases included), with the service's own calls answered from that
  test's tape. Redacted headers are filled from `redact.fill`, or left out.
  Each response is compared with the recording.
- `sender`: the tests whose tapes hold calls the service made are rerun in
  their slices, and each call the service makes now is compared with the
  recorded one.

An exchange keeps its contract when the status is the same and the new
body keeps the recorded body's shape: every key the recorded JSON had is
still there with the same JSON type, and new keys are allowed. `null` on
either side matches any type; an array's items are compared with the
shape of the recorded array's first item, and an empty array on either
side matches any array. Values may differ, and redacted values compare as
equal. A body that is not JSON keeps its contract when its media type is
the same. Each exchange that breaks its contract is a `ContractFinding`
naming its tape and entry, the side that changed and the first place the
shapes differ, with both bodies by blob hash where they are not empty. A
failed check is a fail, reported before any client test runs.

## Changing it

The tables, the variables Plumb sets and the trace id rule change only in a
contract pull request, with the schema, the Rust types in
`crates/plumb-protocol` and the TypeScript types in `client/ts` together.
