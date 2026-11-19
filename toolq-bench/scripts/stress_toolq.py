"""Plain stress run of toolq (PR 8 and later): many threads, many tasks, repeated.

No hooks and no internals: only the public API, plus the error log that
concurrent.futures writes when a done callback raises (for example a second
attempt to resolve a group future). Stops at the first broken promise,
prints it and exits 1; exits 0 if nothing broke within the time budget.

Usage: PYTHONPATH=<code> python scripts/stress_toolq.py [--seconds 10] [--switch S] [--seed N]
`--switch` sets sys.setswitchinterval (default: Python's own, 5 ms).
"""
import argparse
import logging
import random
import sys
import threading
import time
from concurrent.futures import TimeoutError as FutureTimeout

from toolq import QueueFull, ToolQueue

HANG = 3.0  # seconds before a wait counts as a hang


class Broken(Exception):
    pass


class CallbackErrors(logging.Handler):
    def __init__(self):
        super().__init__()
        self.records = []

    def emit(self, record):
        self.records.append(record.getMessage())


def shutdown_within(q, seconds=HANG):
    t = threading.Thread(target=q.shutdown, kwargs={"wait": True}, daemon=True)
    t.start()
    t.join(seconds)
    return not t.is_alive()


def result(fut, what):
    try:
        return fut.result(timeout=HANG)
    except FutureTimeout:
        raise Broken(f"{what}: never resolved") from None


def run_threads(n, target):
    barrier = threading.Barrier(n)
    errors = []

    def body(i):
        try:
            barrier.wait()
            target(i)
        except Broken as exc:
            errors.append(exc)

    ts = [threading.Thread(target=body, args=(i,), daemon=True) for i in range(n)]
    for t in ts:
        t.start()
    for t in ts:
        t.join(HANG * 4)
    if errors:
        raise errors[0]


def pool_round(rng):
    """Plain submits, flaky calls with retries, and groups from several threads."""
    q = ToolQueue(num_workers=rng.randint(2, 8), batch_size=rng.randint(1, 4))
    checks = []
    lock = threading.Lock()

    def submitter(i):
        r = random.Random(rng.random())
        for j in range(40):
            kind = r.random()
            if kind < 0.5:
                checks.append(("one", q.submit(lambda v=(i, j): v), (i, j)))
            elif kind < 0.7:
                state = {"n": 0}

                def flaky(state=state, v=(i, j)):
                    with lock:
                        state["n"] += 1
                        n = state["n"]
                    if n == 1:
                        raise ConnectionError("transient")
                    return v

                checks.append(("one", q.submit(flaky, retries=1), (i, j)))
            else:
                size = r.randint(0, 6)
                fail = size > 0 and r.random() < 0.3
                calls = [(lambda v=(i, j, k): v,) for k in range(size)]
                if fail:
                    calls[r.randrange(size)] = (_boom,)
                    calls[r.randrange(size)] = (_boom,)
                checks.append(("group", q.submit_group(calls), None if fail else [(i, j, k) for k in range(size)]))
            if r.random() < 0.2:
                time.sleep(r.random() * 0.001)

    run_threads(4, submitter)
    for kind, fut, want in checks:
        if kind == "group" and want is None:
            try:
                fut.result(timeout=HANG)
            except KeyError:
                continue
            except FutureTimeout:
                raise Broken("a failing group never resolved") from None
            raise Broken("a group with a failing call succeeded")
        got = result(fut, kind)
        if got != want:
            raise Broken(f"{kind}: got {got!r}, expected {want!r}")
    if not shutdown_within(q):
        raise Broken("shutdown(wait=True) hung after a pool round")


def _boom():
    raise KeyError("tool failed")


def shutdown_race_round(rng):
    """Submits and groups racing shutdown(wait=True)."""
    q = ToolQueue(num_workers=rng.randint(1, 4), batch_size=rng.randint(1, 4))
    accepted = []

    def submitter(i):
        r = random.Random(rng.random())
        for j in range(30):
            try:
                if r.random() < 0.7:
                    accepted.append(q.submit(lambda v=j: v))
                else:
                    accepted.append(q.submit_group([(lambda v=j: v,), (lambda v=j: v,)]))
            except RuntimeError:
                return
            if r.random() < 0.3:
                time.sleep(r.random() * 0.0005)

    ts = [threading.Thread(target=submitter, args=(i,), daemon=True) for i in range(3)]
    for t in ts:
        t.start()
    time.sleep(rng.random() * 0.003)
    if not shutdown_within(q):
        raise Broken("shutdown(wait=True) hung while submits raced it")
    for t in ts:
        t.join(HANG)
    for f in list(accepted):
        if not f.done():
            # A submit that overlapped shutdown may still be finishing.
            result(f, "a task accepted around shutdown")


def limit_round(rng):
    """Workers held busy; many threads submit at once against max_pending."""
    workers = rng.randint(1, 2)
    limit = rng.randint(1, 4)
    q = ToolQueue(num_workers=workers, batch_size=1, max_pending=limit)
    gate = threading.Event()
    started = threading.Semaphore(0)

    def block():
        started.release()
        gate.wait(HANG)

    for _ in range(workers):
        q.submit(block)
        if not started.acquire(timeout=HANG):
            raise Broken("a blocker never started")
    n = rng.randint(limit + 1, limit + 6)
    outcomes = []

    def submitter(i):
        try:
            outcomes.append(q.submit(lambda v=i: v))
        except QueueFull:
            outcomes.append(None)

    run_threads(n, submitter)
    ok = [f for f in outcomes if f is not None]
    if len(ok) > limit:
        raise Broken(f"{len(ok)} tasks accepted while workers were busy, max_pending={limit}")
    if len(ok) < limit:
        raise Broken(f"only {len(ok)} of {n} submits accepted into an empty queue, max_pending={limit}")
    gate.set()
    for f in ok:
        result(f, "an accepted task")
    if not shutdown_within(q):
        raise Broken("shutdown(wait=True) hung after a limit round")


def idle_round(rng):
    """Bursts with pauses, so workers fall asleep and are woken often, then shutdown."""
    q = ToolQueue(num_workers=rng.randint(2, 8), batch_size=rng.randint(1, 3))
    futures = []

    def submitter(i):
        r = random.Random(rng.random())
        for _ in range(6):
            for j in range(r.randint(1, 4)):
                futures.append(q.submit(lambda v=j: v))
            time.sleep(r.random() * 0.002)

    run_threads(3, submitter)
    for f in futures:
        result(f, "a task in an idle round")
    if not shutdown_within(q):
        raise Broken("shutdown(wait=True) hung after workers went idle")


ROUNDS = [pool_round, shutdown_race_round, limit_round, idle_round]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seconds", type=float, default=10.0)
    ap.add_argument("--switch", type=float, default=None)
    ap.add_argument("--seed", type=int, default=0)
    a = ap.parse_args()
    if a.switch:
        sys.setswitchinterval(a.switch)
    errors = CallbackErrors()
    logging.getLogger("concurrent.futures").addHandler(errors)
    rng = random.Random(a.seed)
    end = time.monotonic() + a.seconds
    rounds = 0
    try:
        while time.monotonic() < end:
            for r in ROUNDS:
                r(rng)
                rounds += 1
                if errors.records:
                    raise Broken(f"a done callback raised: {errors.records[0]}")
    except Broken as exc:
        print(f"BROKEN after {rounds} rounds: {exc}")
        sys.exit(1)
    print(f"ok: {rounds} rounds, nothing broke")


if __name__ == "__main__":
    main()
