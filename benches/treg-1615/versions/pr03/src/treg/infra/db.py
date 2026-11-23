# Stand-in for the bench: an in-memory database with the session calls the checkout path makes.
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
