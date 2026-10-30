import threading

from .buffer import TaskBuffer
from .task import Task, execute


class ToolQueue:
    """Runs submitted tool calls on one background worker, in submission order."""

    def __init__(self):
        self._buffer = TaskBuffer()
        self._worker = threading.Thread(target=self._worker_loop, name="toolq-worker", daemon=True)
        self._worker.start()

    def submit(self, fn, *args, **kwargs):
        """Queue fn(*args, **kwargs) and return a Future for its result."""
        task = Task(fn, args, kwargs)
        self._buffer.put(task)
        return task.future

    def shutdown(self, wait=True):
        """Stop accepting tasks. Tasks already queued still run."""
        self._buffer.close()
        if wait:
            self._worker.join()

    def _worker_loop(self):
        while True:
            task = self._buffer.take()
            if task is None:
                return
            execute(task)
