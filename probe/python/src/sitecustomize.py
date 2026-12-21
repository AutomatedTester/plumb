"""Loads Plumb's service probe into a Python service, before the
application. Plumb puts this directory first on ``PYTHONPATH``; after
starting the probe, this module imports the ``sitecustomize`` the
interpreter would otherwise have found, so the service's own still runs.
See spec/probe.md, "Service probes".
"""

import importlib
import os
import sys


def _start():
    try:
        from plumb_probe import _service

        _service.start()
    except Exception as e:  # noqa: BLE001 - never stop the service from starting
        sys.stderr.write("plumb: the service probe did not start: %s\n" % e)


def _chain():
    here = os.path.dirname(os.path.abspath(__file__))
    ours = sys.modules.pop("sitecustomize", None)
    saved = list(sys.path)
    sys.path[:] = [p for p in sys.path if os.path.abspath(p or os.curdir) != here]
    try:
        importlib.import_module("sitecustomize")
    except ImportError as e:
        if e.name != "sitecustomize":
            raise
        if ours is not None:
            sys.modules["sitecustomize"] = ours
    finally:
        sys.path[:] = saved


_start()
_chain()
