import itertools
from concurrent.futures import CancelledError, Future


class Group:
    """Collects the results of several calls into one future.

    The group future resolves with the results in call order once every call
    has succeeded, or with the first failure as soon as any call fails.

    Calls finish on different workers. The group counts them without a lock:
    next() on an itertools.count is atomic, so each number goes to one call.
    """

    def __init__(self, n):
        self.future = Future()
        self.future.set_running_or_notify_cancel()
        self._n = n
        self._results = [None] * n
        self._succeeded = itertools.count(1)
        self._failed = itertools.count(1)
        if n == 0:
            self.future.set_result([])

    def on_call_done(self, index, fut):
        exc = CancelledError() if fut.cancelled() else fut.exception()
        if exc is not None:
            if next(self._failed) == 1:
                self.future.set_exception(exc)
            return
        self._results[index] = fut.result()
        if next(self._succeeded) == self._n:
            self.future.set_result(list(self._results))
