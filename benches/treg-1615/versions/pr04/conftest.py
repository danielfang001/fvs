# Stand-in for the bench: test plumbing in place of upstream's app, database and pytest-asyncio.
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
