import itertools
from concurrent.futures import Future


class Task:
    _ids = itertools.count(1)

    def __init__(self, fn, args, kwargs, retries=0, priority=0):
        if retries < 0:
            raise ValueError("retries must be >= 0")
        self.id = next(Task._ids)
        self.fn = fn
        self.args = args
        self.kwargs = kwargs
        self.retries = retries
        self.priority = priority
        self.attempts = 0
        self.started = False
        self.future = Future()
