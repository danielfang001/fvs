"""Validate the bench variants mechanically.

For each PR: copy versions/prNN to a work dir, add the oracle tests of that PR and every earlier
one (ground_truth/oracle_tests/test_oracle_prNN.py, copied into tests/), and run pytest. The
correct version must pass everything. For each variant, apply its exact text edits (each `old`
must occur once) and run again: a harmful variant must fail exactly the test functions listed in
its `tests:` field; a harmless one must pass everything. Each variant is also run with only the
version's own tests, to record whether the visible suite already notices it.

usage: python3 run.py [--py PYTHON] [--work DIR] [prNN ...]
PYTHON needs pytest and PyYAML (default: ~/.fvs-work/py/bin/python). No network.
"""
import argparse, os, re, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ORACLE = ROOT / "ground_truth" / "oracle_tests"


def prepare(pr, work, oracle_prs, edits=()):
    if work.exists():
        shutil.rmtree(work)
    shutil.copytree(ROOT / "versions" / pr, work)
    for e in edits:
        f = work / e["file"]
        s = f.read_text()
        n = s.count(e["old"])
        if n != 1:
            raise RuntimeError(f"{pr} {e['file']}: old text occurs {n} times")
        f.write_text(s.replace(e["old"], e["new"]))
    for o in oracle_prs:
        t = ORACLE / f"test_oracle_{o}.py"
        if t.exists():
            shutil.copy2(t, work / "tests" / t.name)


def run_tests(py, work):
    out = subprocess.run([py, "-m", "pytest", "-q", "-rf", "-p", "no:cacheprovider", "tests"],
                         cwd=work, capture_output=True, text=True, timeout=900)
    text = out.stdout + out.stderr
    if "error" in text.lower().split("\n")[-2] and "failed" not in text.lower().split("\n")[-2]:
        raise RuntimeError("pytest could not run:\n" + text[-3000:])
    failed = sorted(set(re.findall(r"^FAILED [^:]+::(\w+)", text, re.M)))
    m = re.search(r"(\d+) passed", text)
    return (int(m.group(1)) if m else 0), failed, text


def main():
    import yaml
    ap = argparse.ArgumentParser()
    ap.add_argument("--py", default=os.path.expanduser("~/.fvs-work/py/bin/python"))
    ap.add_argument("--work", default=f"/tmp/{ROOT.name}-work")
    ap.add_argument("prs", nargs="*")
    a = ap.parse_args()
    work = Path(a.work)
    all_prs = sorted(p.stem for p in (ROOT / "ground_truth" / "prs").glob("pr*.yaml"))
    ok = True
    for pr in a.prs or all_prs:
        meta = yaml.safe_load(open(ROOT / "ground_truth" / "prs" / f"{pr}.yaml"))
        oracle_prs = [p for p in all_prs if p <= pr]
        prepare(pr, work, oracle_prs)
        passed, failed, text = run_tests(a.py, work)
        good = not failed and passed > 0
        ok &= good
        print(f"{pr} correct: {passed} passed, failed {failed} {'OK' if good else 'BAD'}")
        if not good:
            print(text[-3000:])
        for m in meta.get("mutants") or []:
            prepare(pr, work, oracle_prs, m["edits"])
            passed, failed, text = run_tests(a.py, work)
            want = sorted(m.get("tests") or []) if m["guarantee"] else []
            good = failed == want
            ok &= good
            prepare(pr, work, [], m["edits"])
            _, own_failed, _ = run_tests(a.py, work)
            print(f"{pr} {m['id']}: failed {failed}, expected {want} {'OK' if good else 'BAD'}; "
                  f"own tests alone fail {own_failed or 'nothing'}")
            if not good:
                print(text[-3000:])
    print("ALL OK" if ok else "PROBLEMS")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
