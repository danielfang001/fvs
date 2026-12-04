"""The tests of upstream tests/test_mcp.py that drive `RequireAuthForProtectedTools` directly.
The rest of that file needs the HTTP app, the MCP SDK and the database."""

import json

import pytest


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
