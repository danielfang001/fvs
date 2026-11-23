"""The MCP front door — treg's own operations, exposed to an agent that has no terminal.

A coding agent reaches treg through the CLI, and the skill tells it which commands to run. An agent
inside ChatGPT or a Codex plugin has no CLI, and telling it to install one is where the visitor
leaves. This module is the other door: a small tool set over MCP, so an agent can search the catalog, read
a price and make the call without anything being installed first.

**The catalog is data.** One tool searches it, one reads an entry, and one
calls an endpoint. Exposing every endpoint as its own MCP tool would flood the model's context with
2,600 schemas and make the catalog unusable, which is the opposite of the point.

**One implementation of the rules.** Everything that touches money, tenancy or credentials goes back
through treg's own HTTP API in-process (`httpx.ASGITransport`), rather than reaching into the
internals a second time. `/call/` already enforces the per-member tool ACL, deny rules, the per-user
daily cap, the platform daily cap, the balance reserve and the settle — a second entrance that
re-implemented any of that is exactly how one copy quietly stops being enforced. The cost is one
in-process round trip with no socket, which measured at well under a millisecond.

The **catalog** is read directly from `catalog_store` rather than through the API, because it is
already parsed in memory and answering from it takes ~1 ms. That is a performance choice, not a
permission one: every tool requires a credential, and the transport refuses an uncredentialed call
before it reaches any of them.

**Headers are not identity.** The SDK's own docstring says it and it is worth repeating: the bearer
token arriving on an MCP request is client-supplied input. It is validated against the database on
every call by the same code the HTTP API uses — never trusted because it looks well-formed.

Transport is **stateless streamable HTTP with JSON responses**: production runs more than one
instance, and a session-bound transport would need sticky routing to be reliable.

Mounting has one trap, and it is silent: `app.mount()` does NOT run the mounted app's lifespan, and
the session manager initialises its task group there — every request then fails with "Task group is
not initialized". `bootstrap.py` composes this module's lifespan with its own; see `mcp_lifespan`.
"""

from __future__ import annotations

import json

from starlette.responses import JSONResponse

from .config import get_settings


class RequireAuthForProtectedTools:
    """Answer 401 with `WWW-Authenticate` for any uncredentialed MCP request — eager, not lazy.

    A tool function can return an error dict, but it cannot set an HTTP status or a header — and the
    status and header are the whole point. The MCP spec has a protected resource reply **401** with
    `WWW-Authenticate: Bearer resource_metadata="…"`, because that header is how a client DISCOVERS it
    must authenticate and where to begin. A friendly English sentence inside a 200 tells a human what
    went wrong and tells a program nothing.

    **Every request, not just tool calls.** Every treg tool needs auth, so there is nothing to browse
    anonymously; the spec's canonical flow challenges the client's FIRST request (the `initialize`
    handshake) so OAuth runs before the session proceeds — which is what Stripe/Subframe/AuthKit MCP
    servers do, and what makes a client show "needs authentication" and prompt, rather than "Connected"
    with silent 200s on a server nothing works against. Only notifications and `ping` pass without a
    credential (see `_auth_verdict`); any other HTTP method is challenged the same way, and one
    carrying a credential reaches the transport (`_refuse_non_post`). `.well-known/*` discovery is
    separate GET routes.

    Sits in front of the transport rather than inside it: this is an HTTP concern, and the SDK owns
    everything below.
    """

    def __init__(self, app, *, resource_version: str = "v1"):
        self.app = app
        self.resource_version = resource_version

    async def __call__(self, scope, receive, send):
        if scope["type"] != "http":
            return await self.app(scope, receive, send)
        if scope.get("method") != "POST":
            return await self._refuse_non_post(scope, receive, send)

        chunks: list[bytes] = []
        consumed_messages = []
        body_complete = False
        while True:
            msg = await receive()
            consumed_messages.append(msg)
            if msg["type"] != "http.request":
                break
            chunks.append(msg.get("body", b""))
            if not msg.get("more_body", False):
                body_complete = True
                break
        body = b"".join(chunks)

        # An incomplete request ended by a real disconnect has nothing useful to authenticate, and
        # challenging it would try to write to a socket that is already gone. Let the transport see
        # the exact request/disconnect sequence instead.
        verdict = self._auth_verdict(scope, body) if body_complete else None
        if verdict is not None:
            return await self._challenge(scope, receive, send, invalid=(verdict == "invalid"))

        # The body was consumed to inspect it, so replay the messages we actually received. Once
        # those are exhausted, delegate to the original receive() — only the ASGI server knows when
        # the client disconnected. Fabricating http.disconnect here cancels long-lived requests such
        # as MCP 2026-07-28 subscriptions/listen before they can start their response.
        async def replay():
            if consumed_messages:
                return consumed_messages.pop(0)
            return await receive()

        return await self.app(scope, replay, send)

    async def _refuse_non_post(self, scope, receive, send) -> None:
        """Challenge like a POST; a request carrying a credential goes on to the transport.

        A 405 for a credentialed GET broke installs: Grok Bot sends the Cursor plugin's
        `Bearer ${env:TREG_TOKEN}` unresolved, read the 405 as a failed connection, and stopped at
        "Finish plugin setup" instead of listing tools. Only a missing or dead credential is refused."""
        verdict = self._token_verdict(scope)
        if verdict is not None:
            return await self._challenge(scope, receive, send, invalid=(verdict == "invalid"))
        return await self.app(scope, receive, send)

    def _auth_verdict(self, scope, body: bytes) -> str | None:
        """None = pass through. "missing" = no credential. "invalid" = a DEAD access token.

        **Eager, not lazy.** Every treg tool needs auth, so there is nothing to browse anonymously —
        and the MCP spec's canonical flow has the client's FIRST request (the `initialize` handshake)
        answered with 401 so it discovers the authorization server and runs OAuth before proceeding.
        A production MCP server (Stripe, Subframe, AuthKit) does exactly this; FastMCP even tracks a
        401-free `initialize` as a bug (#3020). Leaving `initialize`/`tools/list` open was why Claude
        Code showed "✔ Connected" and never prompted — a connected-but-unusable server. So we
        challenge every non-notification JSON-RPC request without a valid credential, whatever the
        method. (`.well-known/*` metadata is separate GET routes, untouched — that is discovery.)

        The "invalid" case is what makes refresh work end to end. An OAuth client whose access token
        expired presents it anyway; per RFC 6750 the resource answers 401 with
        `error="invalid_token"`, and THAT is the signal on which the client silently runs its refresh
        grant — rather than giving up with "requires re-authorization".

        Only tokens that CLAIM to be our OAuth access tokens are judged here
        (`looks_like_access_token`); a per-org or identity token is the API's to validate downstream,
        and those callers (Codex with an env var) are not OAuth clients and cannot refresh anyway.
        """
        try:
            rpc = json.loads(body or b"{}")
        except ValueError:
            return None         # malformed input is the transport's problem, not ours to relabel
        method = rpc.get("method")
        # Notifications carry no id and expect no response — challenging one would be a 401 nobody
        # asked for. `ping` is the liveness check and must answer without a token. Everything else
        # (initialize, tools/list, tools/call, prompts/*, resources/*) needs a credential.
        if not isinstance(method, str) or method.startswith("notifications/") or method == "ping":
            return None
        return self._token_verdict(scope)

    def _token_verdict(self, scope) -> str | None:
        """None = a credential to pass on. "missing" = none. "invalid" = a DEAD access token."""
        token = ""
        for k, v in scope.get("headers", []):
            if k.lower() == b"authorization" and v.strip():
                token = v.decode("latin-1").strip()
                token = token[7:].strip() if token.lower().startswith("bearer ") else token
                break
        if not token:
            return "missing"
        from .domain.identity import mcp_oauth
        if mcp_oauth.looks_like_access_token(token) and \
                mcp_oauth.read_access_token_any(token, self.resource_version) is None:
            return "invalid"
        return None             # a live access token, or a per-org token the tool validates itself

    async def _challenge(self, scope, receive, send, *, invalid: bool = False) -> None:
        from .domain.identity import mcp_oauth

        base = get_settings().public_url.rstrip("/")
        suffix = "/mcp/v2" if self.resource_version == "v2" else ""
        meta = f"{base}/.well-known/oauth-protected-resource{suffix}"
        # The spec SHOULDs a `scope` in the challenge so a client requests the right scopes up front,
        # least-privilege, without a second round-trip. These match scopes_supported in the metadata.
        oauth_scope = " ".join(mcp_oauth.scopes_for_resource(self.resource_version))
        if invalid:
            # RFC 6750 §3.1: the expired/invalid-token challenge. `error="invalid_token"` is the
            # machine-readable cue on which an OAuth client runs its refresh grant instead of
            # bothering the human.
            www = (f'Bearer error="invalid_token", error_description="the access token is expired or invalid", '
                   f'scope="{oauth_scope}", resource_metadata="{meta}"')
            payload = {"error": "invalid_token",
                       "error_description": ("the access token is expired or invalid — refresh the "
                                             "grant, or re-authorize at " + base + "/oauth/authorize"),
                       "resource_metadata": meta}
        else:
            www = f'Bearer scope="{oauth_scope}", resource_metadata="{meta}"'
            payload = {"error": "unauthorized",
                       "error_description": ("this MCP server needs a treg grant — authorize at "
                                             f"{base}/oauth/authorize, or send a per-org token as a bearer"),
                       "resource_metadata": meta}
        # The header the spec is actually about: it names where to discover how to authenticate.
        await JSONResponse(payload, status_code=401,
                           headers={"WWW-Authenticate": www})(scope, receive, send)
