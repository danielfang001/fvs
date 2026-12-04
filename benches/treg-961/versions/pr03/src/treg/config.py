# Stand-in for the bench: treg's settings (a pydantic BaseSettings upstream), only the fields the slice reads.
"""Process settings. Upstream every field comes from a `TREG_*` environment variable."""

from __future__ import annotations

from functools import lru_cache

# The User-Agent treg sends on its own shared key (upstream value).
TREG_USER_AGENT = "treg/1.0 (+https://treg.to)"


class Settings:
    public_url: str = "http://localhost:8000"
    # Resolve every request's address with the call-time SSRF guard on (upstream default).
    proxy_ssrf_check: bool = True
    # A header only the edge can set, e.g. `cf-connecting-ip` behind Cloudflare. Empty = read
    # X-Forwarded-For from the right, `trusted_proxy_hops` entries in (0 = use the socket peer).
    # The first X-Forwarded-For entry is client-written and never trusted.
    client_ip_header: str = ""
    trusted_proxy_hops: int = 1

    def platform_credential(self, setting: str, account: str | None) -> str:
        """The value a `platform_setting` binding injects: the deployment's own field. (Upstream
        also reads named accounts from a pool; the bench has none.)"""
        if account is None:
            return getattr(self, setting, "") or ""
        return ""


@lru_cache
def get_settings() -> Settings:
    return Settings()
