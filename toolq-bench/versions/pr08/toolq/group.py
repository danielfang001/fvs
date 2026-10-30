import threading
from concurrent.futures import CancelledError, Future


class Group:
    """Collects the results of several calls into one future.

    The group future resolves with the results in call order once every call
    has succeeded, or with the first failure as soon as any call fails.
    """

    def __init__(self, n):
        self.future = Future()
        self.future.set_running_or_notify_cancel()
        self._results = [None] * n
        self._remaining = n
        self._lock = threading.Lock()
        self._finished = False
        if n == 0:
            self._finished = True
            self.future.set_result([])

    def on_call_done(self, index, fut):
        with self._lock:
            if self._finished:
                return
            exc = CancelledError() if fut.cancelled() else fut.exception()
            if exc is not None:
                self._finished = True
                outcome = ("error", exc)
            else:
                self._results[index] = fut.result()
                self._remaining -= 1
                if self._remaining > 0:
                    return
                self._finished = True
                outcome = ("ok", list(self._results))
        if outcome[0] == "ok":
            self.future.set_result(outcome[1])
        else:
            self.future.set_exception(outcome[1])
