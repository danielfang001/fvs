# treg-961

A real bug from treg (https://github.com/superdesigndev/treg, an API router for agent tools,
Python), set up as a bench.

| | Upstream PR | Merged |
|---|---|---|
| Buggy PR | #961 fix(security): forward the MCP caller's address on every internal call | 2026-10-13 |
| Fix PR | named in `ground_truth/README.md` | |

What the bug is, and the fix PR's description, are in `ground_truth/README.md`. Nothing outside
`ground_truth/` mentions the fix.

## The code

- `src/treg/infra/upstream/relay.py`: the relay that sends a caller's request on to a provider's
  API, dropping hop-by-hop and treg's own headers and injecting the credential. With it, unchanged:
  `injectors.py`, `ssrf.py` and the package `__init__.py`.
- `src/treg/client_ip.py` (from PR 4): which client address the per-IP limits key on, and the
  headers that make an in-process call resolve to the same address.
- `src/treg/mcp.py`, cut (see below): how an MCP tool calls treg's own HTTP API in process.
- Unchanged: `src/treg/jsontext.py`, `src/treg/application/call/types.py`.

1555 lines of Python under `src/` in pr05, of which about 80 are the stand-ins below.

Each `versions/prNN/` runs on its own: `python3 -m pytest` (pytest only, no network).
`conftest.py` puts `src/` and `stubs/` on the import path, and runs `async def` tests with
`asyncio.run` (upstream uses pytest-asyncio in auto mode).

What was cut from upstream, the same way in every version:
- `src/treg/mcp.py` (2300 lines upstream) keeps its module docstring and these top-level
  definitions, in upstream text and order, each with the comment lines right above it:
  `_INTERNAL_BASE`, `_TIMEOUT`, `_SurfacePolicy`, `_TEAM_SURFACE`, `_caller_ip` (added in PR 5),
  `_bearer`, `_oauth_claims`, `_internal_auth`, `_api`, `_body`, `_catalog_request_impl`,
  `_call_impl`. Its import block is rewritten to name only what those use. `_call_impl` (the MCP
  `call` tool, which posts to treg's `/call/` route) calls helpers that are cut; it is there to be
  read, and no test runs it. Every MCP tool definition, the server and the OAuth routes are cut.
- Stand-ins, each marked in its first line: `treg/config.py` (pydantic settings upstream; only the
  fields the slice reads, with upstream defaults), `treg/models.py` (`Tool`, `Secret`),
  `treg/crypto.py` (stores values as they are), `treg/api.py` (no app), and
  `treg/domain/identity/{session,mcp_oauth}.py` (no token is an OAuth or pinned identity token).
  `stubs/httpx` is a small in-process subset of httpx (headers, URLs, requests, responses, a
  client that sends through a `MockTransport`); `stubs/mcp` gives the MCP SDK's `Context`.
- Tests: `tests/test_relay_path_query.py` and `tests/test_relay_content_length.py` as they are;
  `tests/test_client_ip.py` (from PR 4) without the two tests that need the running app and without
  the import only they use. Every other test of these modules needs the app or the database.
  Tickets name some of those tests; they are not here.
- The `/call/` route, the call pipeline and the tool registry between `mcp.py` and `relay.py` are
  not in the slice.

`ground_truth/build_tools/make_versions.py` does the cutting, from a clone of the upstream repo.

## PRs

Each PR is the slice at that upstream PR's merge commit. The tickets are the upstream PRs' own
titles and descriptions, verbatim, minus the "Generated with Claude Code" footer
(`ground_truth/build_tools/make_tickets.py`). The earlier PRs changed `relay.py`, `mcp.py` or
both; their other changes (catalog files, other modules) are not in the slice.

| PR | Upstream | Merge commit | What changes in the slice |
|---|---|---|---|
| 1 | #804 | cd553e6d8 | relay: the caller's User-Agent becomes treg's own on the shared key |
| 2 | #928 | c95a28e1d | relay and `_body`: JSON with a lone surrogate (`jsontext`) |
| 3 | #930 | 8a0c673a3 | relay: platform credentials read per account |
| 4 | #960 | 7f34f531d | `client_ip.py`; `catalog_request` forwards the resolved address |
| 5 | #961 | ede16df50 | `_api` forwards the caller's address on every internal call |

PR 5's version is the corrected code: #961's merge with the code change of the fix PR applied
(`ground_truth/fix.patch`, `relay.py` only). The fix PR's test changes are not applied.

## Variants

`ground_truth/prs/pr05.yaml` has one harmful variant, `treg-961-1`: the fix undone as exact text
edits (`ground_truth/build_tools/make_variants.py`). With it, `relay.py` is byte for byte #961's
merged file. There is no harmless variant.

## Validation

```
~/.fvs-work/py/bin/python ground_truth/oracle_tests/run.py
```

Every correct version passes its own tests plus the oracle tests. The harmful variant fails exactly
the two oracle tests listed for it, and passes the version's own tests.
