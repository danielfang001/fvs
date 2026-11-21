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
    t, _ = spawn("shutdown", q.shutdown, wait=True)
    t.join(seconds)
    return not t.is_alive()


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
            except RuntimeError:
                return
            except BaseException as exc:  # noqa: BLE001
                bad.append(("G1", f"submit raised {exc!r}"))
                return

    bad = []
    ts = [spawn(n, submitter, n)[0] for n in ("A", "B")]
    time.sleep(r.random() * 0.002)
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


SCENARIOS = [submit_racing_shutdown, wake_and_sleep, shutdown_while_busy, racing_submits_at_the_limit,
             group_calls, order_one_worker, no_double_run, retry_while_shutting_down,
             retry_while_another_worker_takes, failing_retries_among_fillers,
             drain_after_shutdown, last_submit_then_shutdown]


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
