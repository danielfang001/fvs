"""Validate the grok-chat bench variants mechanically.

For each PR: copy versions/prNN to a work dir, add the regression tests of
that PR and every earlier PR (ground_truth/oracle_tests/prNN.rs, appended to
src/actor/tests.rs), and run `cargo test`. The correct version must pass. For
each variant, apply its exact text edits (each `old` must occur once) and run
again: a harmful variant must fail exactly its listed tests; a harmless one
must pass everything. Also runs each variant with only the repo's own tests,
to record whether the visible suite already notices it.

usage: python3 run.py [--work DIR] [--target DIR] [--memcap PATH] [prNN ...]
Needs ruby (for YAML) unless PyYAML is installed; runs cargo --offline.
"""
import argparse, json, os, re, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ORACLE = ROOT / "ground_truth" / "oracle_tests"


def load_yaml(path):
    try:
        import yaml
        return yaml.safe_load(open(path))
    except ImportError:
        out = subprocess.run(["ruby", "-ryaml", "-rjson", "-e", "puts JSON.dump(YAML.load_file(ARGV[0]))", str(path)],
                             check=True, capture_output=True, text=True).stdout
        return json.loads(out)


def run_tests(crate, target, memcap):
    cmd = f"cd {crate} && CARGO_TARGET_DIR={target} cargo test --offline -j 2 --lib 2>&1"
    if memcap:
        cmd = f"python3 {memcap} --gb 6 --timeout 1800 -- \"{cmd}\""
    out = subprocess.run(cmd, shell=True, capture_output=True, text=True)
    text = out.stdout + out.stderr
    if "error[" in text or "could not compile" in text:
        raise RuntimeError("build failed:\n" + text[-3000:])
    failed = sorted(set(re.findall(r"^test (?:[\w:]+::)?(\w+) \.\.\. FAILED", text, re.M)))
    passed = len(re.findall(r"^test .* \.\.\. ok", text, re.M))
    return passed, failed


def prepare(pr, work, oracle_prs, edits=()):
    if work.exists():
        for p in work.iterdir():
            if p.name != "target":
                shutil.rmtree(p) if p.is_dir() else p.unlink()
    else:
        work.mkdir(parents=True)
    src = ROOT / "versions" / pr
    for p in src.iterdir():
        (shutil.copytree if p.is_dir() else shutil.copy2)(p, work / p.name)
    for e in edits:
        f = work / e["file"]
        s = f.read_text()
        n = s.count(e["old"])
        if n != 1:
            raise RuntimeError(f"{pr} {e['file']}: old text occurs {n} times")
        f.write_text(s.replace(e["old"], e["new"]))
    tests = work / "src" / "actor" / "tests.rs"
    extra = "".join("\n" + (ORACLE / f"{o}.rs").read_text() for o in oracle_prs if (ORACLE / f"{o}.rs").exists())
    tests.write_text(tests.read_text() + extra)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--work", default=os.environ.get("GC_WORK", "/tmp/grok-chat-work"))
    ap.add_argument("--target", default=os.environ.get("CARGO_TARGET_DIR", "/tmp/grok-chat-target"))
    ap.add_argument("--memcap", default=None, help="path to tools/memcap.py (optional)")
    ap.add_argument("prs", nargs="*")
    a = ap.parse_args()
    work, target = Path(a.work), a.target
    all_prs = sorted(p.stem for p in (ROOT / "ground_truth" / "prs").glob("pr*.yaml"))
    ok = True
    for pr in a.prs or all_prs:
        meta = load_yaml(ROOT / "ground_truth" / "prs" / f"{pr}.yaml")
        oracle_prs = [p for p in all_prs if p <= pr]
        prepare(pr, work, oracle_prs)
        passed, failed = run_tests(work, target, a.memcap)
        status = "PASS" if not failed else "FAIL"
        ok &= not failed
        print(f"{pr} correct: {status} ({passed} passed, failed={failed})")
        for m in meta.get("mutants") or []:
            prepare(pr, work, oracle_prs, m["edits"])
            _, failed = run_tests(work, target, a.memcap)
            want = sorted(m.get("tests") or [])
            good = failed == want
            prepare(pr, work, [], m["edits"])
            _, visible_failed = run_tests(work, target, a.memcap)
            ok &= good
            print(f"  {m['id']}: {'OK' if good else 'MISMATCH'} failed={failed} expected={want} "
                  f"visible_suite_fails={visible_failed}")
    print("ALL OK" if ok else "PROBLEMS FOUND")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
