"""The Python service probe's work, trace context and sitecustomize."""

import os
import subprocess
import sys
import tempfile
import pytest

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")
sys.path.insert(0, SRC)

from plumb_probe._http import parse_traceparent  # noqa: E402
from plumb_probe._service import Work  # noqa: E402

HEADER = "00-e57fce2c132181f13b920beb08962d01-4c379aa17da9771c-01"


class TestWork:
    def test_work_ends_once_and_says_when_it_changed(self):
        changes = []
        work = Work([], lambda: changes.append(1))
        end = work.add({"kind": "request", "id": "GET /"})
        assert work.items() == [{"kind": "request", "id": "GET /"}]
        end()
        end()
        assert work.items() == []
        assert len(changes) == 2

    def test_declared_work_named_as_periodic_is_periodic(self):
        work = Work(["sweep"], lambda: None)
        work.declare("sweep")
        work.declare("email", "order 7")
        assert (
            work.items() == [{"kind": "other", "id": "sweep", "periodic": True}, {"kind": "other", "id": "email", "detail": "order 7"}]
        )
        with pytest.raises(ValueError):
            work.declare("")


def test_the_service_waits_on_a_library_timer_only_while_a_call_is_out():
    # A library's own timers (a client's timeout) are what can end a call
    # the service made; a request it is still answering waits on nothing of
    # the library's, and its keep-alive timers must not show as next due.
    work = Work(["sweep"], lambda: None)
    assert not work.waiting_on_calls()
    work.declare("sweep")
    end_request = work.add({"kind": "request", "id": "GET /now"})
    assert not work.waiting_on_calls()
    end_call = work.add({"kind": "message", "id": "GET http://127.0.0.1:1/"})
    assert work.waiting_on_calls()
    end_call()
    end_request()
    assert not work.waiting_on_calls()


class TestTraceparent:
    def test_reads_w3c_trace_context(self):
        t = parse_traceparent(HEADER)
        assert (t.header, t.trace_id, t.span_id) == (HEADER, "e57fce2c132181f13b920beb08962d01", "4c379aa17da9771c")
        assert parse_traceparent(None) is None
        assert parse_traceparent("00-" + "0" * 32 + "-4c379aa17da9771c-01") is None
        assert parse_traceparent("00-e57fce2c132181f13b920beb08962d01-" + "0" * 16 + "-01") is None
        assert parse_traceparent("ff" + HEADER[2:]) is None
        assert parse_traceparent(HEADER + "-extra") is None
        assert parse_traceparent("01" + HEADER[2:] + "-extra").span_id == "4c379aa17da9771c"


class TestSitecustomize:
    def run_python(self, path, code):
        env = {k: v for k, v in os.environ.items() if not k.startswith("PLUMB_")}
        env["PYTHONPATH"] = os.pathsep.join(path)
        return subprocess.run([sys.executable, "-c", code], env=env, capture_output=True, text=True, timeout=30)

    def test_runs_the_sitecustomize_the_interpreter_would_have_found(self):
        with tempfile.TemporaryDirectory() as other:
            with open(os.path.join(other, "sitecustomize.py"), "w") as f:
                f.write("import builtins\nbuiltins.SERVICE_OWN = 'yes'\n")
            out = self.run_python([SRC, other], "import builtins, plumb_probe; print(builtins.SERVICE_OWN, plumb_probe.connected())")
        assert out.returncode == 0, out.stderr
        assert out.stdout.strip() == "yes False"

    def test_without_the_variables_the_service_runs_unchanged(self):
        out = self.run_python([SRC], "import time, plumb_probe; print(time.time() > 1e9, plumb_probe.declare('x')())")
        assert out.returncode == 0, out.stderr
        assert out.stdout.strip() == "True None"

