"""Build versions/prNN/ for the treg-961 bench from a clone of superdesigndev/treg.

usage: python3 make_versions.py --src PATH_TO_TREG_CLONE

Each version is the slice at one upstream merge commit:
- copied unchanged, when the file exists at that commit: src/treg/infra/upstream/relay.py,
  injectors.py, ssrf.py and __init__.py, src/treg/client_ip.py, src/treg/jsontext.py,
  src/treg/application/call/types.py and the package __init__.py files on the way;
- src/treg/mcp.py, cut: the module docstring, an import block that names only what the kept code
  uses (written by this script), and these top-level definitions, each with the comment lines right
  above it, in upstream order and upstream text: _INTERNAL_BASE, _TIMEOUT, _SurfacePolicy,
  _TEAM_SURFACE, _caller_ip (from #961), _bearer, _oauth_claims, _internal_auth, _api, _body,
  _catalog_request_impl, _call_impl. `_call_impl` calls helpers that are cut; it is kept to be read,
  and no test runs it;
- stand-ins from build_tools/stubs/ (each file says so in its first line): treg/config.py,
  models.py, crypto.py, api.py, domain/identity/{session,mcp_oauth}.py, and stubs/httpx and
  stubs/mcp for the two third-party packages;
- tests, copied as they are: tests/test_relay_path_query.py and tests/test_relay_content_length.py
  (whole), and tests/test_client_ip.py without the two tests that need the running app (a `clients`
  fixture) and without the import only they use (`from treg import email as email_sender`).
- conftest.py (puts src/ and stubs/ on the import path, runs `async def` tests with asyncio.run in
  place of pytest-asyncio) and pytest.ini.

The last version (pr05) is the buggy PR #961 with the code changes of the fix PR #972 applied
(ground_truth/fix.patch, relay.py only). The fix PR's test changes are not applied.
"""
import argparse, ast, re, shutil, subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
STUBS = Path(__file__).resolve().parent / "stubs"

VERSIONS = [
    ("pr01", "cd553e6d8"),  # #804
    ("pr02", "c95a28e1d"),  # #928
    ("pr03", "8a0c673a3"),  # #930
    ("pr04", "7f34f531d"),  # #960
    ("pr05", "ede16df50"),  # #961, then the fix applied
]
COPY = [
    "src/treg/__init__.py",
    "src/treg/client_ip.py",
    "src/treg/jsontext.py",
    "src/treg/application/__init__.py",
    "src/treg/application/call/__init__.py",
    "src/treg/application/call/types.py",
    "src/treg/infra/__init__.py",
    "src/treg/infra/upstream/__init__.py",
    "src/treg/infra/upstream/injectors.py",
    "src/treg/infra/upstream/relay.py",
    "src/treg/infra/upstream/ssrf.py",
]
MCP_KEEP = ["_INTERNAL_BASE", "_TIMEOUT", "_SurfacePolicy", "_TEAM_SURFACE", "_caller_ip", "_bearer",
            "_oauth_claims", "_internal_auth", "_api", "_body", "_catalog_request_impl", "_call_impl"]
TESTS_WHOLE = ["tests/test_relay_path_query.py", "tests/test_relay_content_length.py"]
CLIENT_IP_TESTS = "tests/test_client_ip.py"
CONFTEST = '''import asyncio
import inspect
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "stubs"))
sys.path.insert(0, str(HERE / "src"))


def pytest_pyfunc_call(pyfuncitem):
    """Run `async def` tests on a fresh event loop (upstream uses pytest-asyncio in auto mode)."""
    if inspect.iscoroutinefunction(pyfuncitem.obj):
        args = {name: pyfuncitem.funcargs[name] for name in pyfuncitem._fixtureinfo.argnames}
        asyncio.run(pyfuncitem.obj(**args))
        return True
    return None
'''
PYTEST_INI = "[pytest]\ntestpaths = tests\nmarkers =\n    asyncio: an async test (run by conftest.py)\n"


def show(src, commit, path):
    r = subprocess.run(["git", "-C", src, "show", f"{commit}:{path}"], capture_output=True)
    return r.stdout if r.returncode == 0 else None


def top_level_name(node):
    if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
        return node.name
    if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
        return node.targets[0].id
    if isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
        return node.target.id
    return None


def block(lines, node):
    """The node's source lines, decorators and the comment lines directly above it included."""
    start = min([node.lineno] + [d.lineno for d in getattr(node, "decorator_list", [])])
    while start > 1 and lines[start - 2].lstrip().startswith("#"):
        start -= 1
    return "".join(lines[start - 1:node.end_lineno])


def cut_mcp(text):
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    doc = block(lines, tree.body[0])
    head = ["from __future__ import annotations", "", "import json", "import logging",
            "from contextlib import asynccontextmanager"]
    if re.search(r"^from contextvars import ContextVar", text, re.M):
        head.append("from contextvars import ContextVar")
    head += ["from dataclasses import dataclass", "from typing import Any", "", "import httpx",
             "from mcp.server.mcpserver import Context", ""]
    own = re.search(r"^from \. import (.+)$", text, re.M).group(1).split(", ")
    kept_own = [m for m in own if m in ("client_ip", "jsontext")]
    if kept_own:
        head.append(f"from . import {', '.join(kept_own)}")
    head.append("from .config import get_settings")
    parts = [doc.rstrip("\n"), "\n".join(head)]
    for node in tree.body:
        if top_level_name(node) in MCP_KEEP:
            parts.append(block(lines, node).rstrip("\n"))
    return "\n\n\n".join(parts) + "\n"


def cut_client_ip_tests(text):
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    drop = set()
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and \
                any(a.arg == "clients" for a in node.args.args):
            start = min([node.lineno] + [d.lineno for d in node.decorator_list])
            drop.update(range(start, node.end_lineno + 1))
        if isinstance(node, ast.ImportFrom) and node.module == "treg" and \
                any(a.name == "email" for a in node.names):
            drop.update(range(node.lineno, node.end_lineno + 1))
    out = "".join(l for i, l in enumerate(lines, 1) if i not in drop)
    return re.sub(r"\n{4,}", "\n\n\n", out)


def build(src, version, commit, fix_patch=None):
    dest = ROOT / "versions" / version
    if dest.exists():
        shutil.rmtree(dest)
    for f in COPY:
        data = show(src, commit, f)
        if data is not None:
            (dest / f).parent.mkdir(parents=True, exist_ok=True)
            (dest / f).write_bytes(data)
    (dest / "src/treg/mcp.py").write_text(cut_mcp(show(src, commit, "src/treg/mcp.py").decode()))
    shutil.copytree(STUBS, dest, dirs_exist_ok=True)
    (dest / "tests").mkdir()
    for t in TESTS_WHOLE:
        data = show(src, commit, t)
        if data is not None:
            (dest / t).write_bytes(data)
    data = show(src, commit, CLIENT_IP_TESTS)
    if data is not None:
        (dest / CLIENT_IP_TESTS).write_text(cut_client_ip_tests(data.decode()))
    (dest / "conftest.py").write_text(CONFTEST)
    (dest / "pytest.ini").write_text(PYTEST_INI)
    for p in dest.rglob("__pycache__"):
        shutil.rmtree(p)
    if fix_patch:
        subprocess.run(["patch", "-p1", "--no-backup-if-mismatch", "-i", str(fix_patch)], cwd=dest, check=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", required=True)
    a = ap.parse_args()
    for i, (v, c) in enumerate(VERSIONS):
        last = i == len(VERSIONS) - 1
        build(a.src, v, c, ROOT / "ground_truth" / "fix.patch" if last else None)
        print(v, c)


if __name__ == "__main__":
    main()
