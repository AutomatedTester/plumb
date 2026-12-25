"""Django's tasks, kept in the database and run by a worker of their own
(``django_tasks_db``, ``manage.py db_worker``).

A task is a job, queued once the transaction that queued it commits. Its
row carries the trace on to the worker, in the JSON that holds its
arguments, where the worker reads only those. A task for later is work once
it is due, and is on the clock until then.

The worker looks for tasks on real time. The queries it does that with are
its own: they are neither work nor recorded.
"""

from . import _db, _http, _jobs
from ._imports import after_import

#: The key of the trace in a task's row.
_TRACE = "spul_traceparent"


def instrument(probe):
    after_import("django_tasks_db.backend", lambda module: _instrument_backend(probe, module.DatabaseBackend))
    after_import("django_tasks_db.models", lambda module: _instrument_model(module.DBTaskResult))
    after_import("django_tasks_db.management.commands.db_worker", lambda module: _instrument_worker(probe, module.Worker))


def _instrument_backend(probe, Backend):
    enqueue = Backend.enqueue
    aenqueue = Backend.aenqueue

    def queued(result):
        task = result.task
        due = task.run_after.timestamp() * 1000.0 if task.run_after is not None else None
        _jobs.Job(probe, task.queue_name, task.name, str(result.id)).queued(due)

    def enqueue_(self, task, args, kwargs):
        from django.db import router, transaction

        from django_tasks_db.models import DBTaskResult

        result = enqueue(self, task, args, kwargs)
        transaction.on_commit(lambda: queued(result), using=router.db_for_write(DBTaskResult))
        return result

    async def aenqueue_(self, task, args, kwargs):
        # Django has no transactions in async code.
        result = await aenqueue(self, task, args, kwargs)
        queued(result)
        return result

    Backend.enqueue = enqueue_
    Backend.aenqueue = aenqueue_


def _instrument_model(Result):
    save = Result.save
    set_failed = Result.set_failed

    def save_(self, *args, **kwargs):
        t = _http.trace.get()
        if self._state.adding and t is not None:
            self.args_kwargs = {**self.args_kwargs, _TRACE: t.header}
        return save(self, *args, **kwargs)

    def set_failed_(self, error):
        self._spul_error = error
        return set_failed(self, error)

    Result.save = save_
    Result.set_failed = set_failed_


def _instrument_worker(probe, Worker):
    run = Worker.run
    run_task = Worker.run_task

    def run_(self):
        with _db.its_own():
            return run(self)

    def run_task_(self, result):
        t = _http.parse_traceparent(result.args_kwargs.get(_TRACE))
        token = _http.trace.set(t)
        try:
            with _db.its_own(False):
                running = _jobs.Job(probe, result.queue_name, result.task_name, str(result.id)).run()
                running.__enter__()
                error = None
                try:
                    run_task(self, result)
                    # The worker catches what the task raises, and says so in its row.
                    error = getattr(result, "_spul_error", None)
                except BaseException as e:
                    error = e
                    raise
                finally:
                    running.__exit__(type(error) if error else None, error, None)
        finally:
            _http.trace.reset(token)

    Worker.run = run_
    Worker.run_task = run_task_
