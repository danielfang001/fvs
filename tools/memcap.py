#!/usr/bin/env python3
"""Run a command with a memory cap: kill its whole process group if total memory passes the limit.

usage: tools/memcap.py [--gb 4] [--timeout SECONDS] -- command args...
Exit code 137 and "MEMCAP: killed" on stderr if the cap was hit; 124 on timeout.
The command runs with tools/env.sh sourced.
"""
import os, signal, subprocess, sys, time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
args, gb, timeout = sys.argv[1:], 4.0, None
while args and args[0] != "--":
    if args[0] == "--gb": gb = float(args[1]); args = args[2:]
    elif args[0] == "--timeout": timeout = float(args[1]); args = args[2:]
    else: sys.exit(__doc__)
cmd = " ".join(args[1:])
limit_kb = gb * 1024 * 1024


def group_rss_kb(pgid):
    try:
        out = subprocess.run(["ps", "-A", "-o", "pgid=,rss="], capture_output=True, text=True).stdout
    except OSError:
        # Under sandbox-exec (the naive baselines' agents), ps can't run: it is setuid.
        return group_rss_kb_libproc(pgid)
    return sum(int(r) for g, r in (l.split() for l in out.splitlines() if l.strip()) if int(g) == pgid)


def group_rss_kb_libproc(pgid):
    """The same sum through macOS libproc, which needs no setuid program."""
    import ctypes, ctypes.util

    class TaskInfo(ctypes.Structure):  # struct proc_taskinfo
        _fields_ = [("virtual_size", ctypes.c_uint64), ("resident_size", ctypes.c_uint64)] + \
                   [(f"u{i}", ctypes.c_uint64) for i in range(4)] + [(f"i{i}", ctypes.c_int32) for i in range(12)]

    lib = ctypes.CDLL(ctypes.util.find_library("proc") or "/usr/lib/libproc.dylib")
    n = lib.proc_listpids(1, 0, None, 0)  # PROC_ALL_PIDS
    buf = (ctypes.c_int * (n // 4 + 256))()
    n = lib.proc_listpids(1, 0, buf, ctypes.sizeof(buf))
    total = 0
    for pid in buf[: n // 4]:
        try:
            if pid <= 0 or os.getpgid(pid) != pgid: continue
        except OSError:
            continue
        ti = TaskInfo()
        if lib.proc_pidinfo(pid, 4, 0, ctypes.byref(ti), ctypes.sizeof(ti)) == ctypes.sizeof(ti):  # PROC_PIDTASKINFO
            total += ti.resident_size // 1024
    return total


p = subprocess.Popen(["bash", "-c", f"source {ROOT}/tools/env.sh && {cmd}"], start_new_session=True)


def on_term(signum, frame):
    # Killing memcap must also kill the command, which runs in its own session.
    try: os.killpg(p.pid, signal.SIGKILL)
    except ProcessLookupError: pass
    sys.exit(143)


signal.signal(signal.SIGTERM, on_term)
start = time.monotonic()  # on macOS this stops while the laptop sleeps
while p.poll() is None:
    why = None
    if timeout and time.monotonic() - start > timeout: why, code = "timeout", 124
    elif group_rss_kb(p.pid) > limit_kb: why, code = f"over {gb} GB", 137
    if why:
        os.killpg(p.pid, signal.SIGKILL); p.wait()
        print(f"MEMCAP: killed ({why})", file=sys.stderr); sys.exit(code)
    time.sleep(1)
sys.exit(p.returncode)
