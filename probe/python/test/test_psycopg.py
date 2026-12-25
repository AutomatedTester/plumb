"""The Python probe records the queries psycopg runs, for sync and async
cursors, whichever way they bind their parameters. Each check runs in a
fresh interpreter, as in test_install, with psycopg's own cursors and
nothing behind them: the conformance suite runs them against a real
Postgres."""

import json
import os
import subprocess
import sys
import textwrap

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import json, sys
sys.path.insert(0, %r)
from spul_probe import _db, _http, _service
import psycopg
from psycopg import sql
from psycopg._cursor_base import BaseCursor

class Probe:
    def __init__(self):
        self.records = []
        self.clock = 0.0
        self.work = _service.Work([], lambda: None)
        self.busy = []
    def record(self, body, t):
        self.records.append((body, t.trace_id if t else None))
    def now(self):
        return self.clock

class PGconn:
    _encoding = "utf-8"

class Info:
    dbname = "shop"
    encoding = "utf-8"

class Connection:
    info = Info()
    adapters = psycopg.adapters
    pgconn = PGconn()

# What the server would do: the cursors' own steps, less the network.
def _execute_gen(self, query, params=None, *, prepare=None, binary=None):
    probe.busy.append(probe.work.items())
    probe.clock += 3
    yield "waiting for the server"
    if query == "fails":
        raise psycopg.OperationalError("gone")
    self._rowcount = 2

def _executemany_gen(self, query, params_seq, returning):
    yield from _execute_gen(self, query)
    self._rowcount = len(list(params_seq))

BaseCursor._execute_gen = _execute_gen
BaseCursor._executemany_gen_pipeline = _executemany_gen
BaseCursor._executemany_gen_no_pipeline = _executemany_gen
probe = Probe()
_db.instrument_psycopg(probe)

def cursor(kind):
    c = kind.__new__(kind)
    c._conn = Connection()
    c._rowcount = -1
    return c

def execute(kind, *args, **kwargs):
    list(cursor(kind)._execute_gen(*args, **kwargs))
    return probe.records[-1][0]["statement"]
""" % SRC


def run(code):
    """Runs ``code`` after the prelude; returns the JSON it prints."""
    out = subprocess.run(
        [sys.executable, "-c", PRELUDE + textwrap.dedent(code)],
        capture_output=True,
        text=True,
        timeout=30,
        env={k: v for k, v in os.environ.items() if not k.startswith("SPUL_")},
    )
    if out.returncode != 0:
        raise AssertionError("the script failed:\n" + out.stderr)
    return json.loads(out.stdout)


def test_a_query_is_work_in_its_trace_until_answered_and_then_recorded():
    records, busy, left = run(
        """
        _http.trace.set(_http.parse_traceparent("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"))
        execute(psycopg.AsyncCursor, "SELECT 1")
        print(json.dumps([probe.records, probe.busy, probe.work.items()]))
        """
    )
    trace_id = "a21624277586e6a45bcb144877366f07"
    assert records == [[{"kind": "query", "database": "shop", "statement": "SELECT 1", "rows": 2, "duration_ms": 3}, trace_id]]
    assert busy == [[{"kind": "message", "id": "query shop: SELECT 1", "trace_id": trace_id}]]
    assert left == []


def test_a_statement_has_the_server_s_placeholders_however_it_binds_its_parameters():
    statements = run(
        """
        q = "SELECT  '%%', name FROM items WHERE id > %s AND id < %s"
        named = "SELECT %(a)s, %(b)s, %(a)s"
        print(json.dumps([
            execute(psycopg.Cursor, q, [1, 9]),
            # As Django binds: written into the text it sends, which would
            # make each value another statement.
            execute(psycopg.ClientCursor, q, [1, 9]),
            execute(psycopg.Cursor, named, {"a": 1, "b": 2}),
            execute(psycopg.ClientCursor, named, {"a": 1, "b": 2}),
            execute(psycopg.Cursor, b"SELECT %s", (1,)),
            execute(psycopg.RawCursor, "SELECT $1 %% 2", (1,)),
            # Without parameters nothing is a placeholder.
            execute(psycopg.Cursor, "SELECT 5 % 2"),
            execute(psycopg.Cursor, sql.SQL("SELECT {} FROM items").format(sql.Placeholder()), [1]),
        ]))
        """
    )
    assert statements == [
        "SELECT '%', name FROM items WHERE id > $1 AND id < $2",
        "SELECT '%', name FROM items WHERE id > $1 AND id < $2",
        "SELECT $1, $2, $1",
        "SELECT $1, $2, $1",
        "SELECT $1",
        "SELECT $1 %% 2",
        "SELECT 5 % 2",
        "SELECT $1 FROM items",
    ]


def test_many_executions_are_one_query_with_all_their_rows():
    records = run(
        """
        for name in ("_executemany_gen_pipeline", "_executemany_gen_no_pipeline"):
            list(getattr(cursor(psycopg.Cursor), name)("INSERT INTO items VALUES (%s)", [[1], [2], [3]], False))
        print(json.dumps(probe.records))
        """
    )
    assert [(r["statement"], r["rows"]) for r, _ in records] == 2 * [("INSERT INTO items VALUES ($1)", 3)]


def test_a_query_that_fails_is_not_recorded_nor_left_as_work():
    out = run(
        """
        try:
            execute(psycopg.Cursor, "fails")
        except psycopg.OperationalError as e:
            print(json.dumps([str(e), probe.records, probe.work.items()]))
        """
    )
    assert out == ["gone", [], []]
