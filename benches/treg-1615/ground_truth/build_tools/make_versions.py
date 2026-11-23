"""Build versions/prNN/ for the treg-1615 bench from a clone of superdesigndev/treg.

usage: python3 make_versions.py --src PATH_TO_TREG_CLONE

Each version is the slice at one upstream merge commit:
- src/treg/application/billing.py and enterprise_billing.py, unchanged (the whole files);
- src/treg/config.py: a stand-in `Settings` class holding the upstream billing and SSO setting
  lines verbatim (from "# OUR billing account's keys" to the SSO price floors), plus the upstream
  `get_settings`. Upstream Settings is a pydantic BaseSettings with about 500 other fields;
- stand-ins for everything billing.py imports that needs a database, Stripe or other treg modules
  (models, infra/db, infra/stripe, sqlalchemy, sqlmodel and six treg modules). Each says so on its
  first line. The checkout path runs against them; the rest of billing.py is there to read;
- tests/test_enterprise_checkout.py: the Stripe catalog and checkout tests of upstream
  tests/test_enterprise_sso.py (the `stripe_price` helper and the tests in TESTS), copied as they
  are. Upstream's `clients` fixture (a full app and database) is replaced by a stand-in in
  conftest.py whose `GET /orgs` returns the one seeded team; conftest.py also runs `async def`
  tests with asyncio.run (upstream uses pytest-asyncio).

The last version (pr05) is the buggy PR #1615 with the fix PR's changes applied: its code change
(billing.py, config.py) and, because the fix renames the setting the tests set, its two edits to
the checkout tests. ground_truth/fix_slice.patch records that change on the slice.
"""
import argparse, ast, shutil, subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

VERSIONS = [
    ("pr01", "4e64f760e"),  # #1113
    ("pr02", "6d704b750"),  # #1164
    ("pr03", "14890e0dc"),  # #1485
    ("pr04", "93f8de858"),  # #1443
    ("pr05", "f0595de0a"),  # #1615, then the fix applied
]
FIX_COMMIT = "c0ab67e0"  # #1616; its first parent is #1615's merge
COPIED = [
    "src/treg/__init__.py",
    "src/treg/application/__init__.py",
    "src/treg/application/billing.py",
    "src/treg/application/enterprise_billing.py",
    "src/treg/domain/__init__.py",
    "src/treg/infra/__init__.py",
]
TESTS = [
    "test_catalog_can_offer_bundle_only",
    "test_stripe_price_floor_hides_offer_and_blocks_checkout",
    "test_checkout_uses_monthly_team_subscription_without_touching_balance",
    "test_checkout_offers_promotion_codes_only_to_allowed_team",
    "test_checkout_refuses_nonmonthly_or_inactive_price",
    "test_checkout_rejects_price_changed_since_plan_was_displayed",
    "test_two_checkout_clicks_create_only_one_stripe_session",
]
HELPERS = ["stripe_price"]
TEST_HEADER = '''"""The Stripe catalog and checkout tests of upstream tests/test_enterprise_sso.py, copied as they
are. The rest of that file needs WorkOS, the web app and a database."""

import asyncio

import pytest

from treg.application import enterprise_billing
from treg.infra.db import session_maker
from treg.models import EnterpriseSSO, Org
'''

PLACEHOLDER = '''# Stand-in for the bench: placeholders for names this slice imports but never calls.


class Placeholder:
    """Any attribute, call or index gives another placeholder."""

    def __init__(self, name="placeholder"):
        self._name = name

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return Placeholder(f"{self._name}.{name}")

    def __call__(self, *args, **kwargs):
        return Placeholder(f"{self._name}()")

    def __getitem__(self, key):
        return Placeholder(f"{self._name}[]")

    def __repr__(self):
        return f"<placeholder {self._name}>"


def module_getattr(module):
    def __getattr__(name):
        if name.startswith("__"):
            raise AttributeError(name)
        return Placeholder(f"{module}.{name}")
    return __getattr__
'''


def placeholder_module(name):
    return (f"# Stand-in for the bench: upstream {name} is not in this slice; every name is a placeholder.\n"
            f"from treg._standin import module_getattr\n\n__getattr__ = module_getattr({name!r})\n")


MODELS = '''# Stand-in for the bench: the two tables the checkout path uses, as plain objects (upstream: SQLModel).
from treg._standin import module_getattr


class Col:
    """A column on the class, for `update(...).where(Model.col == x)`."""

    def __init__(self, name):
        self.name = name

    def __eq__(self, other):
        return ("eq", self.name, other)

    def __le__(self, other):
        return ("le", self.name, other)

    __hash__ = object.__hash__


class Model:
    __pk__ = "id"
    __defaults__: dict = {}

    def __init_subclass__(cls):
        for name in cls.__defaults__:
            setattr(cls, name, Col(name))

    def __init__(self, **kwargs):
        for name, value in {**self.__defaults__, **kwargs}.items():
            self.__dict__[name] = value


class Org(Model):
    __pk__ = "id"
    __defaults__ = {"id": None, "name": "", "slug": "", "suspended": False, "stripe_customer_id": None}


class EnterpriseSSO(Model):
    __pk__ = "org_id"
    __defaults__ = {
        "org_id": None, "plan": None, "subscription_status": None, "stripe_subscription_id": None,
        "workos_org_id": None, "workos_cleanup_completed_at": None, "connection_id": None,
        "directory_id": None, "directory_active": False, "enforced": False,
        "cancel_at_period_end": False, "checkout_token": None, "checkout_pending_until": 0,
        "checkout_url": None,
    }


__getattr__ = module_getattr("treg.models")
'''

DB = '''# Stand-in for the bench: an in-memory database with the session calls the checkout path makes.
import asyncio

from sqlalchemy import Update
from sqlalchemy.exc import IntegrityError

from treg.models import Model

ROWS: dict = {}  # (model class, primary key) -> row


def reset():
    ROWS.clear()


def _matches(row, conds):
    for op, name, value in conds:
        have = getattr(row, name)
        if op == "eq" and not have == value:
            return False
        if op == "le" and not have <= value:
            return False
    return True


class Result:
    def __init__(self, rowcount):
        self.rowcount = rowcount


class Session:
    def __init__(self):
        self.pending = []

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        self.pending = []
        return False

    async def get(self, model, key):
        return ROWS.get((model, key))

    def add(self, row: Model):
        self.pending.append(row)

    async def commit(self):
        rows, self.pending = self.pending, []
        for row in rows:
            key = (type(row), getattr(row, type(row).__pk__))
            if key in ROWS and ROWS[key] is not row:
                raise IntegrityError("duplicate primary key")
            ROWS[key] = row
        await asyncio.sleep(0)

    async def rollback(self):
        self.pending = []

    async def execute(self, stmt):
        if not isinstance(stmt, Update):
            raise NotImplementedError("the stand-in database runs only update(...)")
        n = 0
        for (model, _), row in list(ROWS.items()):
            if model is stmt.model and _matches(row, stmt.conds):
                row.__dict__.update(stmt.changes)
                n += 1
        return Result(n)


def session_maker():
    return Session()
'''

SQLALCHEMY = '''# Stand-in for the bench: `update` for the in-memory database; other names are placeholders.
from treg._standin import Placeholder


class Update:
    def __init__(self, model):
        self.model, self.conds, self.changes = model, [], {}

    def where(self, *conds):
        self.conds.extend(conds)
        return self

    def values(self, **changes):
        self.changes.update(changes)
        return self


def update(model):
    return Update(model)


def __getattr__(name):
    if name.startswith("__"):
        raise AttributeError(name)
    return Placeholder(f"sqlalchemy.{name}")
'''

SQLALCHEMY_EXC = '''# Stand-in for the bench: the two database errors billing.py catches.


class IntegrityError(Exception):
    pass


class OperationalError(Exception):
    pass
'''

STRIPE = '''# Stand-in for the bench: the operation names of upstream infra/stripe.py; tests replace `call`.
from treg._standin import module_getattr

CUSTOMER_CREATE = "Customer.create"
CHECKOUT_SESSION_CREATE = "checkout.Session.create"
PRICE_RETRIEVE = "Price.retrieve"


class StripeError(Exception):
    pass


async def call(operation, /, *, api_key, **kwargs):
    raise RuntimeError("no network in the bench: a test replaces stripe.call")


__getattr__ = module_getattr("treg.infra.stripe")
'''

CONFIG_HEAD = '''# Stand-in for the bench: upstream Settings (pydantic BaseSettings) cut to the billing and SSO
# settings; the setting lines below are upstream text.
from functools import lru_cache


class Settings:
'''
CONFIG_TAIL = '''

@lru_cache
def get_settings() -> Settings:
    return Settings()
'''

CONFTEST = '''# Stand-in for the bench: test plumbing in place of upstream's app, database and pytest-asyncio.
import asyncio
import inspect
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent / "stubs"))
sys.path.insert(0, str(Path(__file__).resolve().parent / "src"))


@pytest.hookimpl(tryfirst=True)
def pytest_pyfunc_call(pyfuncitem):
    if inspect.iscoroutinefunction(pyfuncitem.obj):
        args = {name: pyfuncitem.funcargs[name] for name in pyfuncitem._fixtureinfo.argnames}
        asyncio.run(pyfuncitem.obj(**args))
        return True
    return None


class _Response:
    def __init__(self, body):
        self._body = body

    def json(self):
        return self._body


class Clients:
    """Upstream's `clients` is the web app signed in as the owner of one team. Here `GET /orgs`
    returns that team, and nothing else is served."""

    async def get(self, path):
        assert path == "/orgs", path
        return _Response([{"org_id": 1}])


@pytest.fixture(autouse=True)
def _fresh_database():
    from treg.infra import db
    from treg.models import Org
    db.reset()
    db.ROWS[(Org, 1)] = Org(id=1, name="Test team", slug="test-team")
    yield
    db.reset()


@pytest.fixture
def clients():
    return Clients()
'''


def show(src, commit, path):
    r = subprocess.run(["git", "-C", src, "show", f"{commit}:{path}"], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"{path} missing at {commit}")
    return r.stdout


def config_lines(text):
    lines = text.splitlines(keepends=True)
    a = next(i for i, l in enumerate(lines) if "# OUR billing account's keys" in l)
    b = next(i for i, l in enumerate(lines) if "enterprise_sso_bundle_min_price_usd" in l)
    return "".join(lines[a:b + 1])


def pick_tests(text):
    tree = ast.parse(text)
    lines = text.splitlines(keepends=True)
    out, found = [], []
    for d in tree.body:
        if isinstance(d, (ast.FunctionDef, ast.AsyncFunctionDef)) and d.name in TESTS + HELPERS:
            start = min([d.lineno] + [x.lineno for x in d.decorator_list])
            out.append("".join(lines[start - 1:d.end_lineno]))
            found.append(d.name)
    return out, found


def hunks(patch):
    """(file, old text, new text) for each hunk of a unified diff, context included."""
    file, cur = None, None
    for line in patch.splitlines(keepends=True):
        if line.startswith("+++ b/"):
            file = line[6:].strip()
        elif line.startswith("diff "):
            if cur:
                yield cur
            cur = None
        elif line.startswith("@@"):
            if cur:
                yield cur
            cur = [file, "", ""]
        elif cur is not None and line[:1] in " +-":
            if line[0] in " -":
                cur[1] += line[1:]
            if line[0] in " +":
                cur[2] += line[1:]
    if cur:
        yield cur


SLICE_PATH = {
    "src/treg/application/billing.py": "src/treg/application/billing.py",
    "src/treg/config.py": "src/treg/config.py",
    "tests/test_enterprise_sso.py": "tests/test_enterprise_checkout.py",
}


def apply_fix(src, dest):
    patch = subprocess.run(["git", "-C", src, "diff", f"{FIX_COMMIT}^1", FIX_COMMIT, "--", *SLICE_PATH],
                           capture_output=True, text=True, check=True).stdout
    (ROOT / "ground_truth" / "fix.patch").write_text(patch)
    for file, old, new in hunks(patch):
        f = dest / SLICE_PATH[file]
        s = f.read_text()
        if s.count(old) != 1:
            raise SystemExit(f"fix hunk does not fit {f}")
        f.write_text(s.replace(old, new))


def build(src, version, commit):
    dest = ROOT / "versions" / version
    if dest.exists():
        shutil.rmtree(dest)
    for f in COPIED:
        p = dest / f
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(show(src, commit, f))
    t = dest / "src" / "treg"
    (t / "_standin.py").write_text(PLACEHOLDER)
    for mod, path in [("treg.adsconv", "adsconv.py"), ("treg.analytics", "analytics.py"),
                      ("treg.email", "email.py"), ("treg.domain.money", "domain/money.py"),
                      ("treg.domain.referrals", "domain/referrals.py"),
                      ("treg.application.enterprise_sso", "application/enterprise_sso.py")]:
        (t / path).write_text(placeholder_module(mod))
    (t / "models.py").write_text(MODELS)
    (t / "infra" / "db.py").write_text(DB)
    (t / "infra" / "stripe.py").write_text(STRIPE)
    (t / "config.py").write_text(CONFIG_HEAD + config_lines(show(src, commit, "src/treg/config.py")) + CONFIG_TAIL)
    s = dest / "stubs"
    (s / "sqlalchemy" / "ext").mkdir(parents=True)
    (s / "sqlalchemy" / "__init__.py").write_text(SQLALCHEMY)
    (s / "sqlalchemy" / "exc.py").write_text(SQLALCHEMY_EXC)
    (s / "sqlalchemy" / "ext" / "__init__.py").write_text("# Stand-in for the bench.\n")
    (s / "sqlalchemy" / "ext" / "asyncio.py").write_text(placeholder_module("sqlalchemy.ext.asyncio"))
    (s / "sqlmodel").mkdir()
    (s / "sqlmodel" / "__init__.py").write_text(placeholder_module("sqlmodel"))
    tests, found = pick_tests(show(src, commit, "tests/test_enterprise_sso.py"))
    (dest / "tests").mkdir()
    (dest / "tests" / "test_enterprise_checkout.py").write_text(TEST_HEADER + "\n\n" + "\n\n".join(tests))
    (dest / "conftest.py").write_text(CONFTEST)
    (dest / "pytest.ini").write_text("[pytest]\ntestpaths = tests\n")
    return found


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", required=True)
    a = ap.parse_args()
    for i, (v, c) in enumerate(VERSIONS):
        found = build(a.src, v, c)
        if i == len(VERSIONS) - 1:
            apply_fix(a.src, ROOT / "versions" / v)
            # The fix as it lands on the slice, for make_variants.py: rebuild the buggy slice
            # next to the fixed one and diff them.
            build(a.src, v + "_buggy", c)
            out = subprocess.run(["diff", "-ru", f"versions/{v}_buggy", f"versions/{v}"], cwd=ROOT,
                                 capture_output=True, text=True).stdout
            (ROOT / "ground_truth" / "fix_slice.patch").write_text(out)
            shutil.rmtree(ROOT / "versions" / f"{v}_buggy")
        print(v, c, len(found) - len(HELPERS), "tests")


if __name__ == "__main__":
    main()
