import heapq
import itertools
import threading
from collections import deque

from .errors import QueueFull
from .inbox import Inbox


class Dispatcher:
    """Holds the tasks waiting for a worker and hands them out in batches.

    Waiting tasks are kept in a heap: higher priority first, equal
    priorities in the order they entered. Optionally bounded: new tasks are
    rejected when max_pending tasks are already waiting.

    One dispatcher thread moves tasks out of the heap. Whenever a worker is
    idle and a task is waiting, it takes up to batch_size tasks, in priority
    order, and leaves them in that worker's inbox. Workers never take tasks
    from the heap themselves; they only put retries back.

    `_idle` holds the inboxes of the workers waiting for a batch, in the
    order they became idle. `_busy` is the number of workers that were given
    a batch and have not reported it done. A busy worker may still put a
    retry back, so after close the dispatcher keeps going until no task is
    waiting and no worker is busy. Then it closes every inbox, and each
    worker returns.

    Only the dispatcher thread waits on `_cond`, so a single notify is
    always enough to wake it.
    """

    def __init__(self, num_workers, max_pending=None, batch_size=1):
        if max_pending is not None and max_pending < 1:
            raise ValueError("max_pending must be at least 1")
        self._max_pending = max_pending
        self._batch_size = batch_size
        self._heap = []
        self._seq = itertools.count()
        self._cond = threading.Condition()
        self._closed = False
        self.inboxes = [Inbox(i) for i in range(num_workers)]
        self._idle = deque(self.inboxes)
        self._busy = 0
        self._thread = threading.Thread(target=self._run, name="toolq-dispatcher", daemon=True)

    @property
    def closed(self):
        return self._closed

    def start(self):
        self._thread.start()

    def join(self):
        self._thread.join()

    def _push(self, task):
        heapq.heappush(self._heap, (-task.priority, next(self._seq), task))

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
            # With no idle worker the dispatcher has nothing to do until a
            # worker reports done, and done() wakes it.
            if self._idle:
                self._cond.notify()

    def requeue(self, task):
        """Put a task back for another attempt, behind tasks of the same
        priority. Allowed after close and above max_pending, because the task
        was already accepted and must still be resolved. Called by the busy
        worker that ran the attempt."""
        with self._cond:
            self._push(task)
            if self._idle:
                self._cond.notify()

    def done(self, inbox):
        """A worker finished the batch it was given and is idle again."""
        with self._cond:
            self._busy -= 1
            self._idle.append(inbox)
            self._cond.notify()

    def close(self):
        with self._cond:
            self._closed = True
            self._cond.notify()

    def _finished(self):
        """Closed, nothing waiting, and no worker that could put a retry back."""
        return self._closed and not self._heap and self._busy == 0

    def _next_batch(self):
        """Take up to batch_size waiting tasks in priority order. Call with
        the lock held."""
        batch = []
        while self._heap and len(batch) < self._batch_size:
            batch.append(heapq.heappop(self._heap)[2])
        return batch

    def _run(self):
        while True:
            with self._cond:
                while not (self._heap and self._idle) and not self._finished():
                    self._cond.wait()
                if not self._heap:
                    break
                inbox = self._idle.popleft()
                batch = self._next_batch()
                self._busy += 1
            inbox.deliver(batch)
        for inbox in self.inboxes:
            inbox.close()
