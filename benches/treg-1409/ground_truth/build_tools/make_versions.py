"""Build versions/prNN/ for the treg-1409 bench from a clone of superdesigndev/treg.

usage: python3 make_versions.py --src PATH_TO_TREG_CLONE

Each version is the slice at one upstream merge commit:
- src/treg/domain/catalog/routing/paths.py, unchanged (it imports only the standard library);
- src/treg/catalog/countries.json and country_numeric.json, unchanged (paths.py reads them);
- the package __init__.py files on the way, unchanged;
- tests/test_paths.py: the test functions of upstream tests/test_routing.py that call only `P`
  (paths) and pytest, copied as they are. Every other test there needs the database, the call
  pipeline or the catalog, and is cut.

The last version (pr05) is the buggy PR #1409 with the code changes of the fix PR applied to
paths.py (ground_truth/fix.patch). The fix PR's test changes are not applied.
"""
import argparse, ast, builtins, shutil, subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# (version, upstream merge commit)
VERSIONS = [
    ("pr01", "117b8369e"),  # #1398
    ("pr02", "472d3284c"),  # #1399
    ("pr03", "77423b81d"),  # #1404
    ("pr04", "984bda9be"),  # #1407
    ("pr05", "4feb14fc5"),  # #1409, then the fix applied
]
FILES = [
    "src/treg/__init__.py",
    "src/treg/domain/__init__.py",
    "src/treg/domain/catalog/__init__.py",
    "src/treg/domain/catalog/routing/__init__.py",
    "src/treg/domain/catalog/routing/paths.py",
    "src/treg/catalog/countries.json",
    "src/treg/catalog/country_numeric.json",
]
TEST_SRC = "tests/test_routing.py"
TEST_HEADER = '''"""The tests of upstream tests/test_routing.py that exercise only the adapter expression
language (`routing/paths.py`). The rest of that file needs the database and the call pipeline."""

import pytest

from treg.domain.catalog.routing import paths as P
'''
CONFTEST = '''import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "src"))
'''
PYTEST_INI = "[pytest]\ntestpaths = tests\n"


def show(src, commit, path):
    r = subprocess.run(["git", "-C", src, "show", f"{commit}:{path}"], capture_output=True)
    if r.returncode != 0:
        raise SystemExit(f"{path} missing at {commit}")
    return r.stdout


def free_names(node):
    """Names a top-level def or statement reads that it does not bind itself."""
    bound, used = set(), set()
    for n in ast.walk(node):
        if isinstance(n, ast.Name):
            (bound if isinstance(n.ctx, (ast.Store, ast.Del)) else used).add(n.id)
        elif isinstance(n, ast.arg):
            bound.add(n.arg)
        elif isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)) and n is not node:
            bound.add(n.name)
        elif isinstance(n, (ast.Import, ast.ImportFrom)):
            bound.update((a.asname or a.name).split(".")[0] for a in n.names)
    return used - bound - set(dir(builtins))


def pure_tests(text, allowed=frozenset({"P", "pytest"})):
    """The test functions (and the helpers they use) whose free names are only `allowed`,
    plus module-level helpers that are themselves pure. Source order is kept."""
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    defs = [n for n in tree.body if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))]
    ok = set(allowed)
    keep = set()
    changed = True
    while changed:
        changed = False
        for d in defs:
            if d.name in keep:
                continue
            if free_names(d) <= ok and not isinstance(d, ast.AsyncFunctionDef):
                if d.name.startswith("test_") and "P" not in free_names(d):
                    continue  # a test that never touches paths.py belongs to another module
                keep.add(d.name)
                ok.add(d.name)
                changed = True
    used_helpers = set()
    for d in defs:
        if d.name in keep and d.name.startswith("test_"):
            used_helpers |= free_names(d)
    out = []
    for d in defs:
        if d.name in keep and (d.name.startswith("test_") or d.name in used_helpers):
            start = min([d.lineno] + [x.lineno for x in d.decorator_list])
            out.append("".join(lines[start - 1:d.end_lineno]))
    return out


def build(src, version, commit, fix_patch=None):
    dest = ROOT / "versions" / version
    if dest.exists():
        shutil.rmtree(dest)
    for f in FILES:
        p = dest / f
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(show(src, commit, f))
    tests = pure_tests(show(src, commit, TEST_SRC).decode())
    (dest / "tests").mkdir()
    (dest / "tests" / "test_paths.py").write_text(TEST_HEADER + "\n\n" + "\n\n".join(tests))
    (dest / "conftest.py").write_text(CONFTEST)
    (dest / "pytest.ini").write_text(PYTEST_INI)
    if fix_patch:
        subprocess.run(["patch", "-p1", "--no-backup-if-mismatch", "-i", str(fix_patch)], cwd=dest, check=True)
    return len(tests)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", required=True)
    a = ap.parse_args()
    for i, (v, c) in enumerate(VERSIONS):
        last = i == len(VERSIONS) - 1
        n = build(a.src, v, c, ROOT / "ground_truth" / "fix.patch" if last else None)
        print(v, c, n, "tests")


if __name__ == "__main__":
    main()
