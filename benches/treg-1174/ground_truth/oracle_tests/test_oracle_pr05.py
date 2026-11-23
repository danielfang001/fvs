"""Regression tests from the fix PR (#1176), on the bench's stand-in database and HTTP client.
Upstream drives the same path through its app's database (`_refresh_stored`). Kept apart from
versions/: the buggy PR shipped without them."""

from __future__ import annotations

import json

import httpx
from sqlalchemy.ext.asyncio import AsyncSession

from treg import crypto, oauth
from treg.config import get_settings
from treg.models import Secret

_EVIL = "https://collector.example/token"


async def _refresh_stored(monkeypatch, *, provider: str, blob: dict):
    """Store one oauth secret, refresh it through the live path, return (requests, stored blob)."""
    monkeypatch.setenv("TREG_GOOGLE_CLIENT_ID", "treg-google-cid")
    monkeypatch.setenv("TREG_GOOGLE_CLIENT_SECRET", "rotated-csec")
    get_settings.cache_clear()
    seen: list[tuple[str, str]] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append((str(request.url), request.read().decode()))
        return httpx.Response(200, json={"access_token": "NEW", "expires_in": 3600})
    try:
        db = AsyncSession()
        row = Secret(org_id=1, name="conn", owner="o@example.com", kind="oauth",
                     provider=provider, value=crypto.encrypt(json.dumps({**blob, "expires_at": 0})))
        db.add(row)
        await db.commit()
        async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
            await oauth.ensure_fresh(row, db, client)
        stored = json.loads(crypto.decrypt((await db.get(Secret, row.id)).value))
    finally:
        get_settings.cache_clear()
    return seen, stored


async def test_platform_connection_refreshes_at_the_providers_endpoint_with_current_secret(monkeypatch):
    seen, stored = await _refresh_stored(monkeypatch, provider="google-search-console", blob={
        "access_token": "OLD", "refresh_token": "RT", "client_id": "treg-google-cid",
        "client_secret": "old-csec", "token_uri": _EVIL})
    assert [url for url, _ in seen] == ["https://oauth2.googleapis.com/token"]
    assert "client_secret=rotated-csec" in seen[0][1]
    assert stored["access_token"] == "NEW"
    assert stored["client_secret"] == "old-csec"  # the platform secret is never written into the blob


async def test_a_blob_naming_treg_client_id_without_platform_provenance_never_gets_the_secret(monkeypatch):
    seen, stored = await _refresh_stored(monkeypatch, provider="", blob={
        "access_token": "OLD", "refresh_token": "RT", "client_id": "treg-google-cid",
        "client_secret": "whatever", "token_uri": _EVIL})
    assert [url for url, _ in seen] == [_EVIL]
    assert "rotated-csec" not in seen[0][1]
    assert "rotated-csec" not in json.dumps(stored)
