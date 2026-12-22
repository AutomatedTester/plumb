---
name: plumb-probe-service
description: Give a service its Plumb probe, so that runs record what it does and tests wait until it is done. Use when a run says a service has no probe, when Plumb refuses a check because nothing records what a service does, or when you add a Node.js or Python service to plumb.toml.
---

# Give a service its probe

Without a probe, Plumb sees only a service's traffic: not its queries, its
jobs or when it is done, and its clock is the real one. So checks on it are
refused, and two runs on the same inputs can differ. Plumb loads the probe
when it starts the service, whose code does not change.

The service must be in `[services]` in `plumb.toml`. What its probe sees:

| Runtime | Clock and random numbers | Requests served | Queries |
| --- | --- | --- | --- |
| Node.js 20.6 or later | yes | `http` and `https`, and so Express and the like | `pg` |
| Python 3.10 or later | yes | aiohttp, `http.server`, `wsgiref`; not ASGI servers or gunicorn | asyncpg |
| any other | no probe | | |

What it does not see, check on the `network` stream, and tell the person. Do
not change the service to suit the probe.

{{only cli}}
A session lives as long as its daemon. Start one with {{command up}} in the
background, and add `--daemon` with the address it prints to every command
below. Start it again after a change to `[world]` or to an environment
variable: it reads both once.
{{end}}

## Steps

1. **See what is missing.** Find a slice in `[slices]` that lists the
   service, and a test whose world names that slice (`slice` in
   `[[world.overrides]]`). Start a session for that test with no browser,
   and ask for something the service did:

   ```text
   {{call session.new {"test": "<test>", "client": "none"}}}
   {{call assert.history {"session": "<session>", "predicate": "once", "subject": {"stream": "service", "process": "service:<service>", "kind": "request", "phase": "received"}}}}
   {{call session.end {"session": "<session>"}}}
   ```

   {{value ErrorKind invalid_params}} with "runs without a probe" is what
   this skill fixes. If the check is answered with a pass or a fail, the
   service has its probe already: go to step 4.

2. **Turn the probe on.** In `plumb.toml`, under `[services.<service>]`, set
   `runtime` to what the service runs on, and take out `probe = false`:

   ```toml
   runtime = "python" # or "node"; "other" has no probe
   ```

   If a comment says why it is off, ask before you change it.

3. **Prove that it records.** Start a new session, which reads `[services]`
   again. Send a request that reaches the service,
   either to it or to one that calls it, then ask again:

   ```text
   {{call session.new {"test": "<test>", "client": "none"}}}
   {{call http.send {"session": "<session>", "service": "<service>", "method": "GET", "path": "/<path>"}}}
   {{call assert.history {"session": "<session>", "predicate": "once", "subject": {"stream": "service", "process": "service:<service>", "kind": "request", "phase": "received", "path": "/<path>"}}}}
   {{call session.end {"session": "<session>"}}}
   ```

   {{field assert.history outcome}} must be {{value Outcome pass}}. If it
   is not, look for its server in the table above. If the session does not
   start, see "When the probe does not load".

4. **Look for what the probe cannot see.** Read what that session recorded,
   by the {{field session.new run}} its first reply gave:

   ```text
   {{call timeline.query {"run": "<run>", "streams": ["service", "clock"]}}}
   ```

   - A `clock` event of kind `escaped` names a timer or a time source that
     stays on real time. Tell the person which. Do not hide it.
   - A job from a queue, or a message the service waits on, is missing until
     the service's code reports it. See "Work the probe cannot see".
   - Work on a schedule needs a name in `periodic` in `plumb.toml`, and the
     service has to declare it under that name. Then no test waits for it.

5. **Check that its answers are the same.** The service now runs on the
   test's clock and seeded random numbers:

   ```text
   {{call contract.check {"service": "<service>", "direction": "receiver"}}}
   ```

   {{field contract.check findings}} must be empty. A finding means that the
   service answers in another shape than the one recorded: read its
   {{field contract.check findings.line}} and fix the cause. A
   {{value ErrorKind tool_error}} saying that no tape holds an answer of the
   service's means there is nothing to check: say so and go on.

6. **Run the tests it reaches.**

   ```text
   {{call test.run {"selection": "affected"}}}
   ```

   Every item must be {{value test.run items.outcome pass}} or
   {{value test.run items.outcome skipped}}. Compared with a run from before,
   the first difference is what the probe now records, which is no
   regression. How a service is started is part of what its tapes were
   recorded from, so tapes that hold its answers are now stale. They still
   replay. Say so, and use {{skill plumb-refresh-tapes}} if the person wants
   them recorded again.

## When the probe does not load

| Plumb says | Why | Do |
| --- | --- | --- |
| "its probe never connected" | The start command drops the variable that loads the probe: `NODE_OPTIONS` for Node.js, `PYTHONPATH` for Python. `python -E` does, and so does a script that sets it again | Change `start`, or have the script add to the variable |
| the same, and `start` is fine | `PLUMB_PROBE_PYTHON` names a directory with no probe | Correct it or unset it |
| "needs the Node.js probe" or "needs the Python probe" | Plumb cannot find its probe | Set `PLUMB_PROBE_NODE` to the built `dist/probe.js`, or `PLUMB_PROBE_PYTHON` to the directory that holds `plumb_probe` |
| "exited (…) before it was ready" | The service failed, and its output is in the message. If that says the probe's file was not found, `PLUMB_PROBE_NODE` is wrong | Fix that first |

Those two variables are read where Plumb starts, not from the service's `env`.

## Work the probe cannot see

The service says when such work starts and ends. In Node.js, with no package
to install:

```ts
const plumb = globalThis.__plumbService; // undefined without Plumb
const email = plumb?.job("jobs", "order-email", id);
email?.queued(); // once the queueing is committed
await (email ? email.run(() => send(message)) : send(message));
const done = plumb?.declare("stock-feed"); // any other work
done?.(); // when it ends
```

Python has the same two in `plumb_probe`, with `async with job(...).run():`.
There the module exists only under Plumb, so import it in a `try` with a
fallback that does nothing. In both, call `queued()` only where the same
process runs the job. Otherwise the service never settles.

## Never

- Set `probe = false` to get past an error.
- Add a sleep or a retry because a service is slow to settle. Declare its work.
- Read a {{value ErrorKind tool_error}} as a pass or a fail of the service.

## Done when

The check of step 3 passes, step 5 has no findings, the tests pass, and the
change is the service's lines in `plumb.toml`, with its code only if you had
work to declare. In your report, name what escaped and which tapes are stale.
