"""Build versions/prNN/ for the treg-1174 bench from a clone of superdesigndev/treg.

usage: python3 make_versions.py --src PATH_TO_TREG_CLONE

Each version is the slice at one upstream merge commit:
- copied unchanged when present at that commit: oauth.py, infra/oauth_refresh.py,
  infra/oauth_exchange.py, domain/connections/{refresh,oauth_flow,authorization}.py and the
  package __init__.py files on the way;
- oauth_providers.py cut: every top-level definition is kept except the provider entries other
  than KEEP_PROVIDERS and the module code none of the kept code reaches (scope labels, the
  marketplace listing, paused-provider texts, platform bindings). REGISTRY lists only the kept
  providers. What is kept is upstream text;
- stand-ins written for the bench (ground_truth/stubs/, copied as they are): src/treg/config.py,
  crypto.py, models.py, and stubs/httpx, stubs/sqlalchemy (only pytest is installed);
- tests/test_oauth_refresh.py: the test functions of upstream tests/test_oauth_refresh.py that
  need no app or database fixture, copied as they are, minus DROP_TESTS;
- conftest.py: puts src/ and stubs/ on the import path and runs `async def` tests.

application/connect.py is cut entirely: its one call site needs the database session factory and
the connection queries. The last version (pr05) is #1174 with the fix PR's code changes to the
sliced files applied (ground_truth/fix.patch). The fix PR's test changes are not applied.
"""
import argparse, ast, builtins, shutil, subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
STUBS = ROOT / "ground_truth" / "stubs"

# (version, upstream merge commit)
VERSIONS = [
    ("pr01", "c78d1bf1d"),  # #214
    ("pr02", "70a97ef14"),  # #295
    ("pr03", "00e98c865"),  # #345
    ("pr04", "77ebf8ae4"),  # #1155
    ("pr05", "c0609c5d4"),  # #1174, then the fix applied
]
COPY = [
    "src/treg/__init__.py",
    "src/treg/oauth.py",
    "src/treg/infra/__init__.py",
    "src/treg/infra/oauth_refresh.py",
    "src/treg/infra/oauth_exchange.py",
    "src/treg/domain/__init__.py",
    "src/treg/domain/connections/__init__.py",
    "src/treg/domain/connections/refresh.py",
    "src/treg/domain/connections/oauth_flow.py",
    "src/treg/domain/connections/authorization.py",
]
PROVIDERS_FILE = "src/treg/oauth_providers.py"
KEEP_PROVIDERS = ["GOOGLE_SEARCH_CONSOLE", "GOOGLE_ANALYTICS", "X", "INSTAGRAM"]
KEEP_ROOTS = {"CatalogTarget", "OAuthProvider", "OAuthAuthorizationMethod", "REGISTRY", "DEFAULT_CAPABILITY",
              "get", "credentials", "registry_client_secret", "platform_refresh_blob", "is_configured"}
STUB_FILES = {  # stub source (ground_truth/stubs/...) -> path in the version
    "treg/config.py": "src/treg/config.py",
    "treg/crypto.py": "src/treg/crypto.py",
    "treg/models.py": "src/treg/models.py",
    "httpx/__init__.py": "stubs/httpx/__init__.py",
    "sqlalchemy/__init__.py": "stubs/sqlalchemy/__init__.py",
    "sqlalchemy/ext/__init__.py": "stubs/sqlalchemy/ext/__init__.py",
    "sqlalchemy/ext/asyncio.py": "stubs/sqlalchemy/ext/asyncio.py",
}
TEST_SRC = "tests/test_oauth_refresh.py"
# Asserts that the refresh writes the rotated secret back into the stored blob, the behavior the
# corrected last version no longer has. Left out of every version for the same reason grok-chat
# left out a test asserting old behavior.
DROP_TESTS = {"test_refresh_uses_the_current_secret_for_treg_apps"}
FIXTURES = {"monkeypatch"}
TEST_HEADER = '''"""The tests of upstream tests/test_oauth_refresh.py that drive `oauth.refresh` and
`oauth.exchange_code` directly. The rest of that file needs the app, its database and the test
upstream server."""

from __future__ import annotations

import json
import time

import httpx

from treg import oauth
'''
CONFTEST = '''import asyncio
import inspect
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE / "src"), str(HERE / "stubs")]


def pytest_pyfunc_call(pyfuncitem):
    """Run `async def` tests (upstream uses pytest-asyncio, which is not installed here)."""
    if inspect.iscoroutinefunction(pyfuncitem.obj):
        args = {k: pyfuncitem.funcargs[k] for k in pyfuncitem._fixtureinfo.argnames}
        asyncio.run(pyfuncitem.obj(**args))
        return True
    return None
'''
PYTEST_INI = "[pytest]\ntestpaths = tests\n"


def show(src, commit, path):
    r = subprocess.run(["git", "-C", src, "show", f"{commit}:{path}"], capture_output=True)
    return r.stdout if r.returncode == 0 else None


def names_read(node):
    out = set()
    for n in ast.walk(node):
        if isinstance(n, ast.Name) and isinstance(n.ctx, ast.Load):
            out.add(n.id)
    return out


def defined(node):
    if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
        return {node.name}
    if isinstance(node, ast.Assign):
        return {t.id for t in node.targets if isinstance(t, ast.Name)}
    if isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
        return {node.target.id}
    return set()


def cut_providers(text: str) -> str:
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    body = tree.body
    by_name = {n: i for i, node in enumerate(body) for n in defined(node)}
    keep = set()
    todo = [r for r in KEEP_ROOTS | set(KEEP_PROVIDERS) if r in by_name]
    while todo:
        name = todo.pop()
        i = by_name[name]
        if i in keep:
            continue
        keep.add(i)
        refs = names_read(body[i])
        if "REGISTRY" in defined(body[i]):
            refs = {r for r in refs if r not in by_name or not _is_provider(body[by_name[r]]) or r in KEEP_PROVIDERS}
        todo.extend(r for r in refs if r in by_name)
    out = []
    prev_end = 0
    for i, node in enumerate(body):
        start, end = prev_end, node.end_lineno
        prev_end = end
        if not defined(node) or i in keep:
            chunk = "".join(lines[start:end])
            if "REGISTRY" in defined(node):
                chunk = _rewrite_registry(chunk)
            out.append(chunk)
    return "".join(out) + "".join(lines[prev_end:])


def _is_provider(node) -> bool:
    return (isinstance(node, ast.Assign) and isinstance(node.value, ast.Call)
            and getattr(node.value.func, "id", "") == "OAuthProvider")


def _rewrite_registry(chunk: str) -> str:
    head, rest = chunk.split("for p in (", 1)
    tail = rest[rest.index("\n    )\n"):]
    listed = {t.strip() for t in rest[:rest.index("\n    )\n")].replace("\n", ",").split(",")}
    kept = ", ".join(p for p in KEEP_PROVIDERS if p in listed)
    return f"{head}for p in (\n        {kept},  # bench: the other providers are cut{tail}"


def free_names(node):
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


def pure_tests(text, allowed=frozenset({"oauth", "httpx", "json", "time"})):
    """Test functions (and the helpers they use) that read only `allowed` module names and take
    only FIXTURES as arguments. Source order is kept."""
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    defs = [n for n in tree.body if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))]
    ok, keep = set(allowed), set()
    changed = True
    while changed:
        changed = False
        for d in defs:
            if d.name in keep or d.name in DROP_TESTS:
                continue
            if d.name.startswith("test_") and {a.arg for a in d.args.args} - FIXTURES:
                continue
            if free_names(d) <= ok:
                keep.add(d.name)
                ok.add(d.name)
                changed = True
    used = set()
    for d in defs:
        if d.name in keep and d.name.startswith("test_"):
            used |= free_names(d)
    out = []
    for d in defs:
        if d.name in keep and (d.name.startswith("test_") or d.name in used):
            start = min([d.lineno] + [x.lineno for x in d.decorator_list])
            out.append("".join(lines[start - 1:d.end_lineno]))
    return out


def build(src, version, commit, fix_patch=None):
    dest = ROOT / "versions" / version
    if dest.exists():
        shutil.rmtree(dest)
    for f in COPY:
        data = show(src, commit, f)
        if data is None:
            continue
        p = dest / f
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
    (dest / PROVIDERS_FILE).write_text(cut_providers(show(src, commit, PROVIDERS_FILE).decode()))
    for stub, to in STUB_FILES.items():
        p = dest / to
        p.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(STUBS / stub, p)
    tests = pure_tests(show(src, commit, TEST_SRC).decode())
    (dest / "tests").mkdir()
    (dest / "tests" / "test_oauth_refresh.py").write_text(TEST_HEADER + "\n\n" + "\n\n".join(tests))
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
