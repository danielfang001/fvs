import threading

from .buffer import TaskBuffer
from .task import Task


class ToolQueue:
    """Runs submitted tool calls on a pool of background workers.

    Workers take tasks in submission order, up to `batch_size` at a time to
    cut lock traffic. Taking tasks happens under the buffer's lock, so each
    task goes to exactly one worker. A call that raises is retried up to
    `retries` more times before its future gets the error.
    """

    def __init__(self, num_workers=1, batch_size=4):
        if num_workers < 1:
            raise ValueError("num_workers must be at least 1")
        if batch_size < 1:
            raise ValueError("batch_size must be at least 1")
        self._batch_size = batch_size
        self._buffer = TaskBuffer()
        self._workers = []
        for i in range(num_workers):
            t = threading.Thread(target=self._worker_loop, name=f"toolq-worker-{i}", daemon=True)
            t.start()
            self._workers.append(t)

    def submit(self, fn, *args, retries=0, **kwargs):
        """Queue fn(*args, **kwargs) and return a Future for its result.

        `retries` is reserved: it is how many extra attempts a failing call gets.
        """
        task = Task(fn, args, kwargs, retries=retries)
        self._buffer.put(task)
        return task.future

    def shutdown(self, wait=True):
        """Stop accepting tasks. Tasks already queued, and their retries, still run."""
        self._buffer.close()
        if wait:
            for t in self._workers:
                t.join()

    def _worker_loop(self):
        while True:
            batch = self._buffer.take_batch(self._batch_size)
            if not batch:
                return
            for task in batch:
                self._run_attempt(task)

    def _run_attempt(self, task):
        if not task.started:
            task.started = True
            if not task.future.set_running_or_notify_cancel():
                return
        task.attempts += 1
        try:
            result = task.fn(*task.args, **task.kwargs)
        except BaseException as exc:
            if isinstance(exc, Exception) and task.attempts <= task.retries:
                self._buffer.requeue(task)
            else:
                task.future.set_exception(exc)
        else:
            task.future.set_result(result)
