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
    out = subprocess.run(["ps", "-A", "-o", "pgid=,rss="], capture_output=True, text=True).stdout
    return sum(int(r) for g, r in (l.split() for l in out.splitlines() if l.strip()) if int(g) == pgid)


p = subprocess.Popen(["bash", "-c", f"source {ROOT}/tools/env.sh && {cmd}"], start_new_session=True)


def on_term(signum, frame):
    # Killing memcap must also kill the command, which runs in its own session.
    try: os.killpg(p.pid, signal.SIGKILL)
    except ProcessLookupError: pass
    sys.exit(143)


signal.signal(signal.SIGTERM, on_term)
start = time.time()
while p.poll() is None:
    why = None
    if timeout and time.time() - start > timeout: why, code = "timeout", 124
    elif group_rss_kb(p.pid) > limit_kb: why, code = f"over {gb} GB", 137
    if why:
        os.killpg(p.pid, signal.SIGKILL); p.wait()
        print(f"MEMCAP: killed ({why})", file=sys.stderr); sys.exit(code)
    time.sleep(1)
sys.exit(p.returncode)
