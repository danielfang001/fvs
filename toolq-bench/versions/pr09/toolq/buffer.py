import heapq
import itertools
import threading

from .errors import QueueFull


class TaskBuffer:
    """Tasks waiting for a worker. Higher priority first; equal priorities in
    the order they entered the buffer. Optionally bounded: new tasks are
    rejected when max_pending tasks are already waiting.

    A worker with nothing to take sleeps on the condition. `_idle` is the
    number of sleeping workers that nobody has woken yet. Whoever wakes
    workers subtracts them, so new tasks wake only as many workers as they
    need, and none when no worker is asleep."""

    def __init__(self, max_pending=None, batch_size=1):
        if max_pending is not None and max_pending < 1:
            raise ValueError("max_pending must be at least 1")
        self._max_pending = max_pending
        self._batch_size = batch_size
        self._heap = []
        self._seq = itertools.count()
        self._cond = threading.Condition()
        self._closed = False
        self._idle = 0

    @property
    def closed(self):
        return self._closed

    def _push(self, task):
        heapq.heappush(self._heap, (-task.priority, next(self._seq), task))

    def _wake(self, n):
        """Wake up to n sleeping workers. Call with the lock held."""
        n = min(n, self._idle)
        if n > 0:
            self._idle -= n
            self._cond.notify(n)

    def put_many(self, tasks):
        """Accept all of `tasks` or none of them. Never blocks."""
        # Refuse without the lock when the answer is already clear.
        if self._closed:
            raise RuntimeError("queue is shut down")
        if self._max_pending is not None and len(self._heap) + len(tasks) > self._max_pending:
            raise QueueFull(f"{len(self._heap)} tasks waiting, limit is {self._max_pending}")
        with self._cond:
            if self._closed:
                raise RuntimeError("queue is shut down")
            if self._max_pending is not None and len(self._heap) + len(tasks) > self._max_pending:
                raise QueueFull(f"{len(self._heap)} tasks waiting, limit is {self._max_pending}")
            for task in tasks:
                self._push(task)
            # Each woken worker takes up to batch_size tasks.
            self._wake(-(-len(tasks) // self._batch_size))

    def requeue(self, task):
        """Put a task back for another attempt, behind tasks of the same
        priority. Allowed after close and above max_pending, because the task
        was already accepted and must still be resolved."""
        with self._cond:
            self._push(task)
            self._wake(1)

    def close(self):
        with self._cond:
            self._closed = True
            self._wake(self._idle)

    def take_batch(self):
        """Block until at least one task is available, then take up to
        batch_size of them in priority order. Returns an empty list once
        closed and empty."""
        if self._closed and not self._heap:
            return []
        with self._cond:
            while not self._heap and not self._closed:
                self._idle += 1
                self._cond.wait()
            batch = []
            while self._heap and len(batch) < self._batch_size:
                batch.append(heapq.heappop(self._heap)[2])
            if self._heap:
                self._wake(1)  # more than one batch is waiting
            return batch
