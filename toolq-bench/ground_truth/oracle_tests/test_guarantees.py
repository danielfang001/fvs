"""Oracle tests for the toolq guarantee ledger (HELD OUT: never shown to the engine).

Run against one version of toolq with TOOLQ_PR=<n> set (1..10). Each test name
contains the guarantee it checks (_G1_, _G2_, ...), so a mutant labeled with a
guarantee must fail at least one test carrying that label.
"""
import os
import threading
import time
from concurrent.futures import InvalidStateError

import pytest

import toolq
from toolq import ToolQueue

PR = int(os.environ["TOOLQ_PR"])
T = 5  # seconds; every wait is bounded so a broken version fails instead of hanging

since = lambda n: pytest.mark.skipif(PR < n, reason=f"guarantee starts in PR {n}")  # noqa: E731
before = lambda n: pytest.mark.skipif(PR >= n, reason=f"replaced in PR {n}")  # noqa: E731


def make_queue(workers=1, batch=None, max_pending=None):
    kw = {}
    if PR >= 3:
        kw["num_workers"] = workers
    if PR >= 5 and batch is not None:
        kw["batch_size"] = batch
    if PR >= 8 and max_pending is not None:
        kw["max_pending"] = max_pending
    return ToolQueue(**kw)


def shutdown_within(q, seconds=T):
    t = threading.Thread(target=q.shutdown, kwargs={"wait": True}, daemon=True)
    t.start()
    t.join(seconds)
    return not t.is_alive()


def blocked_queue(**kw):
    """A queue whose only worker is held on a gate, so later submissions wait."""
    q = make_queue(**kw)
    gate = threading.Event()
    blocker = q.submit(gate.wait, T)
    time.sleep(0.05)
    return q, gate, blocker


# ---------------------------------------------------------------- G1 / G1'
def test_G1_every_task_resolves_exactly_once():
    q = make_queue(workers=4)
    calls = [0] * 200
    lock = threading.Lock()

    def work(i):
        with lock:
            calls[i] += 1
        return i

    futures = [q.submit(work, i) for i in range(200)]
    assert [f.result(timeout=T) for f in futures] == list(range(200))
    assert calls == [1] * 200
    assert shutdown_within(q)


def test_G1_default_queue_runs_tasks():
    q = ToolQueue()
    assert q.submit(lambda: "done").result(timeout=T) == "done"
    assert shutdown_within(q)


def test_G1_failure_resolves_the_future():
    q = make_queue()

    def boom():
        raise ValueError("bad")

    with pytest.raises(ValueError):
        q.submit(boom).result(timeout=T)
    assert shutdown_within(q)


def test_G1_submit_after_shutdown_is_rejected():
    q = make_queue()
    assert shutdown_within(q)
    with pytest.raises(RuntimeError):
        q.submit(lambda: None)


def test_G1_shutdown_returns_when_idle():
    q = make_queue(workers=2)
    time.sleep(0.05)
    assert shutdown_within(q, 2)


def test_G1_shutdown_runs_tasks_already_queued():
    q, gate, blocker = blocked_queue()
    futures = [q.submit(lambda i=i: i) for i in range(5)]
    t = threading.Thread(target=q.shutdown, daemon=True)
    t.start()
    time.sleep(0.05)
    gate.set()
    t.join(T)
    assert not t.is_alive()
    assert [f.result(timeout=0.5) for f in futures] == list(range(5))


@since(4)
def test_G1_retry_during_shutdown_still_resolves():
    q = make_queue()
    state = {"n": 0}

    def fails_once():
        state["n"] += 1
        time.sleep(0.1)
        if state["n"] == 1:
            raise ConnectionError("transient")
        return "ok"

    f = q.submit(fails_once, retries=1)
    assert shutdown_within(q)
    assert f.result(timeout=0.5) == "ok"


@since(5)
def test_G1_tasks_in_a_taken_batch_run_after_shutdown():
    q, gate, blocker = blocked_queue(batch=4)
    futures = [q.submit(lambda i=i: i) for i in range(4)]
    q.shutdown(wait=False)
    gate.set()
    assert [f.result(timeout=T) for f in futures] == list(range(4))


@since(8)
def test_G1_retry_is_accepted_even_when_full():
    q = make_queue(workers=1, batch=1, max_pending=1)
    state = {"n": 0}

    def fails_once():
        state["n"] += 1
        time.sleep(0.1)
        if state["n"] == 1:
            raise ConnectionError("transient")
        return "ok"

    a = q.submit(fails_once, retries=1)
    time.sleep(0.03)
    b = q.submit(lambda: "b")  # fills the single waiting slot while a runs
    assert a.result(timeout=T) == "ok"
    assert b.result(timeout=T) == "b"
    assert shutdown_within(q)


# ---------------------------------------------------------------- G2 / G2'
@pytest.mark.parametrize("batch", [1, 4])
def test_G2_equal_priority_tasks_start_in_submission_order(batch):
    q, gate, blocker = blocked_queue(batch=batch)
    order = []
    futures = [q.submit(order.append, i) for i in range(20)]
    gate.set()
    for f in futures:
        f.result(timeout=T)
    assert order == list(range(20))
    assert shutdown_within(q)


@since(6)
def test_G2_higher_priority_starts_first():
    q, gate, blocker = blocked_queue(batch=1)
    order = []
    fs = [q.submit(order.append, name, priority=p) for name, p in [("low", 0), ("high", 9), ("mid", 5)]]
    gate.set()
    for f in fs:
        f.result(timeout=T)
    assert order == ["high", "mid", "low"]
    assert shutdown_within(q)


@since(6)
def test_G2_retry_goes_behind_tasks_of_same_priority():
    q = make_queue(workers=1, batch=1)
    order = []

    def a():
        order.append("a")
        time.sleep(0.1)
        if order.count("a") == 1:
            raise ConnectionError("transient")

    fa = q.submit(a, retries=1)
    time.sleep(0.03)
    fb = q.submit(order.append, "b")
    fc = q.submit(order.append, "c")
    for f in (fa, fb, fc):
        f.result(timeout=T)
    assert order == ["a", "b", "c", "a"]
    assert shutdown_within(q)


# ---------------------------------------------------------------- G3
@pytest.fixture
def thread_errors():
    """Collect exceptions raised inside worker threads."""
    errors = []
    previous = threading.excepthook
    threading.excepthook = lambda args: errors.append(args.exc_value)
    yield errors
    threading.excepthook = previous


@since(3)
def test_G3_a_task_never_runs_on_two_workers(thread_errors):
    """If two workers take the same task, the second one either runs it again
    or crashes when it finds the task already started. Both count."""
    q = make_queue(workers=8, batch=1)
    running, seen, problems = set(), [0] * 300, []
    lock = threading.Lock()

    def work(i):
        with lock:
            if i in running:
                problems.append(i)
            running.add(i)
            seen[i] += 1
        time.sleep(0.0005)
        with lock:
            running.discard(i)
        return i

    futures = [q.submit(work, i) for i in range(300)]
    for f in futures:
        try:
            f.result(timeout=T)
        except InvalidStateError:
            problems.append("double resolve")
    assert shutdown_within(q)
    assert problems == []
    assert seen == [1] * 300
    assert thread_errors == []


# ---------------------------------------------------------------- G4
@since(4)
def test_G4_flaky_call_eventually_succeeds():
    q = make_queue()
    n = {"calls": 0}

    def flaky():
        n["calls"] += 1
        if n["calls"] < 3:
            raise ConnectionError("try again")
        return "ok"

    assert q.submit(flaky, retries=2).result(timeout=T) == "ok"
    assert shutdown_within(q)


@since(4)
def test_G4_exhausted_retries_give_the_last_error():
    q = make_queue()
    n = {"calls": 0}

    def always_fails():
        n["calls"] += 1
        raise ConnectionError(f"attempt {n['calls']}")

    with pytest.raises(ConnectionError, match="attempt 3"):
        q.submit(always_fails, retries=2).result(timeout=T)
    assert shutdown_within(q)


# ---------------------------------------------------------------- G5
@since(4)
def test_G5_attempts_never_exceed_retries_plus_one():
    q = make_queue()
    n = {"calls": 0}

    def always_fails():
        n["calls"] += 1
        raise ConnectionError("down")

    with pytest.raises(ConnectionError):
        q.submit(always_fails, retries=1).result(timeout=T)
    assert n["calls"] == 2
    assert shutdown_within(q)


@since(4)
def test_G5_attempts_bounded_with_several_workers():
    """Widens the window between putting a task back and the next worker taking it."""
    q = make_queue(workers=2, batch=1)
    # The object workers put retries back into: the buffer, or from PR 10 the dispatcher.
    holder = q._dispatcher if PR >= 10 else q._buffer
    original = holder.requeue
    first = {"done": False}

    def slow_requeue(task):
        original(task)
        if not first["done"]:
            first["done"] = True
            time.sleep(0.2)

    holder.requeue = slow_requeue
    calls = []
    lock = threading.Lock()

    def always_fails():
        with lock:
            calls.append(1)
        raise ConnectionError("down")

    f = q.submit(always_fails, retries=1)
    with pytest.raises(ConnectionError):
        f.result(timeout=T)
    time.sleep(0.4)
    assert len(calls) == 2
    assert shutdown_within(q)


# ---------------------------------------------------------------- G6
@since(7)
def test_G6_group_results_are_in_call_order():
    q = make_queue(workers=3, batch=1)
    group = q.submit_group([(time.sleep, 0.08), (lambda: "fast",), (time.sleep, 0.03)])
    assert group.result(timeout=T) == [None, "fast", None]
    assert shutdown_within(q)


@since(7)
def test_G6_each_call_appears_exactly_once():
    q = make_queue(workers=4)
    group = q.submit_group([(lambda i=i: i,) for i in range(30)])
    assert group.result(timeout=T) == list(range(30))
    assert shutdown_within(q)


@since(7)
def test_G6_any_failure_fails_the_group():
    q = make_queue(workers=2)

    def boom():
        raise KeyError("tool missing")

    group = q.submit_group([(lambda: 1,), (boom,), (lambda: 3,)])
    with pytest.raises(KeyError):
        group.result(timeout=T)
    assert shutdown_within(q)


@since(7)
def test_G6_empty_group_resolves_immediately():
    q = make_queue()
    assert q.submit_group([]).result(timeout=1) == []
    assert shutdown_within(q)


# ---------------------------------------------------------------- G7
@since(8)
def test_G7_accepts_until_the_limit():
    q, gate, blocker = blocked_queue(batch=1, max_pending=2)
    a = q.submit(lambda: "a")
    b = q.submit(lambda: "b")
    with pytest.raises(toolq.QueueFull):
        q.submit(lambda: "c")
    gate.set()
    assert (a.result(timeout=T), b.result(timeout=T)) == ("a", "b")
    assert shutdown_within(q)


@since(8)
def test_G7_submit_never_blocks_when_full():
    q, gate, blocker = blocked_queue(batch=1, max_pending=1)
    q.submit(lambda: None)
    start = time.monotonic()
    with pytest.raises(toolq.QueueFull):
        q.submit(lambda: None)
    assert time.monotonic() - start < 0.5
    gate.set()
    assert shutdown_within(q)


@since(8)
def test_G7_group_is_accepted_all_or_nothing():
    q, gate, blocker = blocked_queue(batch=1, max_pending=2)
    ran = []
    with pytest.raises(toolq.QueueFull):
        q.submit_group([(ran.append, 1), (ran.append, 2), (ran.append, 3)])
    gate.set()
    time.sleep(0.2)
    assert ran == []
    assert shutdown_within(q)
