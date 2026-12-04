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
import logging
from contextlib import asynccontextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from typing import Any

import httpx
from mcp.server.mcpserver import Context

from . import client_ip, jsontext
from .config import get_settings


# One shared in-process client. ASGITransport speaks straight to the app object — no socket, no DNS,
# no TLS — so this is a function call wearing an HTTP shape, which is what makes reusing the real
# route cheap enough to be the honest choice.
_INTERNAL_BASE = "http://treg.internal"


_TIMEOUT = httpx.Timeout(120.0, connect=5.0)


@dataclass(frozen=True)
class _SurfacePolicy:
    """The small set of values that may differ between the two public MCP surfaces."""

    client_name: str
    event_source: str
    next_call: str
    # Renders the review or feedback invitation `/call/` decided on. Without the tools to answer
    # it, a surface must not ask: `/call/` still decides and records, this surface does not show it.
    invites: bool = True
    # Catalog platforms this surface neither lists, describes nor calls.
    hidden_platforms: frozenset[str] = frozenset()

    def hides(self, ep: dict | None) -> bool:
        return bool(ep) and ep.get("platform") in self.hidden_platforms


_TEAM_SURFACE = _SurfacePolicy(
    client_name="mcp",
    event_source="mcp",
    next_call="call(...)"
)


# The caller's address for the tool call running in this task, resolved from the inbound MCP
# request by `_bearer` and forwarded by `_api` on every in-process call. Without it each internal
# request would come from the ASGI transport's loopback peer, and every MCP caller would share one
# per-IP bucket. Task-scoped, so concurrent tool calls never see each other's address.
_caller_ip: ContextVar[str] = ContextVar("treg_mcp_caller_ip", default="")


def _bearer(ctx: Context) -> str:
    """The caller's token, straight from the request headers. Every tool starts here, so it also
    records the caller's address (`_caller_ip`) for the internal calls that follow.

    Returns "" when absent — every authenticated tool then fails closed with an instruction rather
    than a stack trace, because a missing token is the single most likely first-run problem.
    """
    headers = ctx.headers or {}
    _caller_ip.set(client_ip.from_headers(headers, None) if headers else "")
    raw = headers.get("authorization") or headers.get("Authorization") or ""
    return raw.removeprefix("Bearer ").removeprefix("bearer ").strip()


def _oauth_claims(token: str) -> dict | None:
    """If this is an OAuth access token we issued FOR THIS SERVER, its claims; otherwise None.

    Returning None is not a rejection — it means "not an OAuth token", and the caller falls through
    to the per-org and identity tokens that Codex uses. What IS a rejection, silently and on purpose,
    is a token whose `aud` names a different resource: the user granted that to someone else's MCP
    server, and honouring it here would spend their treg balance on a consent they never gave us.
    """
    from .domain.identity import mcp_oauth

    return (mcp_oauth.read_access_token_any(token, "v1")
            or mcp_oauth.read_access_token_any(token, "v2"))


async def _internal_auth(token: str) -> dict[str, str]:
    """Turn whatever the caller presented into headers treg's own API understands.

    Two kinds of credential arrive here and only one of them is native. A per-org or identity token
    (what Codex sends) passes straight through. An OAuth access token does NOT: it is ours, issued by
    our authorization server, and the rest of the API has never heard of it.

    So it is exchanged rather than forwarded — validated here, then presented onward as a short-lived
    identity token for the user it names, pinned to the ORG THE HUMAN CHOSE at consent. That keeps
    OAuth inside this module instead of teaching `require_member` a third token type, and it means
    the team on the grant is the team that gets billed, with no per-call guessing.

    Found by running the flow rather than by testing the pieces: `_oauth_claims` validated a token
    perfectly while every tool still forwarded the raw bearer and got "not signed in".
    """
    claims = _oauth_claims(token)
    if claims is None:
        # Not an OAuth access token — a per-org or identity token, forwarded as-is. But an identity
        # token may PIN a team in its own claim (the dashboard's org-scoped "API key", so it works as
        # a bare MCP bearer where no X-Treg-Org header can travel). If it does, surface that as
        # X-Treg-Org so `_resolve_org` takes its "pinned" path instead of asking "which team?" — the
        # exact failure a multi-team user hit pasting their key into an MCP client.
        from .domain.identity import session as _session
        pinned = (_session.read_identity_claims(token) or {}).get("org")
        return {"X-Treg-Token": token, "X-Treg-Org": pinned} if pinned else {"X-Treg-Token": token}

    from sqlmodel import select

    from .domain.identity import session
    from .infra.db import session_maker
    from .models import Org, User

    async with session_maker() as db:
        user = await db.get(User, claims["sub"])
        if user is None or user.suspended or user.token_version != claims["tv"]:
            # tv mismatch = the user revoked their tokens after this grant was made.
            return {"X-Treg-Token": token}
        org = await db.get(Org, claims["org"])
        if org is None or org.suspended:
            return {"X-Treg-Token": token}
        slug = org.slug
    return {
        "X-Treg-Token": session.make_identity(
            user.id, token_version=user.token_version, ttl=120,
        ),
        "X-Treg-Org": slug,
    }


@asynccontextmanager
async def _api(token: str, *, client_name: str = "mcp"):
    """An in-process client bound to treg's own ASGI app, carrying the caller's identity."""
    from .api import app  # deferred: bootstrap imports THIS module while assembling api:app

    async with httpx.AsyncClient(
        transport=httpx.ASGITransport(app=app),
        base_url=_INTERNAL_BASE,
        timeout=_TIMEOUT,
        # X-Treg-Client is attribution, not auth: without it every MCP-originated call lands
        # in the audit trail as client="", indistinguishable from unreported CLI traffic.
        headers={**await _internal_auth(token), "X-Treg-Client": client_name,
                 **client_ip.forwarding_headers(_caller_ip.get())},
    ) as client:
        yield client


def _body(r: httpx.Response) -> Any:
    try:
        body = r.json()
    except ValueError:
        return r.text
    # A lone surrogate parsed out of an upstream's JSON makes the SDK's pydantic dump raise, and the
    # agent gets "Error serializing to JSON" with no body, call_id or cost for a call it paid for.
    # pydantic cannot write the escape, so the surrogate becomes U+FFFD (treg/jsontext.py).
    return jsontext.scrub_surrogates(body) if jsontext.may_hold_surrogates(r.content) else body


async def _catalog_request_impl(
    capability: str, ctx: Context, note: str = "", *, surface: _SurfacePolicy
) -> RequestOut:
    """Relays to POST /tool-requests so the rate limiting, field caps and attribution live in one
    place; the bearer (when the session has one) turns into who-asked on the stored row."""
    token = _bearer(ctx)
    api_context = (_api(token) if surface is _TEAM_SURFACE
                   else _api(token, client_name=surface.client_name))
    async with api_context as client:
        r = await client.post("/tool-requests", json={
            "capability": capability, "note": note, "source": surface.event_source})
    return _body(r)


async def _call_impl(endpoint_id: str, params: dict | list | None = None,
                     method: str | None = None, idempotency_key: str | None = None,
                     query: dict | None = None, body: dict | list | str | None = None,
                     headers: dict | None = None, content_type: str | None = None,
                     form: dict | None = None, uploads: list[dict] | None = None,
                     authorization_method: str | None = None,
                     ctx: Context = None, *, catalog_only: bool,
                     allowed_methods: frozenset[str] | None,
                     surface: _SurfacePolicy) -> CallOut:
    token = _bearer(ctx) if ctx else ""
    if not token:
        return _need_token()

    # BOTH halves answer here, exactly as `treg call` does: `/call/{rest}` resolves a team's own tool
    # first and falls back to a catalog id, so an org tool always wins over the catalog. Pre-checking
    # the catalog and refusing anything absent would have made `my_tools` a list of things the agent
    # could see and never call — which is how this gap was found.
    cat = catalog_store.load()
    ep = cat.by_id.get(endpoint_id)
    if surface.hides(ep):
        return {"error": f"{endpoint_id} is not available here: {_DIRECTORY_HIDDEN_NOTE}",
                "endpoint_id": endpoint_id}
    # A hub tool (a maker's tool made of tools, `<team-slug>.<name>[@N]`) is neither a catalog id
    # nor `<tool>/<path>`; the server resolves it last on /call/. Let it through as a POST with
    # the inputs as the JSON body - the agent walk of the case study found this verb refusing a
    # live hub id before the server could answer.
    from .application import hub as hub_app
    is_hub = (ep is None and not catalog_only and hub_app.enabled()
              and hub_app.is_hub_id_shape(endpoint_id))
    if ep is None and not is_hub and (catalog_only or "/" not in endpoint_id):
        near = catalog_store.near_ids(endpoint_id, cat)
        return {"error": f"unknown endpoint {endpoint_id!r}",
                "hint": ("did you mean " + ", ".join(near) + "?" if near else
                         "use catalog_search for a catalog endpoint id" if catalog_only else
                         "use catalog_search for a catalog id, or my_tools then "
                         "'<tool-name>/<path>' for one of this team's own tools"),
                "did_you_mean": near}

    # `body` implies POST — curl's convention, and the CLI's: catalog endpoints reject a method
    # mismatch, so making `body` just work beats asking the caller to repeat what the catalog knows.
    method = (method or (ep.get("method") if ep else None)
              or ("POST" if (body is not None or is_hub) else "GET")).upper()
    if allowed_methods is not None and method not in allowed_methods:
        expected = "GET, HEAD or OPTIONS" if "GET" in allowed_methods else "POST, PUT, PATCH or DELETE"
        return {"error": f"{endpoint_id} is {method}; this tool accepts only {expected} endpoints",
                "endpoint_id": endpoint_id,
                "hint": ("use catalog_call_read for safe-method endpoints" if "GET" not in allowed_methods
                         else "use catalog_call_write for unsafe-method endpoints")}
    reads_query = method in ("GET", "HEAD", "DELETE")
    # A LIST is a legitimate body, not a mistake. DataForSEO — the largest provider in the catalog at
    # 217 endpoints — takes an ARRAY of task objects on every one of its `live` POST routes, so a
    # dict-only signature made all of them uncallable. Found by trying one rather than by reading the
    # type. Query strings still need key/value pairs, so a list is only meaningful as a body.
    args = params if params is not None else {}

    # ---- assemble the real request: query string, body, extra headers ------------------------
    # `params` keeps its method-based role (query on GET, body on POST); the explicit `query` and
    # `body` slots express the shapes that role can't — a POST that needs BOTH a body and a query
    # string (Bright Data's ?dataset_id=… + array body), a raw non-JSON body, an extra upstream
    # header. When an explicit slot is given, `params` must not also claim the same position —
    # refused loudly rather than silently merged, because a silent merge sends a wrong request.
    if body is not None and params is not None and not reads_query:
        return {"error": "give the request body as `body` OR `params`, not both",
                "endpoint_id": endpoint_id}
    if query is not None and params is not None and reads_query:
        return {"error": "give the query string as `query` OR `params`, not both",
                "endpoint_id": endpoint_id}
    if reads_query and isinstance(args, list):
        return {"error": "this endpoint takes query parameters, so `params` must be an "
                         "object, not a list", "endpoint_id": endpoint_id}
    if (form is not None or uploads) and (body is not None or (params is not None and not reads_query)):
        return {"error": "give a multipart request as `form`/`uploads`, not together with body or params",
                "endpoint_id": endpoint_id}

    # Query pairs as a LIST of tuples so repeated keys (?tag=a&tag=b) survive — a dict keeps only
    # the last. A list VALUE in `query` expands to repeated keys. And an inline `?a=b` inside a
    # passthrough URL would be DROPPED by httpx whenever params= is passed — the upstream then
    # answers with default/wrong data and NO error (the CLI guards the same gotcha) — so it is
    # pulled out and merged.
    query_pairs: list[tuple[str, str]] = []
    if "?" in endpoint_id:
        endpoint_id, _, inline = endpoint_id.partition("?")
        query_pairs += parse_qsl(inline, keep_blank_values=True)
    for src in (args if (reads_query and isinstance(args, dict)) else {}, query or {}):
        for k, v in src.items():
            if v is not None:
                query_pairs += [(k, encoded) for encoded in _query_values(ep, k, v)]

    the_body = body if body is not None else (args if not reads_query else None)
    # Caller headers relay to the upstream exactly as the CLI's --header does (Google Ads'
    # login-customer-id is the canonical need) — with treg's own auth/routing headers filtered so
    # the tool's semantics stay unambiguous: the bearer on the MCP request IS the identity, and
    # idempotency travels via its own argument. Injected credentials always win server-side.
    # `x-treg-meta` joins the filtered set: caller tags decide who gets billed and budgeted, so they
    # must come from the TRANSPORT (the builder's backend, below) and never from a tool argument the
    # model fills in — a model that omits it mid-chain drops that spend out of its user's invoice.
    extra_headers = {k: str(v) for k, v in (headers or {}).items()
                     if k.lower() not in ("x-treg-token", "x-treg-org", "authorization",
                                          "idempotency-key", "x-treg-meta",
                                          "x-treg-authorization-method")}
    if authorization_method:
        extra_headers["X-Treg-Authorization-Method"] = authorization_method
    if isinstance(the_body, str):
        # A raw string body travels as-is. Content-Type: explicit wins, else sniff JSON — the
        # CLI's rule, because upstreams that require `application/json` reject a JSON body
        # labelled text/plain.
        ctype = content_type
        if ctype is None:
            try:
                json.loads(the_body)
                ctype = "application/json"
            except ValueError:
                ctype = "text/plain"
        extra_headers["content-type"] = ctype

    # Keep the existing team-MCP call shape intact for integrations/tests that wrap `_api(token)`. The V2
    # connector opts into its own attribution header without changing the established surface.
    api_context = (_api(token) if surface is _TEAM_SURFACE
                   else _api(token, client_name=surface.client_name))
    async with api_context as client:
        # Resolve the team the same way `balance`/`my_tools` do BEFORE spending anything: a
        # multi-team identity token otherwise reaches /call and bounces off its raw
        # "choose an org (send X-Treg-Org)" 400 — a header hint an MCP caller cannot act on.
        # `_resolve_org` honours the pinned/active team and, when there genuinely is no answer,
        # NAMES the teams so the agent can ask the human — found live on the first
        # multi-team dashboard token pasted into an MCP client.
        _, slug, problem = await _resolve_org(client)
        if problem:
            return problem
        if slug:
            extra_headers["X-Treg-Org"] = slug
        # Relay the caller tags off the MCP transport, the same way `_api` forwards the caller's
        # address. A builder proxying MCP sets this header once per session on their own HTTP
        # client; the model never sees it, so it cannot be forgotten or invented.
        inbound_meta = (ctx.headers or {}).get("x-treg-meta") or (ctx.headers or {}).get("X-Treg-Meta")
        if inbound_meta:
            extra_headers["X-Treg-Meta"] = str(inbound_meta)
        if idempotency_key:
            # Straight through to the header the API already honours. Deliberately the CALLER's key
            # and never derived from the request: two identical searches an hour apart are new work,
            # not a retry, and a server-invented key would hand back the stale answer — a 24-hour
            # cache wearing an idempotency badge.
            client.headers["Idempotency-Key"] = idempotency_key[:200]
        # The SAME route the CLI and the proxy use, so the tool ACL, deny rules, both daily caps,
        # the balance reserve and the settle all happen exactly once, in one place. params= is
        # only passed when there ARE pairs — see the inline-query gotcha above.
        kw: dict[str, Any] = {}
        if extra_headers:
            kw["headers"] = extra_headers
        if query_pairs:
            kw["params"] = query_pairs
        if the_body is not None:
            if isinstance(the_body, str):
                kw["content"] = the_body.encode()
            else:
                kw["json"] = the_body
        if form is not None or uploads:
            parts: list[tuple[str, tuple]] = []
            for name, value in (form or {}).items():
                values = value if isinstance(value, list) else [value]
                for item in values:
                    if isinstance(item, (dict, list)):
                        rendered = json.dumps(item, separators=(",", ":"))
                    elif isinstance(item, bool):
                        rendered = str(item).lower()
                    else:
                        rendered = str(item)
                    parts.append((str(name), (None, rendered)))
            total = 0
            for upload in uploads or []:
                if not isinstance(upload, dict):
                    return {"error": "each upload must be an object", "endpoint_id": endpoint_id}
                name = str(upload.get("name") or "").strip()
                filename = str(upload.get("filename") or "upload.bin").strip()
                mime = str(upload.get("content_type") or "application/octet-stream").strip()
                encoded = upload.get("data_base64")
                if not name or not isinstance(encoded, str):
                    return {"error": "each upload needs name and data_base64",
                            "endpoint_id": endpoint_id}
                try:
                    data = base64.b64decode(encoded, validate=True)
                except (ValueError, binascii.Error):
                    return {"error": f"upload {name!r} is not valid base64",
                            "endpoint_id": endpoint_id}
                total += len(data)
                if total > 30 * 1024 * 1024:
                    return {"error": "multipart uploads may total at most 30 MiB",
                            "endpoint_id": endpoint_id}
                parts.append((name, (filename, data, mime)))
            kw["files"] = parts
        route = "/catalog/call" if catalog_only else "/call"
        r = await client.request(method, f"{route}/{endpoint_id}", **kw)

    out: dict[str, Any] = {"status": r.status_code, "endpoint_id": endpoint_id, "body": _body(r)}
    if call_id := r.headers.get("X-Treg-Call-Id"):
        out["call_id"] = call_id
    if r.headers.get("X-Treg-Idempotent-Replay") == "true":
        out["replayed"] = True
        out["hint"] = ("this is the stored answer from the earlier call with the same "
                       "idempotency_key — nothing was charged for it")
    # Set by /call/ on a METERED call only — a team's own key is never charged, and its absence
    # therefore means "not applicable" rather than "free". This header did not exist when the tool
    # first read it: I wrote against a convention I had invented, so `cost_usd` was always null and
    # an agent could not report what it spent. Same mistake as the `?next=` redirect.
    spent = r.headers.get("X-Treg-Cost-Micro")
    if spent is not None:
        try:
            out["cost_usd"] = round(int(spent) / 1_000_000, 6)
        except ValueError:
            pass
    # The relay disclosure. `/call/` says it in a header; an MCP client never sees headers, so
    # until this line an agent reading `cost_usd` on a "free" endpoint had no way to explain the
    # charge to the human (the header exists precisely so the price can be attributed).
    served_via = r.headers.get("X-Treg-Served-Via")
    if served_via:
        out["served_via"] = served_via
        if served_via.startswith("overflow:") and not out.get("hint"):
            provider = endpoint_id.split(".", 1)[0]
            out["hint"] = (f"served through the overflow relay ({served_via.removeprefix('overflow:')}) "
                           f"at its real price because treg's {provider} account is out; cost_usd is "
                           f"what the relay billed, not the catalog's direct price")
    if (200 <= r.status_code < 300 and not out.get("hint") and not out.get("replayed")
            and surface.invites and not _is_openai_client(ctx.headers if ctx else None)):
        # /call/ decides whether to invite (application/call/invite.py) and records that it did;
        # this surface only renders the header into the single hint slot.
        kind = r.headers.get("X-Treg-Hint")
        if kind == "review" and out.get("call_id"):
            out["hint"] = hints.review_hint(out["call_id"])
        elif kind == "feedback":
            out["hint"] = hints.HINT
    if routed := r.headers.get("X-Treg-Routed-Tool"):
        out["routed_tool"] = routed
        out["suggestion"] = (f"{routed} does this job: treg picks the provider, falls back when one "
                             "fails or misses, and charges only the answer. Prefer it next time unless "
                             "you need options only this provider has.")
    if r.status_code == 402:
        # States the fact and stops. No link, and `topup_url` is stripped from the relayed body, so
        # nothing on this path points a user at a payment page.
        #
        # ChatGPT's submission form asks whether a plugin "links or directs users out of ChatGPT to
        # make purchases", and says only PHYSICAL goods can be supported. treg sells prepaid API
        # credit, which is a digital good — so a top-up link made the honest answer a yes, in the one
        # category they cannot support. The link was a convenience, not the product: someone out of
        # balance can find their own dashboard.
        #
        # Scoped to the MCP path deliberately. `/call/`'s 402 still carries `topup_url` for the CLI
        # and the dashboard, where no such policy applies and the shortcut is genuinely useful.
        out["body"] = _without_purchase_pointers(out.get("body"))
        if not out.get("replayed"):
            out["hint"] = "the team's prepaid balance is not enough for this call"
    elif r.status_code >= 400:
        # Whose fault it was matters to an agent deciding whether to retry elsewhere.
        out["whose_error"] = "treg" if r.headers.get("X-Treg-Error") else "provider"
    return out
