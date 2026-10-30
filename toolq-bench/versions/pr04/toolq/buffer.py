import threading
from collections import deque


class TaskBuffer:
    """FIFO buffer of tasks waiting for a worker."""

    def __init__(self):
        self._items = deque()
        self._cond = threading.Condition()
        self._closed = False

    @property
    def closed(self):
        return self._closed

    def put(self, task):
        with self._cond:
            if self._closed:
                raise RuntimeError("queue is shut down")
            self._items.append(task)
            self._cond.notify()

    def requeue(self, task):
        """Put a task back for another attempt. Allowed after close, because
        the task was already accepted and must still be resolved."""
        with self._cond:
            self._items.append(task)
            self._cond.notify()

    def close(self):
        with self._cond:
            self._closed = True
            self._cond.notify_all()

    def take(self):
        """Block until a task is available. Returns None once closed and empty."""
        with self._cond:
            while not self._items and not self._closed:
                self._cond.wait()
            if self._items:
                return self._items.popleft()
            return None
