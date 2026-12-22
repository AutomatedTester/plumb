"""Loads Plumb's service probe into a Python service, before the
application. Plumb puts this directory first on ``PYTHONPATH``; after
starting the probe, this module imports the ``sitecustomize`` the
interpreter would otherwise have found, so the service's own still runs.
See spec/probe.md, "Service probes".

A launcher that puts its own directory first on ``PYTHONPATH`` and execs
the program (``opentelemetry-instrument`` does) would hide this module
from the program, so every ``exec`` keeps this directory first, and so
does the environment once the ``sitecustomize`` chained to has run: the
probe loads in the program and its children, then the launcher's
``sitecustomize`` after it.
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


def _first(path, here):
    """``path`` (a ``PYTHONPATH``) with ``here`` first, if it holds it."""
    parts = path.split(os.pathsep)
    if not any(os.path.abspath(p or os.curdir) == here for p in parts):
        return path
    rest = [p for p in parts if os.path.abspath(p or os.curdir) != here]
    return os.pathsep.join([here] + rest)


def _keep_first_across_exec():
    here = os.path.dirname(os.path.abspath(__file__))
    execv, execve = os.execv, os.execve

    def keep(env):
        try:
            path = env.get("PYTHONPATH")
            if path and _first(path, here) != path:
                env["PYTHONPATH"] = _first(path, here)
        except Exception:  # noqa: BLE001 - never stop the exec
            pass

    def execv_(path, args):
        keep(os.environ)
        return execv(path, args)

    def execve_(path, args, env):
        env = dict(env)
        keep(env)
        return execve(path, args, env)

    # os.execl, execle, execlp, execvp and execvpe all call these.
    os.execv = execv_
    os.execve = execve_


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


def _keep_first_now():
    """A sitecustomize chained to may have put its own directory first
    again (opentelemetry-instrument's does): the service's children, by
    ``subprocess`` or ``multiprocessing``, load the probe first too."""
    here = os.path.dirname(os.path.abspath(__file__))
    path = os.environ.get("PYTHONPATH")
    if path and _first(path, here) != path:
        os.environ["PYTHONPATH"] = _first(path, here)


_start()
_keep_first_across_exec()
_chain()
_keep_first_now()
