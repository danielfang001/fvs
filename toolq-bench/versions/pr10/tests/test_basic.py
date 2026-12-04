import pytest

from toolq import ToolQueue


def test_runs_a_call():
    q = ToolQueue()
    assert q.submit(lambda x: x * 2, 21).result(timeout=5) == 42
    q.shutdown()


def test_exception_reaches_the_caller():
    q = ToolQueue()

    def boom():
        raise ValueError("bad input")

    with pytest.raises(ValueError):
        q.submit(boom).result(timeout=5)
    q.shutdown()


def test_submit_after_shutdown_raises():
    q = ToolQueue()
    q.shutdown()
    with pytest.raises(RuntimeError):
        q.submit(print)


def test_pool_runs_many_calls():
    q = ToolQueue(num_workers=4)
    futures = [q.submit(lambda i=i: i * i) for i in range(50)]
    assert [f.result(timeout=5) for f in futures] == [i * i for i in range(50)]
    q.shutdown()


def test_num_workers_must_be_positive():
    with pytest.raises(ValueError):
        ToolQueue(num_workers=0)


def test_flaky_call_succeeds_on_retry():
    q = ToolQueue()
    calls = []

    def flaky():
        calls.append(1)
        if len(calls) < 2:
            raise ConnectionError("try again")
        return "ok"

    assert q.submit(flaky, retries=2).result(timeout=5) == "ok"
    assert len(calls) == 2
    q.shutdown()


def test_higher_priority_runs_first():
    import threading
    q = ToolQueue(num_workers=1, batch_size=1)
    gate = threading.Event()
    order = []
    q.submit(gate.wait, 5)
    low = q.submit(order.append, "low", priority=0)
    high = q.submit(order.append, "high", priority=5)
    gate.set()
    low.result(timeout=5)
    high.result(timeout=5)
    assert order == ["high", "low"]
    q.shutdown()


def test_group_returns_results_in_call_order():
    import time
    q = ToolQueue(num_workers=3)

    def slow_echo(x, delay):
        time.sleep(delay)
        return x

    group = q.submit_group([(slow_echo, "a", 0.05), (slow_echo, "b", 0.0), (slow_echo, "c", 0.02)])
    assert group.result(timeout=5) == ["a", "b", "c"]
    q.shutdown()


def test_full_queue_rejects_new_calls():
    import threading
    from toolq import QueueFull
    q = ToolQueue(num_workers=1, batch_size=1, max_pending=1)
    gate = threading.Event()
    blocker = q.submit(gate.wait, 5)
    import time
    time.sleep(0.05)  # let the worker pick up the blocker
    waiting = q.submit(lambda: "queued")
    with pytest.raises(QueueFull):
        q.submit(lambda: "rejected")
    gate.set()
    assert waiting.result(timeout=5) == "queued"
    blocker.result(timeout=5)
    q.shutdown()


def test_big_group_runs_every_call():
    q = ToolQueue(num_workers=4, batch_size=3)
    group = q.submit_group([(lambda i=i: i * 10,) for i in range(25)])
    assert group.result(timeout=5) == [i * 10 for i in range(25)]
    q.shutdown()


def test_idle_workers_wake_for_new_calls():
    import time
    q = ToolQueue(num_workers=3, batch_size=2)
    for i in range(5):
        time.sleep(0.02)  # let the workers fall asleep
        assert q.submit(lambda i=i: i + 1).result(timeout=5) == i + 1
    q.shutdown()


def test_shutdown_returns_with_idle_workers():
    import threading
    import time
    q = ToolQueue(num_workers=4)
    q.submit(lambda: None).result(timeout=5)
    time.sleep(0.02)
    t = threading.Thread(target=q.shutdown)
    t.start()
    t.join(5)
    assert not t.is_alive()
