---
# spul:generated sha256:5ad9446029e3b562ac87a435117ba04b4051b9491fa0a4fd9f00e742f094083f
name: spul-probe-service
description: "Give a service its Spul probe, so that runs record what it does and tests wait until it is done. Use when a run says a service has no probe, when Spul refuses a check because nothing records what a service does, or when you add a Node.js, Python or Ruby service or web framework to spul.toml."
license: Apache-2.0
---

# Give a service its probe

Without a probe, Spul sees only a service's traffic: not its queries, its
jobs or when it is done, and its clock is the real one. So checks on it are
refused, and two runs on the same inputs can differ. Spul loads the probe
when it starts the service, whose code does not change. Here it is `pricing`.

The service must be in `[services]` in `spul.toml`: `spul init` prints
the tables for the web apps it finds. Its probe sees this, and no more:

| Runtime | Requests served | Queries | Jobs |
| --- | --- | --- | --- |
| Node.js 20.6 or later | `http` and `https`, and so Next.js, Nuxt, Express and NestJS | `pg`, ioredis, node-redis | pg-boss, BullMQ |
| Python 3.10 or later | uvicorn, gunicorn and waitress, and so Django, FastAPI and Flask; aiohttp; `http.server` | asyncpg, psycopg 3 | Django's tasks in its database, Procrastinate |
| Ruby 3.3 or later | Puma, and so Rails | `pg` | Active Job's, on Solid Queue and others |
| any other | no probe | | |

A session lives as long as its daemon. Start one with `spul up` in the
background, and add `--daemon` with the address it prints to every command
below. Start it again after a change to `[world]` or to an environment
variable: it reads both once.

## Steps

1. **See what is missing.** Find a slice in `[slices]` that lists the
   service, and a test whose world names that slice (`slice` in
   `[[world.overrides]]`). Start a session for that test with no browser,
   and ask for something the service did:

   ```text
   spul session new --client none --test <test> --json
   spul assert history --predicate once --session <session> --subject '{"kind":"request","phase":"received","process":"service:pricing","stream":"service"}' --json
   spul session end --session <session> --json
   ```

   `invalid_params` with "runs without a probe" is what
   this skill fixes. If the check is answered with a pass or a fail, the
   service has its probe already: go to step 4.

2. **Turn the probe on.** In `spul.toml`, under `[services.pricing]`, set
   `runtime` to what the service runs on, and take out `probe = false`:

   ```toml
   runtime = "python" # or "node" or "ruby"; "other" has no probe
   ```

   A job runner of its own goes in `workers`, such as `[["bin/jobs"]]`.

   If a comment says why it is off, ask before you change it.

3. **Prove that it records.** Start a new session, which reads `[services]`
   again. Send a request that reaches the service, either to it or to one
   that calls it, then ask again:

   ```text
   spul session new --client none --test <test> --json
   spul http send --method GET --path '/<path>' --service pricing --session <session> --json
   spul assert history --predicate once --session <session> --subject '{"kind":"request","path":"/<path>","phase":"received","process":"service:pricing","stream":"service"}' --json
   spul session end --session <session> --json
   ```

   `outcome` must be `pass`. If it is
   not, look for its server in the table above. If the session does not start,
   see "When the probe does not load".

4. **Look for what the probe cannot see.** Read what that session recorded,
   by the `run` its first reply gave:

   ```text
   spul timeline query --run <run> --streams '["service","clock"]' --json
   ```

   - A `clock` event of kind `escaped` names what stays on real time. Tell
     the person.
   - Any other queue's job, or a message it waits on, is missing until the
     service reports it. See "Work the probe cannot see".
   - Work on a schedule needs a name in `periodic` in `spul.toml`, and the
     service has to declare it under that name. Then no test waits for it.

5. **Check that its answers are the same.** The service now runs on the
   test's clock and seeded random numbers:

   ```text
   spul contract check --direction receiver --service pricing --json
   ```

   `findings` must be empty. A finding is an answer in
   another shape than the recorded one: fix the cause its
   `findings.line` names. If no tape holds an answer
   of the service's, there is nothing to check: say so and go on.

6. **Run the tests it reaches.**

   ```text
   spul test run --selection affected --json
   ```

   Every item must be `pass` or
   `skipped`. A first difference from an
   earlier run is what the probe now records, no regression. How a service is started is part of what its tapes were
   recorded from, so tapes that hold its answers are now stale. They still
   replay. Say so, and use `spul-refresh-tapes` if the person wants
   them recorded again.

## When the probe does not load

| Spul says | Why | Do |
| --- | --- | --- |
| "its probe never connected" | The start command drops the variable that loads the probe: `NODE_OPTIONS` for Node.js, `PYTHONPATH` for Python, `RUBYOPT` for Ruby. `python -E` does, and so does a script that sets it again | Change `start`, or have the script add to the variable |
| the same, and `start` is fine | `SPUL_PROBE_PYTHON` or `SPUL_PROBE_RUBY` names a directory with no probe | Correct it or unset it |
| "needs the Node.js probe", or the Python or Ruby one | Spul cannot find its probe | Set `SPUL_PROBE_NODE` to the built `dist/probe.js`, or `SPUL_PROBE_PYTHON` or `SPUL_PROBE_RUBY` to the directory that holds `spul_probe` |
| "exited (…) before it was ready" | The service failed, and its output is in the message. If that says the probe's file was not found, `SPUL_PROBE_NODE` is wrong | Fix that first |

Those variables are read where Spul starts, not from the service's `env`.

## Work the probe cannot see

The service says when such work starts and ends. In Node.js, with no package
to install:

```ts
const spul = globalThis.__spulService; // undefined without Spul
const email = spul?.job("jobs", "order-email", id);
email?.queued(); // once the queueing is committed
await (email ? email.run(() => send(message)) : send(message));
const done = spul?.declare("stock-feed"); // any other work
done?.(); // when it ends
```

Python has the same two in `spul_probe`, with `async with job(...).run():`.
Import it in a `try`, since only Spul has it. Ruby has
`SpulProbe.job(...).run { }`. Queue and run a job by the same queue, kind and id. One that never runs never settles.

## Never

- Set `probe = false` to get past an error.
- Add a sleep or a retry because a service is slow to settle. Declare its work.
- Read a `tool_error` as a pass or a fail of the service.

## Done when

The check of step 3 passes, step 5 has no findings and the tests pass. Report
what escaped and which tapes are stale.
