import threading

from .buffer import TaskBuffer
from .task import Task, execute


class ToolQueue:
    """Runs submitted tool calls on a pool of background workers.

    Workers take tasks in submission order. Taking a task happens under the
    buffer's lock, so each task goes to exactly one worker.
    """

    def __init__(self, num_workers=1):
        if num_workers < 1:
            raise ValueError("num_workers must be at least 1")
        self._buffer = TaskBuffer()
        self._workers = []
        for i in range(num_workers):
            t = threading.Thread(target=self._worker_loop, name=f"toolq-worker-{i}", daemon=True)
            t.start()
            self._workers.append(t)

    def submit(self, fn, *args, **kwargs):
        """Queue fn(*args, **kwargs) and return a Future for its result."""
        task = Task(fn, args, kwargs)
        self._buffer.put(task)
        return task.future

    def shutdown(self, wait=True):
        """Stop accepting tasks. Tasks already queued still run."""
        self._buffer.close()
        if wait:
            for t in self._workers:
                t.join()

    def _worker_loop(self):
        while True:
            task = self._buffer.take()
            if task is None:
                return
            execute(task)
