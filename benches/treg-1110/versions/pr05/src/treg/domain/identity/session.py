"""Signed browser sessions and identity tokens.

Both are tiny stateless HMAC tokens, but newly minted credentials carry a signed ``aud`` claim so a
browser session can never be replayed as an ``X-Treg-Token`` bearer (or vice versa). Legacy tokens
predate that claim; the readers below keep only the compatibility that can be distinguished safely.
"""

from __future__ import annotations

import secrets as _secrets

from ...config import get_settings


# When no signing secret is configured we fall back to a RANDOM per-process key (mirrors
# crypto._EPHEMERAL), NOT a source-visible constant: a static "dev-session-key" would let anyone
# who reads the code forge a session cookie for any user id (incl. a superadmin) — full auth
# bypass. Ephemeral means sessions simply don't survive a restart, the intended loud signal to
# set TREG_SESSION_SECRET / TREG_SECRET_KEY.
_EPHEMERAL_KEY = _secrets.token_bytes(32)


def _key() -> bytes:
    s = get_settings()
    configured = s.session_secret or s.secret_key
    return configured.encode() if configured else _EPHEMERAL_KEY
