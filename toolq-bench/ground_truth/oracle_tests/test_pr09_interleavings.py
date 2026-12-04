"""Forcing tests for PR 9's candidate variants (HELD OUT: never shown to the engine).

PR 9 cuts lock traffic and wake-ups. Its harmful variants break a guarantee
only under a rare thread interleaving. Each test here drives that interleaving
on purpose and then checks the guarantee:
- `Pauser` stops a chosen thread when it is about to run a chosen line of
  toolq (or of `threading.Condition.wait`), using `sys.settrace`, until the
  test lets it go or a short timeout passes;
- `hook_attr` turns one attribute of one object into a property whose getter
  or setter can stop the calling thread.

A test is named after the variant it forces (`test_m09_6_G1_...` forces
m09-6, which breaks G1). Every test passes on the correct PR 9 code and on
the harmless variants: there the paused thread either finds nothing wrong
when it resumes, or the other threads can't get past the lock it holds, and
the pause ends after `WAIT` seconds.

Run with TOOLQ_PR=9 and the version on PYTHONPATH. Skipped for other PRs,
because the tests pause at lines of PR 9's code.
"""
import functools
import linecache
import os
import sys
import threading
import time

import pytest

PR = int(os.environ["TOOLQ_PR"])
if PR != 9:
    pytest.skip("drives PR 9's internals", allow_module_level=True)

import toolq  # noqa: E402
import toolq.queue  # noqa: E402
from toolq import QueueFull, ToolQueue  # noqa: E402

T = 5  # seconds; every wait is bounded so a broken version fails instead of hanging
WAIT = 1.0  # how long a paused thread waits for the others before going on alone
TOOLQ_DIR = os.path.dirname(toolq.__file__)


# ---------------------------------------------------------------- helpers
class Point:
    """Where to stop: the first time a matching thread reaches a matching line."""

    def __init__(self, func, text, thread, until, timeout, pause, where):
        self.func, self.text, self.thread, self.where = func, text, thread, where
        self.until, self.timeout, self.pause = until, timeout, pause
        self.reached = threading.Event()
        self.go = threading.Event()
        self.taken = False
        self.who = None

    def thread_ok(self):
        th = threading.current_thread()
        if self.thread is None:
            return True
        if isinstance(self.thread, str):
            return th.name == self.thread
        return self.thread(th)

    def wait(self):
        deadline = time.monotonic() + self.timeout
        while time.monotonic() < deadline:
            if self.go.is_set() or (self.until is not None and self.until()):
                return
            time.sleep(0.002)


class Pauser:
    def __init__(self):
        self.points = []
        self.lock = threading.Lock()

    def at(self, func, text, thread=None, until=None, timeout=WAIT, pause=True, where="toolq"):
        """Stop the first thread that matches `thread` when it is about to run
        a line containing `text` in function `func`. It goes on when `go` is
        set, when `until()` is true, or after `timeout` seconds."""
        p = Point(func, text, thread, until, timeout, pause, where)
        self.points.append(p)
        return p

    def _local(self, frame, event, arg):
        if event == "line":
            code = frame.f_code
            line = linecache.getline(code.co_filename, frame.f_lineno)
            for p in self.points:
                if p.taken or p.func != code.co_name or p.text not in line or not p.thread_ok():
                    continue
                if (p.where == "toolq") != code.co_filename.startswith(TOOLQ_DIR):
                    continue
                with self.lock:
                    if p.taken:
                        continue
                    p.taken = True
                p.who = threading.current_thread()
                p.reached.set()
                if p.pause:
                    p.wait()
                break
        return self._local

    def _global(self, frame, event, arg):
        f = frame.f_code.co_filename
        if f.startswith(TOOLQ_DIR) or (f.endswith("threading.py") and frame.f_code.co_name == "wait"):
            return self._local
        return None


@pytest.fixture
def pauser():
    p = Pauser()
    sys.settrace(p._global)
    threading.settrace(p._global)
    yield p
    sys.settrace(None)
    threading.settrace(None)
    for point in p.points:
        point.go.set()


@pytest.fixture
def groups(monkeypatch):
    """Record every Group the queue creates, and count the attempts to
    resolve its future (a second attempt raises InvalidStateError inside a
    done callback, where nobody sees it)."""
    made = []

    class Recorded(toolq.queue.Group):
        def __init__(self, n):
            super().__init__(n)
            self.attempts = []
            fut = self.future
            for name in ("set_result", "set_exception"):
                method = getattr(fut, name)

                def counted(*a, _m=method, _name=name):
                    self.attempts.append(_name)
                    return _m(*a)

                setattr(fut, name, counted)
            made.append(self)

    monkeypatch.setattr(toolq.queue, "Group", Recorded)
    return made


def hook_attr(obj, name, on_get=None, on_set=None):
    """Make obj.<name> a property of a private subclass, so reads and writes
    can stop the thread. on_get runs before the read; on_set before the write."""
    store = "_hooked_" + name
    obj.__dict__[store] = obj.__dict__.pop(name)

    def get(self):
        if on_get:
            on_get()
        return self.__dict__[store]

    def set_(self, value):
        if on_set:
            on_set(value)
        self.__dict__[store] = value

    obj.__class__ = type(type(obj).__name__, (type(obj),), {name: property(get, set_)})


def spawn(name, fn, *args, **kwargs):
    box = {}

    def run():
        try:
            box["value"] = fn(*args, **kwargs)
        except BaseException as exc:  # noqa: BLE001
            box["error"] = exc

    t = threading.Thread(target=run, name=name, daemon=True)
    t.start()
    return t, box


def eventually(pred, timeout=T):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if pred():
            return True
        time.sleep(0.002)
    return pred()


def sleepers(q):
    """Workers waiting on the buffer's condition and not yet woken."""
    return len(q._buffer._cond._waiters)


def is_worker(th):
    return th.name.startswith("toolq-worker")


def busy(q):
    """Occupy one worker until the returned gate is set."""
    gate, started, who = threading.Event(), threading.Event(), []

    def block():
        who.append(threading.current_thread())
        started.set()
        gate.wait(T)

    q.submit(block)
    assert started.wait(T)
    return gate, who[0]


def shutdown_within(q, seconds=T):
    t = threading.Thread(target=q.shutdown, kwargs={"wait": True}, daemon=True)
    t.start()
    t.join(seconds)
    return not t.is_alive()


def resolves(fut, seconds=1.0):
    try:
        fut.result(timeout=seconds)
        return True
    except TimeoutError:
        return False


# ---------------------------------------------------------------- put_many: checks before and under the lock
def _second_submit_races_past_the_limit(pauser):
    """max_pending=1, one worker busy. Submit A passes the check before the
    lock while the queue is empty, then stops; submit B fills the queue; A
    goes on. A must be refused."""
    q = ToolQueue(num_workers=1, batch_size=1, max_pending=1)
    gate, _ = busy(q)
    pa = pauser.at("put_many", "with self._cond:", thread="A")
    a, box = spawn("A", q.submit, lambda: "a")
    assert pa.reached.wait(T)
    q.submit(lambda: "b")
    pa.go.set()
    a.join(T)
    accepted = "value" in box
    gate.set()
    assert shutdown_within(q)
    assert not accepted, "two tasks waiting with max_pending=1: QueueFull not raised"
    assert isinstance(box["error"], QueueFull)


def test_m09_1_G7_racing_submits_cannot_pass_the_limit(pauser):
    _second_submit_races_past_the_limit(pauser)


def test_m09_3_G7_racing_submits_cannot_pass_the_limit(pauser):
    _second_submit_races_past_the_limit(pauser)


def _submit_racing_shutdown(pauser):
    """Submit A passes the check before the lock, then stops. shutdown(wait=True)
    runs to the end (the idle worker exits). A goes on: it must be refused, or
    its task must still run."""
    q = ToolQueue(num_workers=1, batch_size=1)
    assert eventually(lambda: sleepers(q) == 1)
    pa = pauser.at("put_many", "with self._cond:", thread="A")
    a, box = spawn("A", q.submit, lambda: "a")
    assert pa.reached.wait(T)
    assert shutdown_within(q)
    pa.go.set()
    a.join(T)
    if "error" in box:
        assert isinstance(box["error"], RuntimeError)
    else:
        assert resolves(box["value"]), "a task was accepted after shutdown and never ran"


def test_m09_2_G1_submit_racing_shutdown_is_refused_or_run(pauser):
    _submit_racing_shutdown(pauser)


def test_m09_4_G1_submit_racing_shutdown_is_refused_or_run(pauser):
    _submit_racing_shutdown(pauser)


# ---------------------------------------------------------------- take_batch: early exit
def test_m09_5_G1_task_accepted_just_before_shutdown_runs(pauser):
    """The worker comes back for more and is stopped at the first read of the
    closed flag in take_batch. Meanwhile a task is accepted and the queue is
    shut down. The worker must still run the task."""
    q = ToolQueue(num_workers=1, batch_size=1)
    gate, worker = busy(q)
    paused, go = threading.Event(), threading.Event()
    armed = [True]

    def on_get():
        if armed[0] and threading.current_thread() is worker and sys._getframe(2).f_code.co_name == "take_batch":
            armed[0] = False
            paused.set()
            go.wait(WAIT)

    hook_attr(q._buffer, "_closed", on_get=on_get)
    gate.set()
    assert paused.wait(T)
    f = q.submit(lambda: "x")
    q.shutdown(wait=False)
    go.set()
    assert resolves(f), "the worker left with an accepted task still waiting"
    assert shutdown_within(q)


# ---------------------------------------------------------------- idle count and shutdown
# d09-13 (dropped: it hangs the repo's own tests) fails the first test here.
def test_d09_13_G1_shutdown_after_a_stolen_wakeup(pauser):
    """Two workers. The sleeping one is woken for task x but stopped before it
    takes the lock back; the other worker comes back from its call and takes
    x first. The robbed worker goes back to sleep. shutdown(wait=True) must
    still wake both and return."""
    q = ToolQueue(num_workers=2, batch_size=1)
    gate, busy_worker = busy(q)
    assert eventually(lambda: sleepers(q) == 1)
    pw = pauser.at("wait", "gotit = True", thread=lambda th: is_worker(th) and th is not busy_worker, where="threading")
    f = q.submit(lambda: "x")
    assert pw.reached.wait(T)
    gate.set()
    assert f.result(timeout=T) == "x"
    assert eventually(lambda: sleepers(q) == 1)
    pw.go.set()
    assert eventually(lambda: sleepers(q) == 2)
    assert shutdown_within(q, 2), "shutdown(wait=True) never returned: a sleeping worker was not woken"


def test_m09_6_G1_worker_falling_asleep_during_shutdown_is_woken(pauser):
    """Two workers, one asleep and one busy. shutdown is stopped where close
    takes the lock; the busy worker finishes and goes to sleep too. close
    must wake both."""
    q = ToolQueue(num_workers=2, batch_size=1)
    gate, _ = busy(q)
    assert eventually(lambda: sleepers(q) == 1)
    pc = pauser.at("close", "with self._cond:", thread="S")
    s, _ = spawn("S", q.shutdown)
    assert pc.reached.wait(T)
    gate.set()
    assert eventually(lambda: sleepers(q) == 2)
    pc.go.set()
    s.join(2)
    assert not s.is_alive(), "shutdown(wait=True) never returned: a sleeping worker was not woken"


def test_m09_7_G1_task_accepted_while_shutdown_starts_runs(pauser):
    """Submit A is stopped inside put_many's lock region, just before it
    pushes its task. shutdown starts, and the busy worker comes back for
    more. Once A finishes, its task must run."""
    q = ToolQueue(num_workers=1, batch_size=1)
    gate, worker = busy(q)
    pp = pauser.at("_push", "heapq.heappush", thread="A")
    a, box = spawn("A", q.submit, lambda: "x")
    assert pp.reached.wait(T)
    spawn("S", q.shutdown, wait=False)
    eventually(lambda: q._buffer._closed, timeout=0.5)
    gate.set()
    eventually(lambda: not worker.is_alive(), timeout=0.5)
    pp.go.set()
    a.join(T)
    assert "value" in box, box
    assert resolves(box["value"]), "the task was accepted but no worker was left to run it"


# ---------------------------------------------------------------- order (G2'), dropped candidates
# d09-11 and d09-12 fail these tests, which check order against the moment a
# task enters the buffer's lock region. No caller can see that moment, so the
# two variants were dropped (see pr09.yaml, dropped_candidates). The tests stay
# as a record and as checks of the correct code.
def test_d09_11_G2_concurrent_submits_start_in_acceptance_order(pauser):
    """One worker, batch size 1, busy. Submit A stops just before the lock;
    submit B is accepted; then A. B must start first."""
    q = ToolQueue(num_workers=1, batch_size=1)
    gate, _ = busy(q)
    order = []
    pa = pauser.at("put_many", "with self._cond:", thread="A")
    a, box = spawn("A", q.submit, order.append, "a")
    assert pa.reached.wait(T)
    fb = q.submit(order.append, "b")
    pa.go.set()
    a.join(T)
    gate.set()
    fb.result(timeout=T)
    box["value"].result(timeout=T)
    assert order == ["b", "a"]
    assert shutdown_within(q)


def test_d09_12_G2_retry_goes_behind_a_task_accepted_meanwhile(pauser):
    """One worker, batch size 1. Call a fails once. The worker is stopped
    just before requeue takes the lock; b is accepted; then the retry goes
    back. b must start before a's retry."""
    q = ToolQueue(num_workers=1, batch_size=1)
    order = []

    def a():
        order.append("a")
        if order.count("a") == 1:
            raise ConnectionError("transient")

    pr = pauser.at("requeue", "with self._cond:", thread=is_worker)
    fa = q.submit(a, retries=1)
    assert pr.reached.wait(T)
    fb = q.submit(order.append, "b")
    pr.go.set()
    fa.result(timeout=T)
    fb.result(timeout=T)
    assert order == ["a", "b", "a"]
    assert shutdown_within(q)


# ---------------------------------------------------------------- groups (G6)
def _two_calls_in_turn():
    """A group of two calls on two workers; each call returns once its gate is set."""
    gx, gy = threading.Event(), threading.Event()

    def call(gate, value, fail):
        gate.wait(T)
        if fail:
            raise KeyError(value)
        return value

    return gx, gy, call


def test_m09_8_G6_group_result_has_every_value(pauser, groups):
    """Call x finishes first; its callback is stopped where it stores x's
    result. Then call y finishes. The group must resolve to [x, y]."""
    q = ToolQueue(num_workers=2, batch_size=1)
    gx, gy, call = _two_calls_in_turn()
    ps = pauser.at("on_call_done", "self._results[index] = fut.result()",
                   until=lambda: bool(groups) and groups[0].future.done())
    g = q.submit_group([(call, gx, "x", False), (call, gy, "y", False)])
    gx.set()
    assert ps.reached.wait(T)
    gy.set()
    assert g.result(timeout=T) == ["x", "y"]
    assert shutdown_within(q)


def test_m09_9_G6_group_result_has_every_value(pauser, groups):
    """Call x finishes first; its callback is stopped where it counts itself.
    Call y finishes and counts itself. The group must resolve to [x, y]."""
    q = ToolQueue(num_workers=2, batch_size=1)
    gx, gy, call = _two_calls_in_turn()
    pc = pauser.at("on_call_done", "next(self._succeeded)",
                   until=lambda: bool(groups) and repr(groups[0]._succeeded) == "count(2)")
    g = q.submit_group([(call, gx, "x", False), (call, gy, "y", False)])
    gx.set()
    assert pc.reached.wait(T)
    gy.set()
    assert g.result(timeout=T) == ["x", "y"]
    assert shutdown_within(q)


def test_m09_10_G6_two_failures_resolve_the_group_once(pauser, groups):
    _two_failures_resolve_the_group_once(pauser, groups)


def test_m09_11_G6_two_failures_resolve_the_group_once(pauser, groups):
    _two_failures_resolve_the_group_once(pauser, groups, at="self._failed = True")


def _two_failures_resolve_the_group_once(pauser, groups, at="self.future.set_exception(exc)"):
    """Calls x and y both fail. x's callback is stopped just before it fails
    the group (or marks it failed); y's callback runs. The group future must get exactly one
    resolution attempt."""
    q = ToolQueue(num_workers=2, batch_size=1)
    gx, gy, call = _two_calls_in_turn()
    later = {}
    first = pauser.at("on_call_done", at, until=lambda: later["second"].reached.is_set())
    later["second"] = pauser.at("on_call_done", at, pause=False)
    g = q.submit_group([(call, gx, "x", True), (call, gy, "y", True)])
    gx.set()
    first.reached.wait(WAIT)  # the correct code may have no such line
    gy.set()
    with pytest.raises(KeyError):
        g.result(timeout=T)
    assert shutdown_within(q)  # joins the workers, so both callbacks are done
    assert groups[0].attempts == ["set_exception"], f"group future resolution attempts: {groups[0].attempts}"


def test_m09_12_G6_calls_finishing_together_resolve_the_group(groups):
    """x's callback is stopped as it writes the success count; y's callback
    counts too. The group must still resolve."""
    q = ToolQueue(num_workers=2, batch_size=1)
    gx, gy, call = _two_calls_in_turn()
    g = q.submit_group([(call, gx, "x", False), (call, gy, "y", False)])
    grp = groups[0]
    writes, first_paused, second_wrote = [], threading.Event(), threading.Event()

    def on_set(value):
        if not is_worker(threading.current_thread()):
            return
        writes.append(value)
        if len(writes) == 1:
            first_paused.set()
            second_wrote.wait(WAIT)
        else:
            second_wrote.set()

    hook_attr(grp, "_succeeded", on_set=on_set)
    gx.set()
    first_paused.wait(WAIT)
    gy.set()
    assert g.result(timeout=2) == ["x", "y"], "the group never resolved"
    assert shutdown_within(q)
