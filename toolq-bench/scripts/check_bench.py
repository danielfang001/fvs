"""Verify the benchmark's ground truth.

For every version: the repo's own tests and all oracle tests pass.
For every mutant: the edits apply cleanly, and at least one oracle test for
the mutant's guarantee fails, or its own forcing test does (PR 9's variants
break guarantees only under rare interleavings; their forcing tests are in
oracle_tests/test_pr09_interleavings.py, named test_<id>_..., and
scripts/check_interleavings.py checks them in more depth). Harmless mutants (guarantee: null) must pass
everything. The PR 4 bug pair's buggy commit must fail its guarantee.

Usage: python scripts/check_bench.py [--repeat N]
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parent.parent
ORACLE = ROOT / "ground_truth" / "oracle_tests"


def run_pytest(code_dir, pr, test_path):
    env = dict(os.environ, TOOLQ_PR=str(pr), PYTHONPATH=str(code_dir), PYTHONDONTWRITEBYTECODE="1")
    try:
        proc = subprocess.run(
            [sys.executable, "-m", "pytest", "-q", "-rf", "-p", "no:cacheprovider", str(test_path)],
            env=env, capture_output=True, text=True, timeout=180,
        )
    except subprocess.TimeoutExpired:
        return 1, ["<timed out>"], "timed out"
    failed = re.findall(r"^FAILED \S+::(\S+)", proc.stdout, re.M)
    return proc.returncode, failed, proc.stdout


def apply_edits(src, edits):
    tmp = Path(tempfile.mkdtemp(prefix="toolq-mut-"))
    shutil.copytree(src, tmp, dirs_exist_ok=True, ignore=shutil.ignore_patterns("__pycache__"))
    for e in edits:
        path = tmp / e["file"]
        text = path.read_text()
        count = text.count(e["old"])
        if count != 1:
            raise ValueError(f"{e['file']}: expected the old text once, found it {count} times")
        path.write_text(text.replace(e["old"], e["new"]))
    return tmp


def forcing_name(mid):
    return "test_" + mid.replace("-", "_") + "_"


def guarantee_label(g):
    return "_" + g.rstrip("'") + "_"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--repeat", type=int, default=1, help="run each check N times to catch flaky results")
    repeat = ap.parse_args().repeat
    problems = []
    rows = []

    for spec_file in sorted((ROOT / "ground_truth" / "prs").glob("pr*.yaml")):
        spec = yaml.safe_load(spec_file.read_text())
        pr = spec["pr"]
        version = ROOT / "versions" / f"pr{pr:02d}"

        for _ in range(repeat):
            for label, path in [("repo tests", version / "tests"), ("oracle", ORACLE)]:
                code, failed, out = run_pytest(version, pr, path)
                if code != 0:
                    problems.append(f"PR {pr}: {label} failed on the correct code: {failed or out[-400:]}")
        rows.append((f"PR {pr}", "correct code", "passes"))

        if "bug_pair" in spec:
            bp = spec["bug_pair"]
            buggy = ROOT / "versions" / f"pr{pr:02d}-bug"
            for _ in range(repeat):
                _, failed, _ = run_pytest(buggy, pr, ORACLE)
                if not any(guarantee_label(bp["guarantee"]) in t for t in failed):
                    problems.append(f"PR {pr}: buggy first commit not caught by {bp['guarantee']} tests (failed: {failed})")
            rows.append((f"PR {pr}", f"bug pair ({bp['guarantee']})", "caught"))

        for m in spec["mutants"]:
            try:
                mdir = apply_edits(version, m["edits"])
            except ValueError as exc:
                problems.append(f"{m['id']}: {exc}")
                continue
            before = len(problems)
            try:
                for _ in range(repeat):
                    code, failed, out = run_pytest(mdir, pr, ORACLE)
                    if m["guarantee"] is None:
                        if code != 0:
                            problems.append(f"{m['id']} (harmless) failed oracle tests: {failed}")
                        rcode, rfailed, _ = run_pytest(mdir, pr, mdir / "tests")
                        if rcode != 0:
                            problems.append(f"{m['id']} (harmless) failed repo tests: {rfailed}")
                    elif not any(guarantee_label(m["guarantee"]) in t or t.startswith(forcing_name(m["id"])) for t in failed):
                        problems.append(f"{m['id']}: no {m['guarantee']} test failed (failed: {failed})")
            finally:
                shutil.rmtree(mdir, ignore_errors=True)
            rows.append((m["id"], m["guarantee"] or "harmless", "ok" if len(problems) == before else "PROBLEM"))

    width = max(len(r[0]) for r in rows)
    for r in rows:
        print(f"{r[0]:<{width}}  {r[1]:<22} {r[2]}")
    if problems:
        print("\nPROBLEMS:")
        for p in problems:
            print(" -", p)
        sys.exit(1)
    print(f"\nAll checks passed ({repeat} run{'s' if repeat > 1 else ''} each).")


if __name__ == "__main__":
    main()
