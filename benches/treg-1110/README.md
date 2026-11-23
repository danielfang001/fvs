# treg-1110

A real bug from treg (https://github.com/superdesigndev/treg, an API router for agent tools,
Python), set up as a bench.

| | Upstream PR | Merged |
|---|---|---|
| Buggy PR | #1110 fix(mcp): challenge non-POST requests instead of opening an SSE stream | 2026-10-20 |
| Fix PR | named in `ground_truth/README.md` | |

What the bug is, and the fix PR's description, are in `ground_truth/README.md`. Nothing outside
`ground_truth/` mentions the fix.

## The code

`RequireAuthForProtectedTools` in `src/treg/mcp.py`: the ASGI middleware in front of treg's MCP
transport. It reads a POST's JSON-RPC body, answers 401 with `WWW-Authenticate` when the request
has no credential or a dead OAuth access token, and passes everything else on. The token checks
come from `mcp_oauth.py` (HMAC-signed access tokens), which signs with `session._key()`.
About 500 lines of `src/` in pr05, of which 200 are `mcp.py`.

Each `versions/prNN/` runs on its own: `python3 -m pytest` (pytest only, no network).

What was cut from upstream, the same way in every version:
- `mcp.py`: everything but the module docstring, the import lines the class uses and the class
  itself. The MCP tools, the server, the other middleware and `build_mcp_app` are cut.
- `mcp_oauth.py`: everything after `read_access_token` (PKCE, redirect URIs, client registration,
  refresh-token families) and the database imports (`sqlalchemy`, `sqlmodel`, `crypto`, `models`)
  that only that part uses.
- `session.py`: everything but `_key` and what it needs.
- In PRs 2 and 3, upstream's two-line aliases `src/treg/mcp_oauth.py` and `src/treg/session.py`
  (which point at `domain/identity/`) are kept as they are.

Stand-ins (each says so in its first line):
- `src/treg/config.py`: upstream's is a pydantic settings class. This one has only `public_url`,
  `public_host_aliases`, `session_secret`, `secret_key` and the `PUBLIC_HOST_ALIASES` constant.
- `stubs/starlette/responses.py`: a minimal `JSONResponse` (status, JSON body, `content-type`,
  `content-length`, the given headers; no body on HEAD). Starlette is not installed.
- `conftest.py` puts `stubs/` and `src/` on the import path and runs `async def` tests with
  `asyncio.run` (upstream uses pytest-asyncio's auto mode).

`tests/test_mcp_auth.py` holds the test functions of upstream `tests/test_mcp.py` that drive the
class directly, copied as they are (1 in pr01, 2 from pr02 on). The other tests there go through
the HTTP app and the database. #1110's own new test (`test_a_non_POST_is_challenged_like_a_POST_then_refused_not_streamed`)
uses the HTTP client, so it is not in the slice: no visible test covers non-POST requests.

`ground_truth/build_tools/make_versions.py` does the cutting, from a clone of the upstream repo.

## PRs

Each PR is the slice at that upstream PR's merge commit (#206 was squash-merged; its commit is
used). The tickets are the upstream PRs' own titles and descriptions, verbatim, minus the
"Generated with Claude Code" footer (`ground_truth/build_tools/make_tickets.py`).

| PR | Upstream | Commit | What changes in the class |
|---|---|---|---|
| 1 | #206 | 377b75a9a | The body replay keeps the real disconnect |
| 2 | #210 | 3c2707a8d | `mcp_oauth` imported from `domain/identity` |
| 3 | #231 | 1c72f545e | `resource_version` (v1 and v2 MCP surfaces) |
| 4 | #271 | dac928b08 | The last `mcp_oauth` import moves to `domain/identity` |
| 5 | #1110 | 6299e73b0 | Non-POST requests are challenged, then refused with 405 |

PR 5's version is the corrected code: #1110's merge with the code change of the fix PR applied
(`ground_truth/fix.patch`, `mcp.py` only; `mcp.py` is the same at #1110's merge and at the fix's
parent). The fix PR's test changes are not applied.

## Variants

`ground_truth/prs/pr05.yaml` has one harmful variant, `treg-1110-1`: the fix undone as exact text
edits (`ground_truth/build_tools/make_variants.py`). With it, the `mcp.py` slice is byte for byte
the slice of #1110's merged file. There is no harmless variant.

## Validation

```
~/.fvs-work/py/bin/python ground_truth/oracle_tests/run.py
```

Every correct version passes its own tests plus the oracle tests. The harmful variant fails exactly
the oracle test listed for it, and passes the version's own tests.
