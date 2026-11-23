"""The tests of upstream tests/test_oauth_refresh.py that drive `oauth.refresh` and
`oauth.exchange_code` directly. The rest of that file needs the app, its database and the test
upstream server."""

from __future__ import annotations

import json
import time

import httpx

from treg import oauth


def _x_like_transport(calls: list[str]) -> httpx.MockTransport:
    def handler(request: httpx.Request) -> httpx.Response:
        body = request.read().decode()
        if request.headers.get("authorization", "").startswith("Basic "):
            assert "client_secret=" not in body  # Basic AND body secret would be double-auth
            calls.append("basic")
            return httpx.Response(200, json={"access_token": "VIA-BASIC", "expires_in": 7200})
        calls.append("body")
        return httpx.Response(401, json={"error": "invalid_client"})  # X's actual behavior
    return httpx.MockTransport(handler)


def _basic_blob(**extra) -> dict:
    return {"access_token": "OLD", "refresh_token": "RT", "client_id": "cid",
            "client_secret": "csec", "token_uri": "https://x.test/2/oauth2/token", **extra}


async def test_refresh_honors_recorded_basic_auth_method():
    calls: list[str] = []
    async with httpx.AsyncClient(transport=_x_like_transport(calls)) as client:
        new = await oauth.refresh(_basic_blob(token_endpoint_auth_method="client_secret_basic"), client)
    assert calls == ["basic"]  # no body-auth attempt at all
    assert new["access_token"] == "VIA-BASIC"


async def test_legacy_blob_without_method_retries_with_basic_and_learns():
    # Connections minted before the method was persisted: first attempt is body auth (401),
    # the retry succeeds with Basic, and the blob records what worked so next time is one call.
    calls: list[str] = []
    async with httpx.AsyncClient(transport=_x_like_transport(calls)) as client:
        new = await oauth.refresh(_basic_blob(), client)
    assert calls == ["body", "basic"]
    assert new["access_token"] == "VIA-BASIC"
    assert new["token_endpoint_auth_method"] == "client_secret_basic"


async def test_refresh_body_auth_providers_unaffected():
    # Google et al: secret in the body, no Authorization header — the pre-fix path, byte for byte.
    def handler(request: httpx.Request) -> httpx.Response:
        assert "authorization" not in request.headers
        assert "client_secret=csec" in request.read().decode()
        return httpx.Response(200, json={"access_token": "VIA-BODY", "expires_in": 3600})
    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        new = await oauth.refresh(_basic_blob(), client)
    assert new["access_token"] == "VIA-BODY"
    assert "token_endpoint_auth_method" not in new  # learned nothing; nothing failed


async def test_exchange_code_persists_basic_auth_method_into_blob():
    # The blob is the ONLY thing refresh() has months later — PendingOAuth is long deleted. If the
    # method doesn't ride along here, every X/Pinterest refresh reverts to body auth and 401s.
    from treg import crypto
    from treg.models import PendingOAuth

    p = PendingOAuth(
        state="s", org_id=1, owner="o@x", provider="x", scopes="tweet.read",
        auth_uri="https://x.test/authorize", token_uri="https://x.test/2/oauth2/token",
        client_id="cid", client_secret=crypto.encrypt("csec"), redirect_uri="https://treg/cb",
        token_endpoint_auth_method="client_secret_basic",
    )

    def handler(request: httpx.Request) -> httpx.Response:
        assert request.headers.get("authorization", "").startswith("Basic ")
        return httpx.Response(200, json={"access_token": "A", "refresh_token": "R", "expires_in": 3600})

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        blob = await oauth.exchange_code(p, "the-code", client)
    assert blob["token_endpoint_auth_method"] == "client_secret_basic"

    # And a Google-shaped pending (default method) must NOT grow the field.
    g = PendingOAuth(
        state="s2", org_id=1, owner="o@x", provider="google-analytics", scopes="r",
        auth_uri="https://g.test/auth", token_uri="https://g.test/token",
        client_id="cid", client_secret=crypto.encrypt("csec"), redirect_uri="https://treg/cb",
    )

    def g_handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(200, json={"access_token": "A", "refresh_token": "R", "expires_in": 3600})

    async with httpx.AsyncClient(transport=httpx.MockTransport(g_handler)) as client:
        gblob = await oauth.exchange_code(g, "the-code", client)
    assert "token_endpoint_auth_method" not in gblob
