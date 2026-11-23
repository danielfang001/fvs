# Stand-in for the bench: `update(...).where(...).values(...)` as a plain record the stand-in
# AsyncSession applies to its in-memory rows.
from __future__ import annotations


class Update:
    def __init__(self, model):
        self.model = model
        self.conditions: list[tuple[str, object]] = []
        self.changes: dict = {}

    def where(self, *conditions):
        self.conditions.extend(conditions)
        return self

    def values(self, **changes):
        self.changes.update(changes)
        return self


def update(model) -> Update:
    return Update(model)
