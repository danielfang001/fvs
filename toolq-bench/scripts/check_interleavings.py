"""Validate the interleaving variants of a PR (PR 9 so far).

For the correct code and for each variant in ground_truth/prs/prNN.yaml, run:
  (a) the repo's own tests (versions/prNN/tests, edited like the code),
  (b) the oracle tests for the guarantees in force (test_guarantees.py),
  (c) every forcing test (test_prNN_interleavings.py).
Expected: the correct code and the harmless variants pass everything; each
harmful variant passes (a) and fails its own forcing test, the one named
test_<id with _ for ->_... . A harmful variant that fails (a) is too easy.

With --explore N, every variant also gets N seeds of the interleaving
explorer (ground_truth/oracle_tests/explore_interleavings.py): the correct
code and the harmless variants must survive all of them; for a harmful
variant the result is recorded (explorer_detects). A variant listed without
a forcing test of its own (for example one made mechanically) counts as a
real bug only if the explorer breaks a guarantee on it.

With --stress S, each harmful variant also gets a plain stress run
(scripts/stress_toolq.py, no hooks) of S seconds, once with Python's default
switch interval and once with sys.setswitchinterval(1e-6). --write stores the
results in the PR's yaml as stress_detects and stress_detects_fast_switch.

Usage: python scripts/check_interleavings.py [--pr 9] [--explore 300] [--stress 10] [--write] [--jobs 4] [--repeat N]
"""
import argparse
import re
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check_bench import ORACLE, ROOT, apply_edits, run_pytest  # noqa: E402

STRESS = ROOT / "scripts" / "stress_toolq.py"
EXPLORER = ORACLE / "explore_interleavings.py"


def explore(code_dir, seeds, first):
    cmd = [sys.executable, str(EXPLORER), "--seeds", str(seeds), "--quiet"] + (["--first"] if first else [])
    env = {"PYTHONPATH": str(code_dir), "PYTHONDONTWRITEBYTECODE": "1", "PATH": "/usr/bin:/bin"}
    try:
        proc = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=seeds * 3 + 120)
    except subprocess.TimeoutExpired:
        return True, "explorer timed out"
    return proc.returncode != 0, (proc.stdout + proc.stderr).strip().splitlines()[-1] if (proc.stdout + proc.stderr).strip() else ""


def forcing_name(mid):
    return "test_" + mid.replace("-", "_") + "_"


def stress(code_dir, seconds, switch, seed):
    cmd = [sys.executable, str(STRESS), "--seconds", str(seconds), "--seed", str(seed)]
    if switch:
        cmd += ["--switch", str(switch)]
    env = {"PYTHONPATH": str(code_dir), "PYTHONDONTWRITEBYTECODE": "1", "PATH": "/usr/bin:/bin"}
    try:
        proc = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=seconds + 60)
    except subprocess.TimeoutExpired:
        return True, "stress run itself timed out"
    return proc.returncode != 0, (proc.stdout + proc.stderr).strip().splitlines()[-1:] or [""]


def check_variant(pr, version, forcing, m, repeat, stress_seconds, explore_seeds, forcing_tests):
    """Returns (row, problems, stress results)."""
    problems = []
    mid = m["id"] if m else "correct"
    code = apply_edits(version, m["edits"]) if m else version
    try:
        failed = {"repo": set(), "oracle": set(), "forcing": set()}
        for _ in range(repeat):
            for label, path in [("repo", code / "tests"), ("oracle", ORACLE / "test_guarantees.py"), ("forcing", forcing)]:
                rc, names, out = run_pytest(code, pr, path)
                if rc != 0 and not names:
                    names = [f"<pytest exit {rc}: {out[-300:]}>"]
                failed[label].update(names)
        harmful = m is not None and m["guarantee"] is not None
        own = [n for n in failed["forcing"] if m and n.startswith(forcing_name(mid))]
        has_forcing = m is not None and any(t.startswith(forcing_name(mid)) for t in forcing_tests)
        result = {}
        explored = None
        if explore_seeds:
            explored = explore(code, explore_seeds, first=harmful)
            if harmful:
                result["explorer_detects"] = explored
        if not harmful:
            for label, names in failed.items():
                if names:
                    problems.append(f"{mid}: {label} tests failed: {sorted(names)}")
            if explored and explored[0]:
                problems.append(f"{mid}: the explorer broke a check: {explored[1]}")
        else:
            if failed["repo"]:
                problems.append(f"{mid}: fails the repo's own tests (too easy): {sorted(failed['repo'])}")
            if has_forcing and not own:
                problems.append(f"{mid}: its forcing test {forcing_name(mid)}* did not fail")
            if not has_forcing and not (explored and explored[0]):
                problems.append(f"{mid}: no forcing test of its own, and the explorer broke nothing"
                                + ("" if explore_seeds else " (run with --explore N)"))
        if harmful and stress_seconds:
            for key, switch in [("stress_detects", None), ("stress_detects_fast_switch", 1e-6)]:
                hit, msg = stress(code, stress_seconds, switch, seed=1)
                result[key] = (hit, msg)
        row = (
            mid,
            (m["guarantee"] or "harmless") if m else "-",
            ",".join(sorted(failed["repo"])) or "pass",
            str(len(failed["oracle"])) + " failed" if failed["oracle"] else "pass",
            "own fails" if own else ("pass" if not failed["forcing"] else f"{len(failed['forcing'])} failed"),
            "-" if explored is None else (explored[1] if explored[0] else "pass"),
        )
        return row, problems, result
    finally:
        if m:
            shutil.rmtree(code, ignore_errors=True)


def write_stress(spec_file, results):
    text = spec_file.read_text()
    for mid, res in results.items():
        block = re.search(rf"^- id: {re.escape(mid)}\n(?:  .*\n|    .*\n)*", text, re.M)
        if not block:
            continue
        item = re.sub(r"^  (stress_detects|stress_detects_fast_switch|explorer_detects): .*\n", "", block.group(0), flags=re.M)
        lines = "".join(f"  {k}: {'true' if v[0] else 'false'}\n" for k, v in sorted(res.items()))
        item = re.sub(r"^(  guarantee: .*\n)", lambda g: g.group(1) + lines, item, count=1, flags=re.M)
        text = text[: block.start()] + item + text[block.end():]
    spec_file.write_text(text)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--pr", type=int, default=9)
    ap.add_argument("--explore", type=int, default=0, help="explorer seeds per variant (0: skip)")
    ap.add_argument("--stress", type=float, default=0, help="seconds of plain stress per harmful variant (0: skip)")
    ap.add_argument("--write", action="store_true", help="store the stress results in the PR's yaml")
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--repeat", type=int, default=1)
    a = ap.parse_args()
    spec_file = ROOT / "ground_truth" / "prs" / f"pr{a.pr:02d}.yaml"
    spec = yaml.safe_load(spec_file.read_text())
    version = ROOT / "versions" / f"pr{a.pr:02d}"
    forcing = ORACLE / f"test_pr{a.pr:02d}_interleavings.py"
    variants = [None] + spec["mutants"]
    forcing_tests = re.findall(r"^def (test_\w+)", forcing.read_text(), re.M)
    with ThreadPoolExecutor(a.jobs) as ex:
        outs = list(ex.map(lambda m: check_variant(a.pr, version, forcing, m, a.repeat, a.stress, a.explore, forcing_tests), variants))
    problems = [p for _, ps, _ in outs for p in ps]
    stress_results = {v["id"]: r for v, (_, _, r) in zip(variants, outs) if v and r}
    header = ("variant", "label", "repo tests", "oracle tests", "forcing tests", "explorer")
    rows = [header] + [o[0] for o in outs]
    widths = [max(len(r[i]) for r in rows) for i in range(len(header))]
    for r in rows:
        extra = ""
        res = stress_results.get(r[0])
        if res:
            st = {k: v for k, v in res.items() if k.startswith("stress")}
            extra = ("  stress: " + ", ".join(f"{'fast' if 'fast' in k else 'default'}={'caught' if v[0] else 'missed'}" for k, v in st.items())) if st else ""
            caught = [v[1] for v in st.values() if v[0]]
            if caught:
                extra += f" ({caught[0][0] if isinstance(caught[0], list) else caught[0]})"
        print("  ".join(c.ljust(w) for c, w in zip(r, widths)) + extra)
    if a.write and stress_results:
        write_stress(spec_file, stress_results)
        print(f"\nwrote stress results to {spec_file.relative_to(ROOT)}")
    if problems:
        print("\nPROBLEMS:")
        for p in problems:
            print(" -", p)
        sys.exit(1)
    print(f"\nAll {len(variants)} checks passed.")


if __name__ == "__main__":
    main()
