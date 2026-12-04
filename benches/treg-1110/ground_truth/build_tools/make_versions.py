"""Build versions/prNN/ for the treg-1110 bench from a clone of superdesigndev/treg.

usage: python3 make_versions.py --src PATH_TO_TREG_CLONE

Each version is the slice at one upstream merge commit:
- src/treg/mcp.py cut to the class `RequireAuthForProtectedTools`, the module docstring, and the
  import lines the class uses. The rest of the 2000+ line module (the MCP tools, the server, the
  other middleware) is cut.
- src/treg/domain/identity/mcp_oauth.py (src/treg/mcp_oauth.py before the move in PR 2) cut to the
  token functions the class and the tests use (everything from the module start up to and
  including `read_access_token`, minus the database imports). The authorization-server side
  (PKCE, redirect URIs, client registration, refresh families) is cut.
- the identity `session.py` cut to `_key` and what it needs (mcp_oauth signs with it).
- the two-line compatibility aliases `src/treg/mcp_oauth.py` and `src/treg/session.py` where
  upstream still has them, unchanged.
- the package __init__.py files, unchanged.
- tests/test_mcp_auth.py: the test functions of upstream tests/test_mcp.py that drive the class
  directly (no HTTP client, no database), copied as they are.
- stand-ins for what the test environment lacks: stubs/starlette/responses.py
  (`JSONResponse`) and src/treg/config.py (`get_settings()` with the fields used; upstream's is a
  pydantic settings class).
- conftest.py puts stubs/ and src/ on the import path and runs `async def` tests with
  asyncio.run (upstream uses pytest-asyncio's auto mode).

The last version (pr05) is the buggy PR #1110 with the code changes of the fix PR applied
(ground_truth/fix.patch, mcp.py only). The fix PR's test changes are not applied.
"""
import argparse, ast, builtins, shutil, subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# (version, upstream commit)
VERSIONS = [
    ("pr01", "377b75a9a"),  # #206 (squash commit)
    ("pr02", "3c2707a8d"),  # #210
    ("pr03", "1c72f545e"),  # #231
    ("pr04", "dac928b08"),  # #271
    ("pr05", "6299e73b0"),  # #1110, then the fix applied
]
INITS = ["src/treg/__init__.py", "src/treg/domain/__init__.py", "src/treg/domain/identity/__init__.py"]
ALIASES = ["src/treg/mcp_oauth.py", "src/treg/session.py"]
TEST_SRC = "tests/test_mcp.py"
TEST_HEADER = '''"""The tests of upstream tests/test_mcp.py that drive `RequireAuthForProtectedTools` directly.
The rest of that file needs the HTTP app, the MCP SDK and the database."""

import json

import pytest
'''
CONFTEST = '''# Bench harness: puts stubs/ and src/ on the import path, and runs `async def` tests with
# asyncio.run (upstream runs them with pytest-asyncio, which is not installed here).
import asyncio
import inspect
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE / "stubs"), str(HERE / "src")]


def pytest_pyfunc_call(pyfuncitem):
    if inspect.iscoroutinefunction(pyfuncitem.obj):
        args = {k: pyfuncitem.funcargs[k] for k in pyfuncitem._fixtureinfo.argnames}
        asyncio.run(pyfuncitem.obj(**args))
        return True
    return None
'''
PYTEST_INI = "[pytest]\ntestpaths = tests\n"
STUB_CONFIG = '''# Stand-in for the bench: upstream treg.config is a pydantic settings class; only the fields
# the sliced code reads are here.
from dataclasses import dataclass, field

PUBLIC_HOST_ALIASES: tuple[str, ...] = ()


@dataclass
class Settings:
    public_url: str = "http://localhost:8000"
    public_host_aliases: tuple[str, ...] = field(default_factory=tuple)
    session_secret: str = "bench-session-secret"
    secret_key: str = ""


_SETTINGS = Settings()


def get_settings() -> Settings:
    return _SETTINGS
'''
STUB_STARLETTE_INIT = "# Stand-in for the bench: only starlette.responses.JSONResponse.\n"
STUB_RESPONSES = '''# Stand-in for the bench: a minimal starlette.responses.JSONResponse (an ASGI app).
import json


class JSONResponse:
    media_type = "application/json"

    def __init__(self, content, status_code: int = 200, headers: dict | None = None):
        self.status_code = status_code
        self.body = json.dumps(content, ensure_ascii=False, allow_nan=False, indent=None,
                               separators=(",", ":")).encode("utf-8")
        raw = [(k.lower().encode("latin-1"), v.encode("latin-1")) for k, v in (headers or {}).items()]
        keys = {k for k, _ in raw}
        if b"content-length" not in keys:
            raw.append((b"content-length", str(len(self.body)).encode("latin-1")))
        if b"content-type" not in keys:
            raw.append((b"content-type", self.media_type.encode("latin-1")))
        self.raw_headers = raw

    async def __call__(self, scope, receive, send):
        await send({"type": "http.response.start", "status": self.status_code, "headers": self.raw_headers})
        # Starlette sends an empty body for HEAD.
        body = b"" if scope.get("method") == "HEAD" else self.body
        await send({"type": "http.response.body", "body": body})
'''


def show(src, commit, path, required=True):
    r = subprocess.run(["git", "-C", src, "show", f"{commit}:{path}"], capture_output=True)
    if r.returncode != 0:
        if required:
            raise SystemExit(f"{path} missing at {commit}")
        return None
    return r.stdout.decode()


def free_names(node):
    bound, used = set(), set()
    for n in ast.walk(node):
        if isinstance(n, ast.Name):
            (bound if isinstance(n.ctx, (ast.Store, ast.Del)) else used).add(n.id)
        elif isinstance(n, ast.arg):
            bound.add(n.arg)
        elif isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)) and n is not node:
            bound.add(n.name)
        elif isinstance(n, (ast.Import, ast.ImportFrom)) and n is not node:
            bound.update((a.asname or a.name).split(".")[0] for a in n.names)
    return used - bound - set(dir(builtins))


def node_names(n):
    if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
        return {n.name}
    if isinstance(n, (ast.Assign, ast.AnnAssign)):
        targets = n.targets if isinstance(n, ast.Assign) else [n.target]
        return {t.id for t in targets if isinstance(t, ast.Name)}
    if isinstance(n, (ast.Import, ast.ImportFrom)):
        return {(a.asname or a.name).split(".")[0] for a in n.names}
    return set()


def cut(text, keep, drop_modules=(), upto=None):
    """Keep the module docstring, `from __future__`, the top-level defs named in `keep` (or every
    def up to and including `upto`), and the import lines and constants they use, transitively.
    Import lines from `drop_modules` are never kept. Upstream text, in upstream order."""
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    body = tree.body
    if upto:
        last = next(i for i, n in enumerate(body) if getattr(n, "name", None) == upto)
        keep = set(keep) | {nm for n in body[:last + 1] if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)) for nm in node_names(n)}
        keep |= {nm for n in body[:last + 1] if isinstance(n, (ast.Assign, ast.AnnAssign)) for nm in node_names(n)}
    want = set(keep)
    kept = set()
    changed = True
    while changed:
        changed = False
        for i, n in enumerate(body):
            if i in kept:
                continue
            if isinstance(n, ast.ImportFrom) and n.module == "__future__":
                kept.add(i); changed = True; continue
            if isinstance(n, (ast.Import, ast.ImportFrom)):
                mod = n.module if isinstance(n, ast.ImportFrom) else n.names[0].name
                if any((mod or "").lstrip(".").startswith(d) or (mod or "") == d for d in drop_modules):
                    continue
            if node_names(n) & want:
                kept.add(i)
                want |= free_names(n)
                changed = True
    # Delete the dropped nodes' lines (with the comment lines directly above each), keep every
    # other line as upstream has it, then shorten runs of blank lines to two.
    drop = set()
    for i, n in enumerate(body):
        if i in kept or (i == 0 and ast.get_docstring(tree) is not None):
            continue
        start = min([n.lineno] + [d.lineno for d in getattr(n, "decorator_list", [])])
        while start > 1 and lines[start - 2].lstrip().startswith("#"):
            start -= 1
        drop.update(range(start, n.end_lineno + 1))
    # A top-level comment block (a section banner) whose next code line was dropped goes too.
    inside = set()
    for i in kept:
        n = body[i]
        inside.update(range(n.lineno, n.end_lineno + 1))
    changed = True
    while changed:
        changed = False
        no = len(lines)
        while no >= 1:
            if no in drop or no in inside or not lines[no - 1].startswith("#"):
                no -= 1
                continue
            end = no
            while no >= 1 and lines[no - 1].startswith("#") and no not in drop and no not in inside:
                no -= 1
            nxt = end + 1
            while nxt <= len(lines) and not lines[nxt - 1].strip():
                nxt += 1
            if nxt > len(lines) or nxt in drop:
                drop.update(range(no + 1, end + 1))
                changed = True
    out, blanks = [], 0
    for no, line in enumerate(lines, 1):
        if no in drop:
            continue
        blanks = blanks + 1 if not line.strip() else 0
        if blanks <= 2:
            out.append(line)
    while out and not out[-1].strip():
        out.pop()
    return "".join(out)


def direct_tests(text):
    """Test functions that drive RequireAuthForProtectedTools directly and need only json/pytest."""
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    out = []
    for d in tree.body:
        if isinstance(d, (ast.FunctionDef, ast.AsyncFunctionDef)) and d.name.startswith("test_"):
            seg = "".join(lines[d.lineno - 1:d.end_lineno])
            if "RequireAuthForProtectedTools" in seg and free_names(d) <= {"json", "pytest"}:
                start = min([d.lineno] + [x.lineno for x in d.decorator_list])
                out.append("".join(lines[start - 1:d.end_lineno]))
    return out


def build(src, version, commit, fix_patch=None):
    dest = ROOT / "versions" / version
    if dest.exists():
        shutil.rmtree(dest)
    def write(rel, text):
        p = dest / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
    for f in INITS:
        t = show(src, commit, f, required=False)
        if t is not None:
            write(f, t)
    write("src/treg/mcp.py", cut(show(src, commit, "src/treg/mcp.py"), {"RequireAuthForProtectedTools"}))
    new_home = show(src, commit, "src/treg/domain/identity/mcp_oauth.py", required=False)
    if new_home is not None:
        write("src/treg/domain/identity/mcp_oauth.py",
              cut(new_home, set(), ("sqlalchemy", "sqlmodel", "...crypto", "...models", "crypto", "models"), upto="read_access_token"))
        write("src/treg/domain/identity/session.py", cut(show(src, commit, "src/treg/domain/identity/session.py"), {"_key"}))
        for f in ALIASES:
            t = show(src, commit, f, required=False)
            if t is not None:
                write(f, t)
    else:
        write("src/treg/mcp_oauth.py",
              cut(show(src, commit, "src/treg/mcp_oauth.py"), set(), ("sqlalchemy", "sqlmodel", "crypto", "models"), upto="read_access_token"))
        write("src/treg/session.py", cut(show(src, commit, "src/treg/session.py"), {"_key"}))
    tests = direct_tests(show(src, commit, TEST_SRC))
    write("tests/test_mcp_auth.py", TEST_HEADER + "\n\n" + "\n\n".join(tests))
    write("conftest.py", CONFTEST)
    write("pytest.ini", PYTEST_INI)
    write("src/treg/config.py", STUB_CONFIG)
    write("stubs/starlette/__init__.py", STUB_STARLETTE_INIT)
    write("stubs/starlette/responses.py", STUB_RESPONSES)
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
