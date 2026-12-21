"""Jobs on a queue, as the application reports them: the probe cannot tell
a job queue from any other table or list. A job is work from when it is
queued until it starts, and while it runs; each step is recorded in the
trace the job was queued in, which the job also runs in, so the calls it
makes carry that trace on."""

import threading

from . import _http

_lock = threading.Lock()
#: Jobs queued in this process and not started: (queue, id) -> (end, trace).
_queued = {}


def reset():
    """Forgets the jobs queued so far (a forked child's are not its own)."""
    with _lock:
        _queued.clear()


def _text(name, value):
    if not isinstance(value, (str, int)):
        raise TypeError("a job's %s must be a string" % name)
    text = str(value)
    if not text:
        raise ValueError("a job's %s must not be empty" % name)
    return text


def _why(error):
    return str(error) or type(error).__name__


class Job:
    """One job: ``queued()`` once it is queued, and ``with job.run():`` (or
    ``async with``) around running it."""

    def __init__(self, probe, queue, job, id):
        self._probe = probe
        self.queue = _text("queue", queue)
        self.job = _text("kind", job)
        self.id = _text("id", id)

    def _body(self, phase, **extra):
        return dict({"kind": "job", "phase": phase, "queue": self.queue, "job": self.job, "id": self.id}, **extra)

    def _item(self, t):
        item = {"kind": "job", "id": "%s %s" % (self.queue, self.id), "detail": self.job}
        if t is not None:
            item["trace_id"] = t.trace_id
        return item

    def queued(self):
        t = _http.trace.get()
        with _lock:
            if (self.queue, self.id) not in _queued:
                _queued[(self.queue, self.id)] = (self._probe.work.add(self._item(t)), t)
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
        with _lock:
            waiting = _queued.pop((job.queue, job.id), None)
        self._trace = waiting[1] if waiting else _http.trace.get()
        # The running job is work before the queued one ends, so the
        # service is never idle in between.
        self._end = job._probe.work.add(job._item(self._trace))
        if waiting:
            waiting[0]()
        job._probe.record(job._body("started"), self._trace)
        self._token = _http.trace.set(self._trace)
        return self

    def __exit__(self, kind, error, tb):
        job = self._job
        try:
            _http.trace.reset(self._token)
        except ValueError:
            pass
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
