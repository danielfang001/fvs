import threading


class Inbox:
    """Where the dispatcher leaves the next batch for one worker.

    Each worker sleeps on its own inbox's condition, so handing a worker a
    batch wakes that worker and no other. An inbox holds at most one batch:
    the dispatcher gives a worker a new batch only after the worker has
    reported the last one done.
    """

    def __init__(self, index):
        self.index = index
        self._cond = threading.Condition()
        self._batch = None
        self._closed = False

    def deliver(self, batch):
        """Leave a batch for the worker and wake it."""
        with self._cond:
            self._batch = batch
            self._cond.notify()

    def close(self):
        """Tell the worker there will be no more batches."""
        with self._cond:
            self._closed = True
            self._cond.notify()

    def wait(self):
        """Block until a batch arrives, and return it. Returns an empty list
        once the inbox is closed and holds no batch."""
        with self._cond:
            while self._batch is None and not self._closed:
                self._cond.wait()
            batch, self._batch = self._batch, None
            return batch or []
