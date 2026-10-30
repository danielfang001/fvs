import itertools
from concurrent.futures import Future


class Task:
    _ids = itertools.count(1)

    def __init__(self, fn, args, kwargs):
        self.id = next(Task._ids)
        self.fn = fn
        self.args = args
        self.kwargs = kwargs
        self.future = Future()


def execute(task):
    """Run one task and record its outcome on its future."""
    if not task.future.set_running_or_notify_cancel():
        return
    try:
        result = task.fn(*task.args, **task.kwargs)
    except BaseException as exc:
        task.future.set_exception(exc)
    else:
        task.future.set_result(result)
