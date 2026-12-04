"""The tests of upstream tests/test_mcp.py that drive `RequireAuthForProtectedTools` directly.
The rest of that file needs the HTTP app, the MCP SDK and the database."""

import json

import pytest


async def test_auth_body_replay_waits_for_the_real_disconnect_on_a_long_response() -> None:
    """A completed request body is not a disconnect; long responses keep the live receive channel."""
    from treg.mcp import RequireAuthForProtectedTools

    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}).encode()
    original_calls = 0
    downstream_received = []
    sent = []

    async def receive():
        nonlocal original_calls
        original_calls += 1
        if original_calls == 1:
            return {"type": "http.request", "body": body, "more_body": False}
        return {"type": "http.disconnect", "real": True}

    async def send(message):
        sent.append(message)

    async def long_response(scope, receive, send):
        downstream_received.append(await receive())
        await send({"type": "http.response.start", "status": 200, "headers": []})
        await send({"type": "http.response.body", "body": b"still open", "more_body": True})
        downstream_received.append(await receive())

    scope = {"type": "http", "method": "POST", "headers": []}
    await RequireAuthForProtectedTools(long_response)(scope, receive, send)

    assert original_calls == 2
    assert downstream_received == [
        {"type": "http.request", "body": body, "more_body": False},
        {"type": "http.disconnect", "real": True},
    ]
    assert sent[0] == {"type": "http.response.start", "status": 200, "headers": []}


async def test_auth_middleware_preserves_a_real_mid_body_disconnect() -> None:
    """Authentication inspection replays each partial request message and the real disconnect."""
    from treg.mcp import RequireAuthForProtectedTools

    received = []

    async def downstream(scope, receive, send):
        received.append(await receive())
        received.append(await receive())
        received.append(await receive())

    messages = [
        {"type": "http.request", "body": b'{"jsonrpc":', "more_body": True},
        {"type": "http.request", "body": b'"2.0"', "more_body": True},
        {"type": "http.disconnect", "real": True},
    ]

    async def receive():
        return messages.pop(0)

    scope = {"type": "http", "method": "POST", "headers": []}
    await RequireAuthForProtectedTools(downstream)(scope, receive, lambda message: None)

    assert received == [
        {"type": "http.request", "body": b'{"jsonrpc":', "more_body": True},
        {"type": "http.request", "body": b'"2.0"', "more_body": True},
        {"type": "http.disconnect", "real": True},
    ]
