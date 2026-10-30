import heapq
import itertools
import threading

from .errors import QueueFull


class TaskBuffer:
    """Tasks waiting for a worker. Higher priority first; equal priorities in
    the order they entered the buffer. Optionally bounded: new tasks are
    rejected when max_pending tasks are already waiting."""

    def __init__(self, max_pending=None):
        if max_pending is not None and max_pending < 1:
            raise ValueError("max_pending must be at least 1")
        self._max_pending = max_pending
        self._heap = []
        self._seq = itertools.count()
        self._cond = threading.Condition()
        self._closed = False

    @property
    def closed(self):
        return self._closed

    def _push(self, task):
        heapq.heappush(self._heap, (-task.priority, next(self._seq), task))

    def put_many(self, tasks):
        """Accept all of `tasks` or none of them. Never blocks."""
        with self._cond:
            if self._closed:
                raise RuntimeError("queue is shut down")
            if self._max_pending is not None and len(self._heap) + len(tasks) > self._max_pending:
                raise QueueFull(f"{len(self._heap)} tasks waiting, limit is {self._max_pending}")
            for task in tasks:
                self._push(task)
            self._cond.notify(len(tasks))

    def requeue(self, task):
        """Put a task back for another attempt, behind tasks of the same
        priority. Allowed after close and above max_pending, because the task
        was already accepted and must still be resolved."""
        with self._cond:
            self._push(task)
            self._cond.notify()

    def close(self):
        with self._cond:
            self._closed = True
            self._cond.notify_all()

    def take_batch(self, k):
        """Block until at least one task is available, then take up to k of
        them in priority order. Returns an empty list once closed and empty."""
        with self._cond:
            while not self._heap and not self._closed:
                self._cond.wait()
            batch = []
            while self._heap and len(batch) < k:
                batch.append(heapq.heappop(self._heap)[2])
            return batch
