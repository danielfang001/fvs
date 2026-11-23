# treg-1174

A real bug from treg (https://github.com/superdesigndev/treg, an API router for agent tools,
Python), set up as a bench.

| | Upstream PR | Merged |
|---|---|---|
| Buggy PR | #1174 fix(connections): refresh treg's own OAuth apps with the current env secret | 2026-10-23 |
| Fix PR | named in `ground_truth/README.md` | |

What the bug is, and the fix PR's description, are in `ground_truth/README.md`. Nothing outside
`ground_truth/` mentions the fix.

## The code

treg's OAuth connections: a registry of providers whose OAuth apps treg owns
(`oauth_providers.py`), the code exchange (`infra/oauth_exchange.py`), refreshing a stored
connection's access token (`domain/connections/refresh.py`, `infra/oauth_refresh.py`), and the
`oauth.py` facade the rest of treg calls. About 1600 lines of upstream code in pr05 (src/ without
the stand-ins).

Each `versions/prNN/` runs on its own: `python3 -m pytest` (pytest only, no network, no database).
`conftest.py` puts `src/` and `stubs/` on the import path and runs `async def` tests with
`asyncio.run` (upstream uses pytest-asyncio).

What was cut from upstream, the same way in every version:
- `oauth_providers.py` keeps its code (the `OAuthProvider` class, `get`, `credentials`,
  `registry_client_secret`, `is_configured`) and four providers: Google Search Console, Google
  Analytics, X and Instagram (with the Meta constants Instagram uses). The other 100 or so
  provider entries, the scope labels, the marketplace listing, the paused-provider texts and the
  platform bindings are cut, and `REGISTRY` lists only the four. 883 lines in pr05 (4367
  upstream).
- `application/connect.py` is cut entirely. Its one call into the refresh code needs the database
  session factory and connection queries. (PR 5 changes that call the same way it changes
  `oauth.ensure_fresh`.)
- Everything else under `src/treg/` is cut. Three modules the kept code imports are replaced by
  small stand-ins written for the bench (each says so in its first line):
  - `config.py`: `get_settings()` reads any setting from `TREG_<NAME>` (upstream: pydantic-settings
    reading the same variables); `PRIMARY_SLOT` and `platform_setting_name` are upstream text.
  - `crypto.py`: a reversible encoding instead of Fernet.
  - `models.py`: `Secret` and `PendingOAuth` as dataclasses with upstream's fields and defaults.
- `stubs/httpx` and `stubs/sqlalchemy`: the few parts of those libraries the code uses. The httpx
  stand-in has `AsyncClient` over a `MockTransport`; the `AsyncSession` stand-in keeps rows in
  memory and applies `update(...).where(...).values(...)`.
- `tests/test_oauth_refresh.py`: the test functions of upstream `tests/test_oauth_refresh.py` that
  need no app, database or test server, copied as they are (4 tests). The rest need the app.
  #1174's own test `test_refresh_uses_the_current_secret_for_treg_apps` is left out of every
  version: it asserts behavior the corrected pr05 no longer has.

`ground_truth/build_tools/make_versions.py` does the cutting, from a clone of the upstream repo.
The stand-ins are in `ground_truth/stubs/`.

## PRs

Each PR is the slice at that upstream merge commit. Changes from upstream PRs not in this list
show up in the diff of the next PR that is. The tickets are the upstream PRs' own titles and
descriptions, verbatim, minus the "Generated with Claude Code" footer
(`ground_truth/build_tools/make_tickets.py`). They describe whole upstream PRs, most of which lies
outside the slice.

| PR | Upstream | Merge commit | What changes in the slice |
|---|---|---|---|
| 1 | #214 | c78d1bf1d | Refresh moves to `domain/connections/refresh.py` and `infra/oauth_refresh.py` |
| 2 | #295 | 70a97ef14 | Instagram Login: authorization methods, `infra/oauth_exchange.py`, `oauth_flow.py` |
| 3 | #345 | 00e98c865 | Review-state gating in `authorization.py` and the provider class |
| 4 | #1155 | 77ebf8ae4 | ruff fixes and comment pruning (also carries TikTok PKCE changes from #1123) |
| 5 | #1174 | c0609c5d4 | Refresh sends treg's current secret for treg's own apps |

PR 5's version is the corrected code: #1174's merge with the code changes of the fix PR applied
to the sliced files (`ground_truth/fix.patch`, which also cuts the unchanged connect.py line).
The fix PR's test changes are not applied.

## Variants

`ground_truth/prs/pr05.yaml` has one harmful variant, `treg-1174-1`: the fix undone as exact
text edits (`ground_truth/build_tools/make_variants.py`, 8 edits in 4 files). With it, every
sliced file is byte for byte #1174's merged file (for `oauth_providers.py`, the same cut of it).
There is no harmless variant.

## Validation

```
~/.fvs-work/py/bin/python ground_truth/oracle_tests/run.py
```

Every correct version passes its own tests plus the oracle tests. The harmful variant fails exactly
the two oracle tests listed for it, and passes the version's own tests.
