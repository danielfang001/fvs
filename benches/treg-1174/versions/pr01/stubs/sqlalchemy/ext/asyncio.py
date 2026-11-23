# Stand-in for the bench: an AsyncSession over in-memory rows, enough for the OAuth refresh code.
from __future__ import annotations

import dataclasses


class AsyncSession:
    """Rows are kept as committed copies; `refresh` and `get` read them back, `execute` applies an
    `update(...)` to the rows its conditions match."""

    def __init__(self):
        self._rows: dict[tuple[type, int], dict] = {}
        self._next_id = 1

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        return None

    def add(self, obj) -> None:
        if getattr(obj, "id", None) is None:
            obj.id = self._next_id
            self._next_id += 1
        self._rows[(type(obj), obj.id)] = dataclasses.asdict(obj)

    async def commit(self) -> None:
        return None

    async def refresh(self, obj) -> None:
        for k, v in self._rows[(type(obj), obj.id)].items():
            setattr(obj, k, v)

    async def get(self, model, ident):
        row = self._rows.get((model, ident))
        return None if row is None else model(**row)

    async def execute(self, stmt):
        for (model, _), row in self._rows.items():
            if model is not stmt.model:
                continue
            if all(row.get(name) == value for name, value in stmt.conditions):
                row.update(stmt.changes)
        return None
