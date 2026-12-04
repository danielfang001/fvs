# Stand-in for the bench: the two tables the OAuth code reads (upstream: SQLModel tables), as
# dataclasses with the same fields and defaults. `Secret.id == x` builds an update condition.
from __future__ import annotations

from dataclasses import dataclass, field
from datetime import datetime, timezone


def _now() -> datetime:
    return datetime.now(timezone.utc).replace(tzinfo=None)


class _Column:
    def __init__(self, name: str):
        self.name = name

    def __eq__(self, other):  # a condition for `update(...).where(...)`
        return (self.name, other)

    __hash__ = object.__hash__


@dataclass
class PendingOAuth:
    state: str
    name: str = ""
    owner: str = ""
    client_id: str = ""
    client_secret: str = ""  # encrypted
    auth_uri: str = ""
    token_uri: str = ""
    redirect_uri: str = ""
    id: int | None = None
    org_id: int | None = None
    scopes: str = ""
    provider: str = ""
    authorization_method: str = ""
    code_verifier: str = ""
    auth_params: str = ""
    token_endpoint_auth_method: str = "client_secret_post"
    client_id_param: str = "client_id"
    scope_separator: str = " "
    long_lived_exchange: bool = False
    long_lived_exchange_style: str = ""
    replaces_secret_id: int | None = None
    status: str = "pending"
    secret_id: int | None = None
    detail: str = ""
    created_at: datetime = field(default_factory=_now)


@dataclass
class Secret:
    value: str  # encrypted at rest
    name: str = ""
    id: int | None = None
    org_id: int | None = None
    owner: str = "bootstrap"
    kind: str = "env"
    bundle_id: int | None = None
    health_status: str = "unknown"
    health_detail: str = ""
    health_checked_at: datetime | None = None
    provider: str = ""
    authorization_method: str = ""
    granted_scopes: str = ""
    resource_ref: str = ""
    resource_name: str = ""
    expires_at: datetime | None = None
    last_refresh_at: datetime | None = None
    last_error: str = ""
    created_at: datetime = field(default_factory=_now)


for _name in ("id", "value"):
    setattr(Secret, _name, _Column(_name))
