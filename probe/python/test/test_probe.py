"""The Python service probe's work, trace context and sitecustomize."""

import os
import subprocess
import sys
import tempfile
import unittest

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")
sys.path.insert(0, SRC)

from plumb_probe._http import parse_traceparent  # noqa: E402
from plumb_probe._service import Work  # noqa: E402

HEADER = "00-e57fce2c132181f13b920beb08962d01-4c379aa17da9771c-01"


class WorkTest(unittest.TestCase):
    def test_work_ends_once_and_says_when_it_changed(self):
        changes = []
        work = Work([], lambda: changes.append(1))
        end = work.add({"kind": "request", "id": "GET /"})
        self.assertEqual(work.items(), [{"kind": "request", "id": "GET /"}])
        end()
        end()
        self.assertEqual(work.items(), [])
        self.assertEqual(len(changes), 2)

    def test_declared_work_named_as_periodic_is_periodic(self):
        work = Work(["sweep"], lambda: None)
        work.declare("sweep")
        work.declare("email", "order 7")
        self.assertEqual(
            work.items(),
            [{"kind": "other", "id": "sweep", "periodic": True}, {"kind": "other", "id": "email", "detail": "order 7"}],
        )
        with self.assertRaises(ValueError):
            work.declare("")


class TraceparentTest(unittest.TestCase):
    def test_reads_w3c_trace_context(self):
        t = parse_traceparent(HEADER)
        self.assertEqual((t.header, t.trace_id, t.span_id), (HEADER, "e57fce2c132181f13b920beb08962d01", "4c379aa17da9771c"))
        self.assertIsNone(parse_traceparent(None))
        self.assertIsNone(parse_traceparent("00-" + "0" * 32 + "-4c379aa17da9771c-01"))
        self.assertIsNone(parse_traceparent("00-e57fce2c132181f13b920beb08962d01-" + "0" * 16 + "-01"))
        self.assertIsNone(parse_traceparent("ff" + HEADER[2:]))
        self.assertIsNone(parse_traceparent(HEADER + "-extra"))
        self.assertEqual(parse_traceparent("01" + HEADER[2:] + "-extra").span_id, "4c379aa17da9771c")


class SitecustomizeTest(unittest.TestCase):
    def run_python(self, path, code):
        env = {k: v for k, v in os.environ.items() if not k.startswith("PLUMB_")}
        env["PYTHONPATH"] = os.pathsep.join(path)
        return subprocess.run([sys.executable, "-c", code], env=env, capture_output=True, text=True, timeout=30)

    def test_runs_the_sitecustomize_the_interpreter_would_have_found(self):
        with tempfile.TemporaryDirectory() as other:
            with open(os.path.join(other, "sitecustomize.py"), "w") as f:
                f.write("import builtins\nbuiltins.SERVICE_OWN = 'yes'\n")
            out = self.run_python([SRC, other], "import builtins, plumb_probe; print(builtins.SERVICE_OWN, plumb_probe.connected())")
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(out.stdout.strip(), "yes False")

    def test_without_the_variables_the_service_runs_unchanged(self):
        out = self.run_python([SRC], "import time, plumb_probe; print(time.time() > 1e9, plumb_probe.declare('x')())")
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(out.stdout.strip(), "True None")


if __name__ == "__main__":
    unittest.main()
