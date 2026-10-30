import heapq
import itertools
import threading


class TaskBuffer:
    """Tasks waiting for a worker. Higher priority first; equal priorities in
    the order they entered the buffer."""

    def __init__(self):
        self._heap = []
        self._seq = itertools.count()
        self._cond = threading.Condition()
        self._closed = False

    @property
    def closed(self):
        return self._closed

    def _push(self, task):
        heapq.heappush(self._heap, (-task.priority, next(self._seq), task))

    def put(self, task):
        with self._cond:
            if self._closed:
                raise RuntimeError("queue is shut down")
            self._push(task)
            self._cond.notify()

    def requeue(self, task):
        """Put a task back for another attempt, behind tasks of the same
        priority. Allowed after close, because the task was already accepted
        and must still be resolved."""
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
