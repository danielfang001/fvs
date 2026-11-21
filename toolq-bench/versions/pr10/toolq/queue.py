import functools
import threading

from .dispatch import Dispatcher
from .group import Group
from .task import Task


class ToolQueue:
    """Runs submitted tool calls on a pool of background workers.

    Submitted calls wait in the dispatcher, highest priority first and in
    submission order within a priority. A dispatcher thread hands them to
    idle workers, up to `batch_size` at a time, so each task goes to exactly
    one worker. Each worker sleeps on its own inbox until it is handed a
    batch. A call that raises is retried up to `retries` more times before
    its future gets the error; the retry goes back to the dispatcher.

    With `max_pending`, submit never blocks: it raises QueueFull when that many
    tasks are already waiting.
    """

    def __init__(self, num_workers=1, batch_size=4, max_pending=None):
        if num_workers < 1:
            raise ValueError("num_workers must be at least 1")
        if batch_size < 1:
            raise ValueError("batch_size must be at least 1")
        self._dispatcher = Dispatcher(num_workers, max_pending=max_pending, batch_size=batch_size)
        self._workers = []
        for inbox in self._dispatcher.inboxes:
            t = threading.Thread(target=self._worker_loop, args=(inbox,), name=f"toolq-worker-{inbox.index}", daemon=True)
            t.start()
            self._workers.append(t)
        self._dispatcher.start()

    def submit(self, fn, *args, retries=0, priority=0, **kwargs):
        """Queue fn(*args, **kwargs) and return a Future for its result.

        `retries` and `priority` are reserved: how many extra attempts a failing
        call gets, and its priority (higher runs first).
        """
        task = Task(fn, args, kwargs, retries=retries, priority=priority)
        self._dispatcher.put_many([task])
        return task.future

    def submit_group(self, calls, *, retries=0, priority=0):
        """Run several calls in parallel and return one Future for all of them.

        `calls` is a list of tuples (fn, *args). The future resolves with the
        list of results in call order, or with the first error. Either all
        calls are accepted or, if the queue is full, none are.
        """
        tasks = [Task(fn, tuple(args), {}, retries=retries, priority=priority) for fn, *args in calls]
        group = Group(len(tasks))
        self._dispatcher.put_many(tasks)
        for index, task in enumerate(tasks):
            task.future.add_done_callback(functools.partial(group.on_call_done, index))
        return group.future

    def shutdown(self, wait=True):
        """Stop accepting tasks. Tasks already queued, and their retries, still run.

        The dispatcher stops once nothing is left to run, and then lets the
        workers go. With wait=True, return after the dispatcher and every
        worker have stopped.
        """
        self._dispatcher.close()
        if wait:
            self._dispatcher.join()
            for t in self._workers:
                t.join()

    def _worker_loop(self, inbox):
        while True:
            batch = inbox.wait()
            if not batch:
                return
            for task in batch:
                self._run_attempt(task)
            self._dispatcher.done(inbox)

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
                self._dispatcher.requeue(task)
            else:
                task.future.set_exception(exc)
        else:
            task.future.set_result(result)
