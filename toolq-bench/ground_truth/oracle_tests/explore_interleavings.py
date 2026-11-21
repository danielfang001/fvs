"""Interleaving explorer for toolq, PR 8 and later (HELD OUT: never shown to the engine).

Runs small scenarios, one or more per guarantee, many times. In each run a
tracer (sys.settrace, with opcode events) makes threads give up the CPU at
random points inside toolq's code: before a line, or between two bytecodes
of one line (so `x += 1`, or two reads in one condition, can be split). The
points and pause lengths come from a seeded random generator per thread, so
a seed fixes the pattern of forced switches. It does not fix the OS
scheduler, so a seed that breaks a variant once may not break it every time;
run many seeds.

Each scenario checks what callers can see (results, exceptions, hangs, the
error log concurrent.futures writes when a done callback raises) against the
ledger guarantees. A broken check is reported with its guarantee.

Usage: PYTHONPATH=<code> python explore_interleavings.py [--seeds 200] [--start 0] [--first] [--quiet]
Exit code 1 if any check broke. `--first` stops at the first broken check.
"""
import argparse
import logging
import os
import random
import sys
import threading
import time
from concurrent.futures import TimeoutError as FutureTimeout

import toolq
from toolq import QueueFull, ToolQueue

TOOLQ_DIR = os.path.dirname(toolq.__file__)
HANG = 2.0  # seconds before a wait counts as a hang


# ---------------------------------------------------------------- forced switches
class Noise:
    def __init__(self):
        self.seed = None
        self.p_line = 0.15
        self.p_op = 0.04
        self.max_pause = 0.0004
        self.only = None  # if set, pause only threads whose name starts with this
        self.local = threading.local()

    def rng(self):
        r = getattr(self.local, "rng", None)
        if r is None or getattr(self.local, "seed", None) != self.seed:
            name = threading.current_thread().name
            r = random.Random(f"{self.seed}/{name}")
            self.local.rng, self.local.seed = r, self.seed
        return r

    def maybe_switch(self, p):
        if self.seed is None:
            return
        if self.only and not threading.current_thread().name.startswith(self.only):
            return
        r = self.rng()
        if r.random() < p:
            time.sleep(0 if r.random() < 0.6 else r.random() * self.max_pause)

    def local_trace(self, frame, event, arg):
        if event == "line":
            frame.f_trace_opcodes = True
            self.maybe_switch(self.p_line)
        elif event == "opcode":
            self.maybe_switch(self.p_op)
        return self.local_trace

    def global_trace(self, frame, event, arg):
        if frame.f_code.co_filename.startswith(TOOLQ_DIR):
            frame.f_trace_opcodes = True
            return self.local_trace
        return None


NOISE = Noise()


class CallbackErrors(logging.Handler):
    def __init__(self):
        super().__init__()
        self.records = []

    def emit(self, record):
        self.records.append(record.getMessage())


CB_ERRORS = CallbackErrors()


# ---------------------------------------------------------------- helpers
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


def shutdown_within(q, seconds=HANG):
    """True if shutdown(wait=True) returned in time. Raising counts as not returning."""
    t, box = spawn("shutdown", q.shutdown, wait=True)
    t.join(seconds)
    return not t.is_alive() and "error" not in box


def outcome(fut, seconds=HANG):
    try:
        return ("ok", fut.result(timeout=seconds))
    except FutureTimeout:
        return ("hang", None)
    except BaseException as exc:  # noqa: BLE001
        return ("error", exc)


def busy(q):
    gate, started = threading.Event(), threading.Event()

    def block():
        started.set()
        gate.wait(HANG * 2)

    q.submit(block)
    started.wait(HANG)
    return gate


# ---------------------------------------------------------------- scenarios
# Each returns a list of (guarantee, message) for broken checks.
def submit_racing_shutdown(r):
    """G1', G4, G5: submits (one flaky) from two threads race shutdown(wait=True)."""
    q = ToolQueue(num_workers=r.randint(1, 2), batch_size=r.randint(1, 2))
    lock = threading.Lock()
    runs = {}
    accepted = []

    def flaky(key):
        with lock:
            runs[key] = runs.get(key, 0) + 1
            n = runs[key]
        if n == 1:
            raise ConnectionError("transient")
        return key

    def submitter(name):
        for i in range(3):
            key = f"{name}{i}"
            try:
                if i == 1:
                    accepted.append((key, q.submit(flaky, key, retries=1)))
                else:
                    accepted.append((key, q.submit(lambda k=key: k)))
            except RuntimeError as exc:
                if not closing.is_set():
                    bad.append(("G1", f"submit raised {exc!r} before shutdown was called"))
                return
            except BaseException as exc:  # noqa: BLE001
                bad.append(("G1", f"submit raised {exc!r}"))
                return

    bad = []
    closing = threading.Event()
    ts = [spawn(n, submitter, n)[0] for n in ("A", "B")]
    time.sleep(r.random() * 0.002)
    closing.set()
    if not shutdown_within(q):
        return bad + [("G1", "shutdown(wait=True) hung")]
    for t in ts:
        t.join(HANG)
    for key, f in accepted:
        if not f.done():
            # The submit may have overlapped shutdown; it must still resolve.
            kind, v = outcome(f)
            if kind == "hang":
                bad.append(("G1", f"accepted task {key} never resolved"))
                continue
        kind, v = outcome(f, 0)
        if kind != "ok" or v != key:
            bad.append(("G4" if key.endswith("1") else "G1", f"task {key}: {kind} {v!r}"))
    for key, n in runs.items():
        if n > 2:
            bad.append(("G5", f"flaky task {key} ran {n} times with retries=1"))
    return bad


def wake_and_sleep(r):
    """G1': workers fall asleep, are woken, fall asleep again; then shutdown."""
    q = ToolQueue(num_workers=r.randint(2, 3), batch_size=r.randint(1, 2))
    futures = []
    for burst in range(3):
        futures += [q.submit(lambda b=burst, i=i: (b, i)) for i in range(r.randint(1, 3))]
        time.sleep(r.random() * 0.002)
    bad = []
    for f in futures:
        if outcome(f)[0] != "ok":
            bad.append(("G1", "a task never resolved between bursts"))
            break
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung after workers slept"))
    return bad


def shutdown_while_busy(r):
    """G1': one worker busy, others asleep, a task goes in, shutdown starts."""
    q = ToolQueue(num_workers=r.randint(1, 3), batch_size=1)
    gate = busy(q)
    f = q.submit(lambda: "x")
    s, _ = spawn("S", q.shutdown, wait=True)
    time.sleep(r.random() * 0.002)
    gate.set()
    s.join(HANG)
    bad = []
    if s.is_alive():
        bad.append(("G1", "shutdown(wait=True) hung"))
    if outcome(f)[0] != "ok":
        bad.append(("G1", "a task accepted before shutdown never ran"))
    return bad


def racing_submits_at_the_limit(r):
    """G7, G7-int: workers busy, max_pending=m, more threads submit at once."""
    m = r.randint(1, 2)
    q = ToolQueue(num_workers=1, batch_size=1, max_pending=m)
    gate = busy(q)
    barrier = threading.Barrier(m + 2)
    out = []

    def submitter():
        barrier.wait(HANG)
        try:
            out.append(q.submit(lambda: None))
        except QueueFull:
            out.append(None)

    ts = [spawn(f"A{i}", submitter)[0] for i in range(m + 2)]
    for t in ts:
        t.join(HANG)
    ok = [f for f in out if f is not None]
    bad = []
    if len(ok) > m:
        bad.append(("G7-int", f"{len(ok)} tasks accepted with max_pending={m} and the worker busy"))
    if len(ok) < m:
        bad.append(("G7", f"only {len(ok)} accepted into an empty queue with max_pending={m}"))
    gate.set()
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    return bad


def group_calls(r):
    """G6: a group of 2-3 calls on 2-3 workers; all succeed, or two fail."""
    q = ToolQueue(num_workers=r.randint(2, 3), batch_size=1)
    n = r.randint(2, 3)
    fail = r.random() < 0.5
    gate = threading.Event()

    def call(i):
        gate.wait(HANG)
        if fail and i < 2:
            raise KeyError(i)
        return i * 10

    before = len(CB_ERRORS.records)
    g = q.submit_group([(call, i) for i in range(n)])
    time.sleep(r.random() * 0.001)
    gate.set()
    kind, v = outcome(g)
    bad = []
    if kind == "hang":
        bad.append(("G6", "the group never resolved"))
    elif fail and not (kind == "error" and isinstance(v, KeyError)):
        bad.append(("G6", f"a group with failing calls gave {kind} {v!r}"))
    elif not fail and v != [i * 10 for i in range(n)]:
        bad.append(("G6", f"group result {v!r}"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    if len(CB_ERRORS.records) > before:
        bad.append(("G6", f"a done callback raised: {CB_ERRORS.records[before]}"))
    return bad


def order_one_worker(r):
    """G2': one worker, batch size 1; priorities and a retry behind waiting tasks."""
    q = ToolQueue(num_workers=1, batch_size=1)
    order = []
    gate = busy(q)
    fs = [q.submit(order.append, name, priority=p) for name, p in [("low", 0), ("high", 5), ("low2", 0)]]
    gate.set()
    bad = []
    for f in fs:
        if outcome(f)[0] != "ok":
            return [("G1", "a task never ran")]
    if order != ["high", "low", "low2"]:
        bad.append(("G2", f"start order {order}"))
    order.clear()
    started, proceed = threading.Event(), threading.Event()

    def a():
        order.append("a")
        if order.count("a") == 1:
            started.set()
            proceed.wait(HANG)  # fails only after b is accepted
            raise ConnectionError("transient")

    fa = q.submit(a, retries=1)
    started.wait(HANG)
    fb = q.submit(order.append, "b")
    proceed.set()
    for f in (fa, fb):
        if outcome(f)[0] != "ok":
            return bad + [("G4", "the retried task or b never finished")]
    if order != ["a", "b", "a"]:
        bad.append(("G2", f"retry order {order}"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    return bad


def no_double_run(r):
    """G3, G1: many tasks on several workers; each runs once, never on two workers at once."""
    q = ToolQueue(num_workers=3, batch_size=r.randint(1, 3))
    lock = threading.Lock()
    seen = [0] * 12

    def work(i):
        with lock:
            seen[i] += 1
        return i

    fs = [q.submit(work, i) for i in range(12)]
    bad = []
    for i, f in enumerate(fs):
        kind, v = outcome(f)
        if kind != "ok" or v != i:
            bad.append(("G1", f"task {i}: {kind} {v!r}"))
            break
    if seen != [1] * 12:
        bad.append(("G3", f"run counts {seen}"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    return bad


def retry_while_shutting_down(r):
    """G1', G4: other workers asleep; a call fails while shutdown runs; its retry must still run."""
    q = ToolQueue(num_workers=r.randint(2, 4), batch_size=1)
    started, go = threading.Event(), threading.Event()
    runs = []

    def flaky():
        runs.append(1)
        if len(runs) == 1:
            started.set()
            go.wait(HANG)
            raise ConnectionError("transient")
        return "done"

    f = q.submit(flaky, retries=1)
    started.wait(HANG)
    time.sleep(0.001)  # the other workers fall asleep
    s, _ = spawn("S", q.shutdown, wait=True)
    time.sleep(r.random() * 0.001)
    go.set()
    s.join(HANG)
    bad = []
    if s.is_alive():
        bad.append(("G1", "shutdown(wait=True) hung after a retry during shutdown"))
    kind, v = outcome(f)
    if kind != "ok" or v != "done":
        bad.append(("G4", f"the retried call gave {kind} {v!r}"))
    return bad


def retry_while_another_worker_takes(r):
    """G1', G4: two workers, batch 1; a call fails just as the other worker takes the last waiting call."""
    q = ToolQueue(num_workers=2, batch_size=1)
    gate = busy(q)
    go = threading.Event()
    runs = []

    def flaky():
        runs.append(1)
        if len(runs) == 1:
            go.wait(HANG)
            raise ConnectionError("transient")
        return "done"

    f = q.submit(flaky, retries=1)
    time.sleep(0.002)
    b = q.submit(lambda: "b", priority=r.choice([-1, 0]))
    go.set()
    gate.set()
    bad = []
    kind, v = outcome(f)
    if kind != "ok" or v != "done":
        bad.append(("G4", f"the retried call gave {kind} {v!r}"))
    if outcome(b)[0] != "ok":
        bad.append(("G1", "a waiting call never ran"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    return bad


def failing_retries_among_fillers(r):
    """G5, G4: failing calls with retries=1 and fillers of mixed priority on 2-3 workers, with longer pauses."""
    nw = r.choice([2, 3])
    q = ToolQueue(num_workers=nw, batch_size=r.choice([1, 2]))
    lock = threading.Lock()
    runs = {}

    def always_fails(k):
        with lock:
            runs[k] = runs.get(k, 0) + 1
        raise ConnectionError("down")

    gates = [busy(q) for _ in range(nw)]
    fs = []
    for k in range(6):
        fs.append(q.submit(always_fails, k, retries=1, priority=r.choice([0, 1, 2])))
        fs.append(q.submit(lambda: None, priority=r.choice([0, 1])))
    saved = NOISE.max_pause
    NOISE.max_pause = 0.005  # long enough for another worker to take and run a call meanwhile
    try:
        for g in gates:
            g.set()
        for f in fs:
            outcome(f)
    finally:
        NOISE.max_pause = saved
    bad = []
    over = {k: n for k, n in runs.items() if n > 2}
    if over:
        bad.append(("G5", f"attempts with retries=1: {over}"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    return bad


def drain_after_shutdown(r):
    """G1': calls queued behind busy workers; shutdown(wait=True) while they drain the backlog."""
    nw = r.choice([2, 3])
    q = ToolQueue(num_workers=nw, batch_size=r.choice([1, 2, 3]))
    gates = [busy(q) for _ in range(nw)]
    fs = [q.submit(lambda i=i: i) for i in range(r.randint(3, 8))]
    s, _ = spawn("S", q.shutdown, wait=True)
    time.sleep(r.random() * 0.001)
    for g in gates:
        g.set()
    s.join(HANG)
    bad = []
    if s.is_alive():
        bad.append(("G1", "shutdown(wait=True) hung while draining"))
    for i, f in enumerate(fs):
        kind, v = outcome(f, 0 if not s.is_alive() else HANG)
        if kind != "ok" or v != i:
            bad.append(("G1", f"queued call {i} gave {kind} {v!r} after shutdown(wait=True) returned"))
            break
    return bad


def last_submit_then_shutdown(r):
    """G1': a worker finishes a call just as the last call is submitted and shutdown(wait=True) starts."""
    q = ToolQueue(num_workers=1, batch_size=1)
    gate = busy(q)
    saved = NOISE.max_pause, NOISE.p_op, NOISE.only
    NOISE.max_pause, NOISE.p_op, NOISE.only = 0.005, 0.15, "toolq-worker"  # long pauses, workers only
    try:
        gate.set()
        time.sleep(r.random() * 0.0002)
        x = q.submit(lambda: "x")
        done = shutdown_within(q)
    finally:
        NOISE.max_pause, NOISE.p_op, NOISE.only = saved
    bad = []
    if not done:
        bad.append(("G1", "shutdown(wait=True) hung"))
    elif not x.done():
        bad.append(("G1", "shutdown(wait=True) returned before the last accepted call ran"))
    return bad


def groups_at_the_limit(r):
    """G7, G6, G1': busy workers, max_pending; groups and single submits race for room."""
    m = r.randint(2, 4)
    nw = r.choice([1, 2])
    q = ToolQueue(num_workers=nw, batch_size=r.choice([1, 2]), max_pending=m)
    gates = [busy(q) for _ in range(nw)]
    lock = threading.Lock()
    ran = []
    out = []

    def call(tag):
        with lock:
            ran.append(tag)
        return tag

    def group_submitter(name, k):
        try:
            out.append((name, k, q.submit_group([(call, f"{name}{i}") for i in range(k)])))
        except QueueFull:
            out.append((name, k, None))

    def single_submitter(name):
        try:
            out.append((name, 1, q.submit(call, name)))
        except QueueFull:
            out.append((name, 1, None))

    ts = [spawn("G1", group_submitter, "g", r.randint(1, m))[0],
          spawn("G2", group_submitter, "h", r.randint(1, m))[0],
          spawn("S1", single_submitter, "s")[0]]
    for t in ts:
        t.join(HANG)
    bad = []
    accepted = sum(k for _, k, f in out if f is not None)
    if accepted > m:
        bad.append(("G7-int", f"{accepted} calls accepted with max_pending={m} and every worker busy"))
    for g in gates:
        g.set()
    for name, k, f in out:
        if f is None:
            continue
        kind, v = outcome(f)
        want = [f"{name}{i}" for i in range(k)] if k > 1 or name != "s" else name
        if kind != "ok" or v != want:
            bad.append(("G6" if name != "s" else "G1", f"{name}: {kind} {v!r}"))
    time.sleep(0.002)
    for name, k, f in out:
        if f is None and any(t.startswith(name) for t in ran):
            bad.append(("G7", f"a rejected submission {name} ran a call"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    return bad


def cancel_while_queued(r):
    """G1': callers cancel queued calls while the dispatcher hands them out; the rest still run."""
    nw = r.choice([1, 2, 3])
    q = ToolQueue(num_workers=nw, batch_size=r.choice([1, 2, 3]))
    gates = [busy(q) for _ in range(nw)] if r.random() < 0.5 else []
    fs = [q.submit(lambda i=i: i, priority=r.choice([0, 1])) for i in range(6)]
    cancelled = set()

    def canceller():
        for i in r.sample(range(6), 3):
            if fs[i].cancel():
                cancelled.add(i)

    c, _ = spawn("C", canceller)
    for g in gates:
        g.set()
    c.join(HANG)
    bad = []
    for i, f in enumerate(fs):
        kind, v = outcome(f)
        if i in cancelled:
            if not f.cancelled():
                bad.append(("G1", f"call {i} was cancelled, then {kind} {v!r}"))
        elif kind != "ok" or v != i:
            bad.append(("G1", f"call {i}: {kind} {v!r}"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung with cancelled calls"))
    return bad


def cancel_then_submit(r):
    """G1': calls queued behind busy workers are cancelled; calls submitted afterwards must still run."""
    nw = r.choice([1, 2])
    q = ToolQueue(num_workers=nw, batch_size=r.choice([1, 2, 3]))
    gates = [busy(q) for _ in range(nw)]
    queued = [q.submit(lambda: "x") for _ in range(r.randint(1, 4))]
    for f in queued:
        if r.random() < 0.8:
            f.cancel()
    for g in gates:
        g.set()
    time.sleep(r.random() * 0.002)
    later = [q.submit(lambda i=i: i) for i in range(r.randint(1, 3))]
    bad = []
    for i, f in enumerate(later):
        kind, v = outcome(f)
        if kind != "ok" or v != i:
            bad.append(("G1", f"call {i} submitted after cancels: {kind} {v!r}"))
            break
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung after cancels"))
    return bad


def submit_as_worker_frees(r):
    """G2': one worker, batch 1; a submit races the worker becoming free. The next call to start must be
    the best one waiting when the worker became free, not the newcomer."""
    q = ToolQueue(num_workers=1, batch_size=1)
    order = []
    gate = busy(q)
    fs = [q.submit(order.append, "low", priority=0), q.submit(order.append, "high", priority=5)]
    late = []
    s, _ = spawn("L", lambda: late.append(q.submit(order.append, "mid", priority=3)))
    time.sleep(r.random() * 0.0005)
    gate.set()
    s.join(HANG)
    bad = []
    for f in fs + late:
        if outcome(f)[0] != "ok":
            return [("G1", "a call never ran")]
    if order and order[0] != "high":
        bad.append(("G2", f"start order {order}: the worker became free with high and low waiting"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    return bad


def retry_keeps_its_place(r):
    """G2'-int: one worker, batch 2. A retry re-enters behind b; c is accepted after it. Equal priorities are
    taken in the order they entered: b, then the retry, then c."""
    q = ToolQueue(num_workers=1, batch_size=2)
    order = []
    fail_go, x_started, x_go = threading.Event(), threading.Event(), threading.Event()
    runs = []

    def a():
        runs.append(1)
        order.append("a")
        if len(runs) == 1:
            fail_go.wait(HANG)
            raise ConnectionError("transient")

    def x():
        order.append("x")
        x_started.set()  # a's retry is already back in the queue
        x_go.wait(HANG)

    gate = busy(q)
    fa = q.submit(a, retries=1)
    fx = q.submit(x)  # taken with a, in one batch
    gate.set()
    for _ in range(int(HANG * 1000)):
        if runs:
            break
        time.sleep(0.001)
    fb = q.submit(order.append, "b")
    fail_go.set()
    x_started.wait(HANG)
    time.sleep(r.random() * 0.001)
    fc = q.submit(order.append, "c")
    x_go.set()
    bad = []
    for f in (fa, fx, fb, fc):
        if outcome(f)[0] != "ok":
            return [("G1", "a call never finished")]
    if order != ["a", "x", "b", "a", "c"]:
        bad.append(("G2'-int", f"start order {order}: the retry re-entered before c was accepted"))
    if not shutdown_within(q):
        bad.append(("G1", "shutdown(wait=True) hung"))
    return bad


def two_shutdowns_with_retries(r):
    """G1', G4: shutdown(wait=False) and shutdown(wait=True) overlap while flaky calls retry in batches."""
    nw = r.choice([2, 3])
    q = ToolQueue(num_workers=nw, batch_size=r.choice([1, 2, 3]))
    lock = threading.Lock()
    runs = {}

    def flaky(k, fails):
        with lock:
            runs[k] = runs.get(k, 0) + 1
            n = runs[k]
        if n <= fails:
            raise ConnectionError("transient")
        return k

    fs = []
    for k in range(r.randint(3, 7)):
        fails = r.choice([0, 1, 2])
        fs.append((k, fails, q.submit(flaky, k, fails, retries=2, priority=r.choice([0, 1]))))
    time.sleep(r.random() * 0.002)
    a, _ = spawn("S0", q.shutdown, wait=False)
    s, _ = spawn("S1", q.shutdown, wait=True)
    s.join(HANG)
    a.join(HANG)
    bad = []
    if s.is_alive():
        bad.append(("G1", "shutdown(wait=True) hung"))
    for k, fails, f in fs:
        kind, v = outcome(f, 0 if not s.is_alive() else HANG)
        if kind != "ok" or v != k:
            bad.append(("G4", f"call {k} failing {fails} times with retries=2: {kind} {v!r}"))
            break
    over = {k: n for k, n in runs.items() if n > 3}
    if over:
        bad.append(("G5", f"attempts with retries=2: {over}"))
    return bad


SCENARIOS = [submit_racing_shutdown, wake_and_sleep, shutdown_while_busy, racing_submits_at_the_limit,
             group_calls, order_one_worker, no_double_run, retry_while_shutting_down,
             retry_while_another_worker_takes, failing_retries_among_fillers,
             drain_after_shutdown, last_submit_then_shutdown, groups_at_the_limit,
             cancel_while_queued, two_shutdowns_with_retries, cancel_then_submit,
             submit_as_worker_frees, retry_keeps_its_place]


def run_seed(seed):
    r = random.Random(seed)
    broken = []
    for sc in SCENARIOS:
        NOISE.seed = f"{seed}/{sc.__name__}"
        try:
            for g, msg in sc(r):
                broken.append((g, sc.__name__, msg))
        finally:
            NOISE.seed = None
    return broken


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seeds", type=int, default=200)
    ap.add_argument("--start", type=int, default=0)
    ap.add_argument("--first", action="store_true", help="stop at the first broken check")
    ap.add_argument("--quiet", action="store_true")
    a = ap.parse_args()
    logging.getLogger("concurrent.futures").addHandler(CB_ERRORS)
    sys.settrace(NOISE.global_trace)
    threading.settrace(NOISE.global_trace)
    found = {}
    done = 0
    for seed in range(a.start, a.start + a.seeds):
        broken = run_seed(seed)
        done += 1
        for g, sc, msg in broken:
            if g not in found:
                found[g] = (seed, sc, msg)
                if not a.quiet:
                    print(f"BROKEN {g} at seed {seed} in {sc}: {msg}", flush=True)
        if broken and a.first:
            break
    sys.settrace(None)
    threading.settrace(None)
    if found:
        print(f"broken: {' '.join(sorted(found))} ({done} seeds run)")
        sys.exit(1)
    print(f"ok: {done} seeds, nothing broke")


if __name__ == "__main__":
    main()
