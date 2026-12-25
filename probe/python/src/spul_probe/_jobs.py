"""Jobs on a queue, as the application reports them: the probe cannot tell
a job queue from any other table or list. A job is work from when it is
queued until it starts, here or in another process of the service (the
daemon sees that it did), and while it runs; each step is recorded in the
trace the job was queued in, which the job also runs in, so the calls it
makes carry that trace on."""

import functools
import threading

from . import _http

_lock = threading.Lock()
#: Jobs queued in this process and not started: (queue, id) -> _Waiting.
_queued = {}
#: How many runs of each job are going here: ``queued()`` for one of them
#: (the worker claimed it before the application said it was queued) adds
#: no work. Once its runs end, ``queued()`` is new work: a failed job
#: queued again for a retry.
_running = {}


def reset():
    """Forgets the jobs queued so far: a forked child's are not its own.
    Called in the child after a fork, where the lock may have been held by
    a thread that is not there, so it is made anew rather than taken."""
    global _lock, _queued, _running
    _lock = threading.Lock()
    _queued = {}
    _running = {}


def check(queue, job, id):
    """A job's queue, kind and id as strings, checked the same with or
    without Spul."""
    return _text("queue", queue), _text("kind", job), _text("id", id)


def _text(name, value):
    if isinstance(value, bool) or not isinstance(value, (str, int)):
        raise TypeError("a job's %s must be a string" % name)
    text = str(value)
    if not text:
        raise ValueError("a job's %s must not be empty" % name)
    return text


def _why(error):
    try:
        return str(error) or type(error).__name__
    except Exception:  # noqa: BLE001 - an error that cannot say what it is
        return type(error).__name__


class _Waiting:
    """A job queued here that has not started: work, or on the clock until
    it is due. ``end`` may come from another thread at any point, also
    while it is being added."""

    def __init__(self, trace):
        self.trace = trace
        self._ends = []
        self._over = False

    def add(self, end):
        """``end`` stops what now stands for the job."""
        with _lock:
            if not self._over:
                self._ends.append(end)
                return
        end()

    def end(self):
        with _lock:
            self._over = True
            ends, self._ends = self._ends, []
        for end in ends:
            end()


class Job:
    """One job: ``queued()`` once it is queued, and ``with job.run():`` (or
    ``async with``) around running it."""

    def __init__(self, probe, queue, job, id):
        self._probe = probe
        self.queue, self.job, self.id = check(queue, job, id)

    def _body(self, phase, **extra):
        return dict({"kind": "job", "phase": phase, "queue": self.queue, "job": self.job, "id": self.id}, **extra)

    def _item(self, t, queued=False):
        item = {"kind": "job", "id": "%s %s" % (self.queue, self.id), "detail": self.job}
        if queued:
            item["queued"] = True
        if t is not None:
            item["trace_id"] = t.trace_id
        return item

    def queued(self, due=None):
        """``due``, a ``Date.now`` value, is when the queue is to run it, if
        not at once: until then it is not work, but is on the clock."""
        t = _http.trace.get()
        key = (self.queue, self.id)
        with _lock:
            running = key in _running
        if not running:
            waiting = _Waiting(t)
            with _lock:
                before = _queued.get(key)
                _queued[key] = waiting
            # Added outside the lock: adding work sends it to the daemon.
            # Queued again, the latest trace is the one it runs in.
            work = functools.partial(self._probe.work.add, self._item(t, queued=True))
            later = self._probe.at(due, lambda: waiting.add(work())) if due is not None else None
            waiting.add(later or work())
            if before:
                before.end()
        self._probe.record(self._body("queued"), t)

    def run(self):
        return _Running(self)


class _Running:
    """A job running: work, in the trace it was queued in."""

    def __init__(self, job):
        self._job = job
        self._end = None
        self._token = None
        self._trace = None

    def __enter__(self):
        job = self._job
        key = (job.queue, job.id)
        with _lock:
            waiting = _queued.pop(key, None)
            _running[key] = _running.get(key, 0) + 1
        self._trace = waiting.trace if waiting else _http.trace.get()
        # The running job is work before the queued one ends, so the
        # service is never idle in between.
        self._end = job._probe.work.add(job._item(self._trace))
        if waiting:
            waiting.end()
        job._probe.record(job._body("started"), self._trace)
        self._token = _http.trace.set(self._trace)
        return self

    def __exit__(self, kind, error, tb):
        job = self._job
        try:
            _http.trace.reset(self._token)
        except ValueError:
            pass
        key = (job.queue, job.id)
        with _lock:
            left = _running.get(key, 1) - 1
            if left > 0:
                _running[key] = left
            else:
                _running.pop(key, None)
        if error is None:
            job._probe.record(job._body("finished"), self._trace)
        else:
            job._probe.record(job._body("failed", error=_why(error)), self._trace)
        self._end()
        return False

    async def __aenter__(self):
        return self.__enter__()

    async def __aexit__(self, kind, error, tb):
        return self.__exit__(kind, error, tb)


class IdleJob:
    """The job API with no daemon: it only runs the job."""

    def queued(self):
        pass

    def run(self):
        return _Idle()


class _Idle:
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        return False
