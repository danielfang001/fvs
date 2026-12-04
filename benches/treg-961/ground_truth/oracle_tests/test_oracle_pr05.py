"""Regression tests from the fix PR (#972), driven at the relay. Upstream drives an MCP `call` to an
echo upstream through the whole app; the bench has no app, so these send the request the MCP layer
builds (its in-process call carries the caller's address in `TREG_CLIENT_IP_HEADER` and
X-Forwarded-For) straight to `relay()`, and read what the upstream receives. The second test is
the fix PR's addition to `test_passthrough` (a direct caller sending Cloudflare's headers).
Kept apart from versions/: the buggy PR shipped without them."""

from __future__ import annotations

import httpx
import pytest

from treg import client_ip
from treg.application.call.types import UpstreamRequest
from treg.config import get_settings
from treg.infra.upstream import relay as relay_module
from treg.models import Tool


async def _upstream_sees(monkeypatch, raw_headers) -> httpx.Headers:
    seen: dict[str, httpx.Headers] = {}

    async def handler(req: httpx.Request) -> httpx.Response:
        seen["headers"] = req.headers
        return httpx.Response(200, content=b"ok")

    tool = Tool(org_id=1, name="edge", owner="t", base_url="https://api.edge.example",
                host="api.edge.example", bindings=[])
    monkeypatch.setattr(relay_module.get_settings(), "proxy_ssrf_check", False, raising=False)
    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        req = UpstreamRequest(method="GET", raw_headers=tuple(raw_headers), query_items=(),
                              body_stream=None, has_body=False)
        resp = await relay_module.relay(req, "https://api.edge.example/echo", tool, {}, client)
        await resp.close()
    return seen["headers"]


@pytest.mark.parametrize("header", ["cf-connecting-ip", "fly-client-ip"])
async def test_mcp_call_never_relays_the_edge_address_upstream(monkeypatch, header):
    """The address `_api` forwards is for treg's own limiters. Relayed upstream, a Cloudflare-fronted
    provider refuses the request (403 error 1000, "DNS points to prohibited IP"), so every MCP call
    to one would fail."""
    monkeypatch.setattr(get_settings(), "client_ip_header", header)
    forwarded = client_ip.forwarding_headers("203.0.113.9")
    assert header in {k.lower() for k in forwarded}
    raw = [(k.encode(), v.encode()) for k, v in forwarded.items()]
    raw += [(b"x-treg-token", b"tok"), (b"x-treg-client", b"mcp"), (b"accept", b"*/*")]
    seen = await _upstream_sees(monkeypatch, raw)
    assert header not in seen and "x-forwarded-for" not in seen
    assert "203.0.113.9" not in str(seen)


async def test_a_direct_callers_cloudflare_headers_are_stripped(monkeypatch):
    monkeypatch.setattr(get_settings(), "client_ip_header", "")
    raw = [(b"CF-Connecting-IP", b"1.2.3.4"), (b"True-Client-IP", b"1.2.3.4"), (b"CF-Ray", b"0-PDX"),
           (b"CDN-Loop", b"cloudflare"), (b"X-Keep", b"yes")]
    seen = await _upstream_sees(monkeypatch, raw)
    assert seen.get("x-keep") == "yes"
    for leak in ("cf-connecting-ip", "true-client-ip", "cf-ray", "cdn-loop"):
        assert leak not in seen, leak
