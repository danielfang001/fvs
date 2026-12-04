"""Build versions/prNN/ for the cacheout-60 bench from a clone of dgilland/cacheout.

usage: python3 make_versions.py --src PATH_TO_CACHEOUT_CLONE

Each version is the slice at one upstream merge commit:
- every module of src/cacheout/, unchanged (the package imports only the standard library);
- every test module of tests/, unchanged, except:
  - tests/test_typing.py is cut (it runs mypy and needs typing_extensions);
  - test_cache_memoize_async_runtime_error_regression is cut from tests/test_cache.py (it starts
    a `python` subprocess);
- conftest.py: puts src/ on the import path and runs `async def` tests with asyncio.run
  (upstream uses pytest-asyncio);
- pytest.ini: runs tests/ only (upstream also runs the doctests in src/, with coverage).

The last version (pr05) is the buggy PR #60 with the code change of the fix PR applied to
src/cacheout/cache.py (ground_truth/fix.patch). The fix PR's new test file is not applied.
"""
import argparse, ast, shutil, subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# (version, upstream merge commit)
VERSIONS = [
    ("pr01", "7266e91"),  # #54
    ("pr02", "3b0d5d1"),  # #55
    ("pr03", "9811d74"),  # #56
    ("pr04", "b71bb61"),  # #58
    ("pr05", "b7fa080"),  # #60, then the fix applied
]
CUT_FILES = {"tests/test_typing.py"}
CUT_TESTS = {"tests/test_cache.py": {"test_cache_memoize_async_runtime_error_regression"}}
CONFTEST = '''import asyncio
import inspect
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "src"))


def pytest_pyfunc_call(pyfuncitem):
    """Run `async def` tests on a fresh event loop (upstream uses pytest-asyncio)."""
    if inspect.iscoroutinefunction(pyfuncitem.obj):
        args = {name: pyfuncitem.funcargs[name] for name in pyfuncitem._fixtureinfo.argnames}
        asyncio.run(pyfuncitem.obj(**args))
        return True
    return None
'''
PYTEST_INI = "[pytest]\ntestpaths = tests\nmarkers =\n    asyncio: an async test (run by conftest.py)\n"


def git(src, *args):
    r = subprocess.run(["git", "-C", src, *args], capture_output=True)
    if r.returncode != 0:
        raise SystemExit(f"git {' '.join(args)}: {r.stderr.decode()}")
    return r.stdout


def cut_defs(text, names):
    """Remove the top-level functions in `names` (with their decorators and the blank lines
    after them). Everything else is kept byte for byte."""
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    drop = set()
    found = set()
    for n in tree.body:
        if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)) and n.name in names:
            found.add(n.name)
            start = min([n.lineno] + [d.lineno for d in n.decorator_list])
            end = n.end_lineno
            while end < len(lines) and not lines[end].strip():
                end += 1
            drop.update(range(start - 1, end))
    if found != set(names):
        raise SystemExit(f"not found: {set(names) - found}")
    return "".join(l for i, l in enumerate(lines) if i not in drop)


def build(src, version, commit, fix_patch=None):
    dest = ROOT / "versions" / version
    if dest.exists():
        shutil.rmtree(dest)
    files = git(src, "ls-tree", "-r", "--name-only", commit, "src/cacheout", "tests").decode().split()
    n_tests = 0
    for f in files:
        if not f.endswith(".py") or f in CUT_FILES:
            continue
        data = git(src, "show", f"{commit}:{f}")
        if f in CUT_TESTS:
            data = cut_defs(data.decode(), CUT_TESTS[f]).encode()
        p = dest / f
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
        n_tests += f.startswith("tests/test_")
    (dest / "conftest.py").write_text(CONFTEST)
    (dest / "pytest.ini").write_text(PYTEST_INI)
    if fix_patch:
        subprocess.run(["patch", "-p1", "--no-backup-if-mismatch", "-i", str(fix_patch)], cwd=dest, check=True)
    return n_tests


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", required=True)
    a = ap.parse_args()
    for i, (v, c) in enumerate(VERSIONS):
        last = i == len(VERSIONS) - 1
        n = build(a.src, v, c, ROOT / "ground_truth" / "fix.patch" if last else None)
        print(v, c, n, "test files")


if __name__ == "__main__":
    main()
