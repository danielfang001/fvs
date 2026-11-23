# Stand-in for the bench: upstream Settings is a pydantic-settings class read from TREG_* env vars.
# Here any setting is read from TREG_<NAME> (empty when unset); the two set-valued ones are parsed.
from __future__ import annotations

import os
from functools import lru_cache

PRIMARY_SLOT = "primary"


def platform_setting_name(provider: str) -> str:
    """The Settings attribute holding treg's own key for `provider` — the string a `platform_setting`
    binding carries, and the only form of a platform credential that ever leaves this module."""
    return "platform_key_" + (provider or "").lower().replace("-", "_")


def _set(raw: str) -> frozenset[str]:
    return frozenset(p.strip().lower() for p in raw.split(",") if p.strip())


class Settings:
    def __getattr__(self, name: str):
        if name.startswith("__"):
            raise AttributeError(name)
        return os.environ.get("TREG_" + name.upper(), "")

    @property
    def paused_providers_set(self) -> frozenset[str]:
        return _set(os.environ.get("TREG_PAUSED_PROVIDERS", ""))

    @property
    def oauth_review_pending_set(self) -> frozenset[str]:
        return _set(os.environ.get("TREG_OAUTH_REVIEW_PENDING", ""))


@lru_cache
def get_settings() -> Settings:
    return Settings()
