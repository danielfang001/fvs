# The answer key (never shown to the agents)

## The bug (#961)

#961 makes `_api` add the MCP caller's address to every in-process call to treg's own API, in
X-Forwarded-For and in the header `TREG_CLIENT_IP_HEADER` names (`cf-connecting-ip` on a
Cloudflare-fronted deployment). The MCP `call` tool posts to `/call/`, which hands the request to
the relay. The relay drops `x-forwarded-*`, `x-real-ip`, `forwarded` and `x-treg-*`, but not
`cf-connecting-ip` or whatever `TREG_CLIENT_IP_HEADER` names, so the provider receives it. A
Cloudflare-fronted provider answers any request carrying `cf-connecting-ip` with 403 error 1000
("DNS points to prohibited IP"). Every MCP `call` to such a provider failed, while the same call
through `/call/` from the CLI or HTTP worked, and a routed MCP call fell through to the next child,
often a pricier one.

Why #961 and not #960: the fix PR names "#960/#961". #960 forwarded the address only from MCP
`catalog_request` to `/tool-requests`, which stores a request and never relays upstream. #961
moved the forwarding into `_api`, so every tool's internal call carries it, `call` included.

## The fix (#972, merged 2026-10-14)

The relay also drops Cloudflare's `cf-connecting-ip` family, `true-client-ip`, `cdn-loop` and the
other `cf-*` edge headers, plus whatever `TREG_CLIENT_IP_HEADER` names. Code change: `fix.patch`
(its parent commit a35eaecd1 has the same `relay.py` and `client_ip.py` as #961; its `mcp.py`
differs only outside the slice). The fix PR's own description:

> The relay now strips the edge's client-address headers before relaying upstream: Cloudflare's
> `cf-connecting-ip` family, `true-client-ip`, `cdn-loop`, plus whatever `TREG_CLIENT_IP_HEADER`
> names. That is the same rule that already drops `x-forwarded-*`, `x-real-ip` and `forwarded`.
>
> Since #960/#961, every in-process MCP -> API call carries the caller's address in
> `TREG_CLIENT_IP_HEADER` (on a Cloudflare-fronted deployment, `cf-connecting-ip`). The relay passed
> that header on. A Cloudflare-fronted provider refuses any request that carries it, with **403
> error 1000 "DNS points to prohibited IP"**. So every MCP `call` to such a provider failed, while
> the same request through `/call/` from the CLI or HTTP succeeded. A routed MCP call fell through
> to the next child, often a pricier one.

## Oracle tests

`oracle_tests/test_oracle_pr05.py`, adapted from the fix PR's tests to run on the slice:
- `test_mcp_call_never_relays_the_edge_address_upstream[cf-connecting-ip | fly-client-ip]`: the
  headers `client_ip.forwarding_headers` builds for an in-process call go through `relay()`; the
  upstream must see neither that header, nor X-Forwarded-For, nor the address. Upstream drives a
  real MCP `call` through the app; the slice has no app.
- `test_a_direct_callers_cloudflare_headers_are_stripped`: the fix PR's addition to
  `test_passthrough` (CF-Connecting-IP, True-Client-IP, CF-Ray, CDN-Loop from a direct caller).

All three cases fail on the buggy variant and pass on the corrected version. `run.py` checks this.

## Note on the tickets

PR 4's ticket (#960) says Cloudflare "answers error 1000 to a client that sends its own copy" of
`cf-connecting-ip`. PR 5's ticket (#961) says `_api` now forwards the address on every internal
call, `call` into `/call` included. The relay's own docstring lists what it strips. A reviewer has
all three pieces without reading anything from the fix.
