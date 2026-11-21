import threading
import time

import pytest

from toolq import QueueFull, ToolQueue
from toolq.dispatch import Dispatcher
from toolq.inbox import Inbox
from toolq.task import Task


def make_task(name, priority=0):
    return Task(lambda: name, (), {}, priority=priority)


def test_inbox_hands_over_one_batch():
    inbox = Inbox(0)
    got = []
    t = threading.Thread(target=lambda: got.append(inbox.wait()))
    t.start()
    time.sleep(0.02)
    inbox.deliver(["a", "b"])
    t.join(5)
    assert got == [["a", "b"]]


def test_closed_inbox_returns_empty_batch():
    inbox = Inbox(0)
    inbox.close()
    assert inbox.wait() == []


def test_dispatcher_hands_batches_in_priority_order():
    d = Dispatcher(1, batch_size=2)
    d.put_many([make_task("low"), make_task("high", priority=5), make_task("mid", priority=1)])
    d.start()
    first = d.inboxes[0].wait()
    assert [t.fn() for t in first] == ["high", "mid"]
    d.done(d.inboxes[0])
    second = d.inboxes[0].wait()
    assert [t.fn() for t in second] == ["low"]
    d.done(d.inboxes[0])
    d.close()
    d.join()
    assert d.inboxes[0].wait() == []


def test_dispatcher_gives_each_idle_worker_a_batch():
    d = Dispatcher(3, batch_size=2)
    d.put_many([make_task(i) for i in range(5)])
    d.start()
    sizes = sorted(len(inbox.wait()) for inbox in d.inboxes)
    assert sizes == [1, 2, 2]
    for inbox in d.inboxes:
        d.done(inbox)
    d.close()
    d.join()


def test_dispatcher_waits_for_busy_workers_before_stopping():
    d = Dispatcher(1, batch_size=1)
    task = make_task("x")
    d.put_many([task])
    d.start()
    assert d.inboxes[0].wait() == [task]
    d.close()
    d.requeue(task)  # a retry from the busy worker, after close
    d.done(d.inboxes[0])
    assert d.inboxes[0].wait() == [task]
    d.done(d.inboxes[0])
    d.join()
    assert d.inboxes[0].wait() == []


def test_put_many_after_close_raises():
    d = Dispatcher(1)
    d.close()
    with pytest.raises(RuntimeError):
        d.put_many([make_task("x")])


def test_full_group_is_rejected_whole():
    q = ToolQueue(num_workers=1, batch_size=1, max_pending=2)
    gate = threading.Event()
    blocker = q.submit(gate.wait, 5)
    time.sleep(0.05)  # let the worker pick up the blocker
    ran = []
    with pytest.raises(QueueFull):
        q.submit_group([(ran.append, i) for i in range(3)])
    group = q.submit_group([(lambda i=i: i,) for i in range(2)])
    gate.set()
    assert group.result(timeout=5) == [0, 1]
    blocker.result(timeout=5)
    q.shutdown()
    assert ran == []


def test_retries_run_after_shutdown_starts():
    q = ToolQueue(num_workers=2, batch_size=2)
    calls = []
    started = threading.Event()
    go = threading.Event()

    def flaky():
        calls.append(1)
        if len(calls) == 1:
            started.set()
            go.wait(5)
            raise ConnectionError("try again")
        return "ok"

    f = q.submit(flaky, retries=1)
    started.wait(5)
    s = threading.Thread(target=q.shutdown)
    s.start()
    time.sleep(0.02)
    go.set()
    s.join(5)
    assert not s.is_alive()
    assert f.result(timeout=0) == "ok"


def test_shutdown_twice():
    q = ToolQueue(num_workers=2)
    f = q.submit(lambda: 1)
    q.shutdown(wait=False)
    q.shutdown()
    assert f.result(timeout=0) == 1


def test_cancelled_call_does_not_run():
    q = ToolQueue(num_workers=1, batch_size=1)
    gate = threading.Event()
    blocker = q.submit(gate.wait, 5)
    ran = []
    f = q.submit(ran.append, "x")
    assert f.cancel()
    gate.set()
    blocker.result(timeout=5)
    q.shutdown()
    assert ran == []


def test_many_workers_run_every_call_once():
    q = ToolQueue(num_workers=8, batch_size=3)
    lock = threading.Lock()
    seen = {}

    def work(i):
        with lock:
            seen[i] = seen.get(i, 0) + 1
        return i

    futures = [q.submit(work, i, priority=i % 3) for i in range(200)]
    assert sorted(f.result(timeout=5) for f in futures) == list(range(200))
    q.shutdown()
    assert set(seen.values()) == {1}
