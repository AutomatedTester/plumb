# The Python service probe

Plumb loads this probe into each Python service it starts with a probe
(`runtime = "python"` in `[services]`, see `spec/services.md`) by putting
`src/` first on the service's `PYTHONPATH`. Its `sitecustomize.py` starts
the probe and then imports the `sitecustomize` the interpreter would
otherwise have found. It needs no change to the application and only the
standard library. What it does is fixed by `spec/probe.md`, "Service
probes"; `probe/conformance` checks it.

- **Connecting.** With `PLUMB_PROBE_URL`, `PLUMB_PROBE_TOKEN` and
  `PLUMB_SERVICE` set, it opens a WebSocket to the daemon, says `hello` and
  waits for `welcome` before the application runs. Without them, or if the
  daemon cannot be reached or refuses it, the service runs unchanged. A
  process forked after it connected (gunicorn's workers, say) connects on
  its own (`os.register_at_fork`).
- **Work.** Each request an `http.server` handler (and so `wsgiref`) or
  an aiohttp server is serving, each `http.client` call (`urllib.request`,
  `urllib3`, `requests`) or aiohttp `ClientSession` call not yet answered, each asyncio timer due now and each piece
  of declared work, sent as `work` whenever it changes.
- **Records.** Each request, when received and when answered. An aiohttp
  response the handler sends itself (a WebSocket, a stream) is answered,
  and no longer work, once its headers have gone.
- **The trace.** A request's `traceparent` is kept in a `ContextVar` while
  it is served and added to every `http.client` or aiohttp call made
  meanwhile that has none of its own. aiohttp is instrumented when it is
  imported, before or after the probe starts.
- **The clock.** Under a virtual clock: `time.time`, `time.monotonic`,
  `time.perf_counter` and their `_ns` forms, `datetime.datetime.now`,
  `utcnow` and `today`, `datetime.date.today`, the asyncio loop's clock and
  timers (`asyncio.sleep`, `call_later`, `call_at`, timeouts), and the
  `random` module and `uuid.uuid4`, seeded (a forked worker reseeds from
  the seed and which fork it is). `time.localtime`, `gmtime`, `ctime` and
  `strftime` read it when given no time. Timers aiohttp sets for itself
  (keep-alive, timeouts) run on the virtual clock but are not work and
  not counted as pending, so the service is never waiting on them. `time.sleep`, `threading.Timer`
  and uvloop keep real time and are reported as `escaped`. The standard
  library's timed waits (`queue`, `subprocess`, `selectors`,
  `socketserver`, `concurrent.futures`) keep real time, so they still end;
  an application's own loop that waits for `time.monotonic()` to pass a
  deadline does not, as nothing moves the clock but the daemon. If the
  daemon goes away, the clock is handed to real time.

An application declares work the probe cannot see with `declare`:

```python
try:
    from plumb_probe import declare
except ImportError:  # running without Plumb
    def declare(id, detail=None):
        return lambda: None

done = declare("order-email-retry")
...
done()
```

Not yet: ASGI servers, and database query and job records (`query` and
`job` in `ServiceBody`).

The tests are plain `unittest`, run with Python. Some of them serve with
aiohttp, so they run in an environment in `dist/venv` that holds the
libraries the probe instruments (`test/requirements.txt`).
`scripts/environment.py` makes it with the `python3` that runs it (which
needs its `venv` module, `python3-venv` on Debian and Ubuntu, and access
to PyPI) and, given `test`, runs the tests in it:

```sh
python3 scripts/environment.py test
# or, once it is made:
dist/venv/bin/python -m unittest discover -s test -t .
```

`package.json` only names those same commands as the `build` and `test`
scripts, because `plumb ci` finds what to build and test through the npm
workspaces. The conformance suite, which checks this probe and the Node.js
one against the same fake daemon (and serves its aiohttp service from
`dist/venv`), is TypeScript:

```sh
npm test -w probe/conformance
```
