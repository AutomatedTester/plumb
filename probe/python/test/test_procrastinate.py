"""The Python probe with Procrastinate's jobs, queued in a web process and run
by ``procrastinate worker`` in another. Each check starts both for real,
against a Postgres server of the test's own, whose clock is the real one,
with a daemon played by the test."""

import asyncio
import json
import os
import subprocess
import sys

from .test_postgres import port  # noqa: F401 - a fixture
from .test_servers import HEADER, SRC, START, TRACE_ID, UVICORN, Daemon, Server, get, needs, until, write

pytestmark = needs("procrastinate")

MINUTES = 60_000

APP = """
import json, os, sys
import psycopg
from procrastinate import App, PsycopgConnector, RetryStrategy

URL = os.environ["DATABASE_URL"]
jobs = App(connector=PsycopgConnector(conninfo=URL))

def note(name, value):
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), name), "a") as f:
        f.write(json.dumps(value) + "\\n")

@jobs.task(retry=RetryStrategy(max_attempts=1, wait=600))
def send_receipt(order):
    from spul_probe import _clock, _db, _http
    trace = _http.trace.get()
    note("ran", [order, trace.trace_id if trace else None, _db._internal.get(), _clock.own_time.get()])
    if order.startswith("fails"):
        raise RuntimeError("the mail provider is down")

@jobs.task
async def slow(order):
    import asyncio
    await asyncio.sleep(60)

@jobs.periodic(cron="*/30 * * * *")
@jobs.task
async def tidy(timestamp):
    note("ran", ["tidy", timestamp])

async def app(scope, receive, send):
    if scope["type"] == "lifespan":
        async with jobs.open_async():
            await receive()
            await send({"type": "lifespan.startup.complete"})
            await receive()
            await send({"type": "lifespan.shutdown.complete"})
            return
    name = scope["path"][1:]
    if name.startswith("pool-"):
        await send_receipt.defer_async(order=name)
    elif name == "slow":
        await slow.defer_async(order=name)
    elif name == "many":
        await send_receipt.batch_defer_async({"order": "one"}, {"order": "two"})
    else:
        with psycopg.connect(URL) as connection:
            send_receipt.configure(connection=connection).defer(order=name)
            note("before-commit", name)
            if name == "rolled-back":
                connection.rollback()
        if name == "by-block":
            with psycopg.connect(URL, autocommit=True) as connection, connection.transaction():
                send_receipt.configure(connection=connection).defer(order="in-block")
    await send({"type": "http.response.start", "status": 200, "headers": []})
    await send({"type": "http.response.body", "body": b"ordered"})
"""


def clean(**more):
    return {**{k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}, **more}


class Shop:
    """The web process and its worker, on a database of their own."""

    def __init__(self, dir, port):
        self.dir = dir
        server = "postgresql://postgres@127.0.0.1:%d/" % port
        self.name = "shop_%d" % os.getpid()
        self.server = server + "postgres"
        self.url = server + self.name
        write(dir, app=APP)
        self.sql(self.server, "DROP DATABASE IF EXISTS " + self.name)
        self.sql(self.server, "CREATE DATABASE " + self.name)
        schema = [sys.executable, "-m", "procrastinate", "--app", "app.jobs", "schema", "--apply"]
        subprocess.run(schema, cwd=dir, check=True, env=clean(DATABASE_URL=self.url), capture_output=True)

    def sql(self, url, statement):
        import psycopg

        with psycopg.connect(url, autocommit=True) as connection:
            cursor = connection.execute(statement)
            return cursor.fetchall() if cursor.description else None

    async def __aenter__(self):
        os.environ["DATABASE_URL"] = self.url
        self.daemon = await Daemon().__aenter__()
        self.web = await Server(self.daemon, self.dir, *UVICORN).__aenter__()
        env = clean(PYTHONPATH=SRC, SPUL_PROBE_URL=self.daemon.url, SPUL_PROBE_TOKEN="t", SPUL_SERVICE="shop")
        self.log = open(self.dir / "worker.txt", "w")
        args = [sys.executable, "-m", "procrastinate", "--app", "app.jobs", "worker"]
        self.worker = subprocess.Popen(args, cwd=self.dir, env=env, stdout=self.log, stderr=self.log)
        await until(lambda: len(self.daemon.processes) == 2, "the worker to connect")
        return self

    async def __aexit__(self, *exc):
        self.worker.kill()
        self.worker.wait()
        self.log.close()
        await self.web.__aexit__()
        await self.daemon.__aexit__()
        self.sql(self.server, "DROP DATABASE %s WITH (FORCE)" % self.name)
        del os.environ["DATABASE_URL"]

    async def order(self, name):
        assert (await get(self.web.url, "/" + name, traceparent=HEADER))[0] == 200, self.web.output()

    def records(self, which=(0, 1)):
        return [m for i in which for m in self.daemon.processes[i].messages if m["type"] == "record"]

    def jobs(self, job="app.send_receipt"):
        """The jobs' records, as (process, phase, error, trace), in each process's order."""
        return [
            (which, m["body"]["phase"], m["body"].get("error"), m["origin"].get("trace_id"))
            for i, which in enumerate(("web", "worker"))
            for m in self.records([i])
            if m["body"]["kind"] == "job" and m["body"]["job"] == job
        ]

    def ran(self):
        file = self.dir / "ran"
        return [json.loads(line) for line in file.read_text().splitlines()] if file.exists() else []


def test_a_job_runs_in_the_trace_of_the_request_that_queued_it(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            for count, name in enumerate(["sent", "pool-sent"], 1):
                await shop.order(name)
                await until(lambda: len(shop.jobs()) == 3 * count, "the records of " + name)
            assert sorted(shop.jobs()) == [
                *[("web", "queued", None, TRACE_ID)] * 2,
                *[("worker", "finished", None, TRACE_ID)] * 2,
                *[("worker", "started", None, TRACE_ID)] * 2,
            ]
            assert shop.ran() == [["sent", TRACE_ID, False, False], ["pool-sent", TRACE_ID, False, False]]
            web, worker = shop.daemon.processes
            queued = next(i for m in web.messages if m["type"] == "work" for i in m["items"] if i["kind"] == "job")
            ran = next(i for m in worker.messages if m["type"] == "work" for i in m["items"] if i["kind"] == "job")
            assert queued == {**ran, "queued": True}
            assert ran == {"kind": "job", "id": "default 1", "detail": "app.send_receipt", "trace_id": TRACE_ID}
            await until(lambda: worker.work() == [], "the worker to be idle")
            # It looks for jobs, and says it is alive, by itself.
            assert worker.due() is None
            assert [m["body"]["statement"] for m in shop.records([1]) if m["body"]["kind"] == "query"] == []
            assert not [m for p in (web, worker) for m in p.messages if m["type"] == "escaped"]
            # What carries the trace is the probe's own.
            await shop.order("many")
            await until(lambda: len(shop.ran()) == 4, "both jobs")
            assert [run[:2] for run in shop.ran()[2:]] == [["one", TRACE_ID], ["two", TRACE_ID]]

    asyncio.run(main())


def test_a_job_that_fails_is_tried_again_when_the_clock_says_so(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            worker = shop.daemon.processes[1]
            await shop.order("fails")
            await until(lambda: len(shop.jobs()) == 4, "the first try's records")
            down = "the mail provider is down"
            assert shop.jobs()[1:] == [
                ("worker", "started", None, TRACE_ID),
                ("worker", "failed", down, TRACE_ID),
                ("worker", "queued", None, TRACE_ID),
            ]
            dues = [m["body"].get("due_ms") for m in shop.records() if m["body"].get("phase") == "queued"]
            assert dues == [None, START + 10 * MINUTES]
            await until(lambda: worker.work() == [], "the worker to be idle")
            # The database's own clock is long past it.
            await shop.order("sent")
            await until(lambda: ["sent"] in [run[:1] for run in shop.ran()], "a job that is due")
            await shop.daemon.advance(START + 10 * MINUTES - 1)
            await asyncio.sleep(0.5)
            assert len(shop.ran()) == 2
            await shop.daemon.advance(START + 10 * MINUTES)
            await until(lambda: len(shop.ran()) == 3, "the second try", timeout=3)
            await until(lambda: shop.jobs()[-1][:3] == ("worker", "failed", down), "its record")
            await until(lambda: worker.work() == [], "the worker to be idle")
            assert shop.sql(shop.url, "SELECT status::text FROM procrastinate_jobs ORDER BY id") == [("failed",), ("succeeded",)]

    asyncio.run(main())


def test_a_job_is_queued_once_its_transaction_commits(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            await shop.order("rolled-back")
            await shop.order("by-block")
            await until(lambda: len(shop.jobs()) == 6, "the records")
            assert sorted(run[0] for run in shop.ran()) == ["by-block", "in-block"]
            # The daemon sees that the worker ran them.
            assert len(shop.daemon.processes[0].work()) == 2

    asyncio.run(main())


def test_a_periodic_job_runs_when_the_clock_passes_its_time(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            worker = shop.daemon.processes[1]
            await shop.order("sent")
            await until(lambda: len(shop.jobs()) == 3, "the worker to run")
            assert worker.due() is None
            assert shop.jobs("app.tidy") == []
            await shop.daemon.advance(START + 31 * MINUTES)
            await until(lambda: len(shop.jobs("app.tidy")) == 3, "the periodic job", timeout=3)
            assert [run for run in shop.ran() if run[0] == "tidy"] == [["tidy", START // 1000 + 30 * 60]]
            # A timer of the job's own is the service's.
            await shop.order("slow")
            await until(lambda: worker.due() == START + 32 * MINUTES, "the job's timer")

    asyncio.run(main())
