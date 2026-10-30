import itertools
import threading
from collections import deque
from concurrent.futures import Future


class Task:
    _ids = itertools.count(1)

    def __init__(self, fn, args, kwargs):
        self.id = next(Task._ids)
        self.fn = fn
        self.args = args
        self.kwargs = kwargs
        self.future = Future()


class ToolQueue:
    """Runs submitted tool calls on one background worker, in submission order."""

    def __init__(self):
        self._pending = deque()
        self._cond = threading.Condition()
        self._closed = False
        self._worker = threading.Thread(target=self._run, name="toolq-worker", daemon=True)
        self._worker.start()

    def submit(self, fn, *args, **kwargs):
        """Queue fn(*args, **kwargs) and return a Future for its result."""
        task = Task(fn, args, kwargs)
        with self._cond:
            if self._closed:
                raise RuntimeError("queue is shut down")
            self._pending.append(task)
            self._cond.notify()
        return task.future

    def shutdown(self, wait=True):
        """Stop accepting tasks. Tasks already queued still run."""
        with self._cond:
            self._closed = True
            self._cond.notify_all()
        if wait:
            self._worker.join()

    def _next(self):
        with self._cond:
            while not self._pending and not self._closed:
                self._cond.wait()
            if self._pending:
                return self._pending.popleft()
            return None

    def _run(self):
        while True:
            task = self._next()
            if task is None:
                return
            _execute(task)


def _execute(task):
    if not task.future.set_running_or_notify_cancel():
        return
    try:
        result = task.fn(*task.args, **task.kwargs)
    except BaseException as exc:
        task.future.set_exception(exc)
    else:
        task.future.set_result(result)
