# Stand-in for the bench: `update` for the in-memory database; other names are placeholders.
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
