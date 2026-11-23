# Stand-in for the bench: treg's database models (SQLModel tables upstream), only the fields the relay reads.
from __future__ import annotations


class Tool:
    """A registered upstream API. `bindings` say where each credential is injected."""

    def __init__(self, *, org_id: int = 0, name: str = "", owner: str = "", base_url: str = "",
                 host: str = "", bindings: list | None = None, **_):
        self.org_id, self.name, self.owner = org_id, name, owner
        self.base_url, self.host = base_url, host
        self.bindings = bindings or []


class Secret:
    """A team's stored credential. `value` is encrypted at rest upstream."""

    def __init__(self, *, id: int | None = None, org_id: int = 0, name: str = "", value: str = "", **_):
        self.id, self.org_id, self.name, self.value = id, org_id, name, value
