# cacheout-60

A real bug from cacheout (https://github.com/dgilland/cacheout, an in-memory cache library for
Python), set up as a bench.

| | Upstream PR | Merged |
|---|---|---|
| Buggy PR | #60 Avoid ghost counters in LFU | 2026-11-15 |
| Fix PR | named in `ground_truth/README.md` | |

What the bug is, and the fix PR's description, are in `ground_truth/README.md`. Nothing outside
`ground_truth/` mentions the fix.

## The code

`src/cacheout/`: the whole package. `cache.py` is the base `Cache` (size limit, per-entry TTL,
`on_get`/`on_set`/`on_delete` callbacks, statistics, memoization); `fifo.py`, `lifo.py`, `lru.py`,
`mru.py`, `lfu.py` and `rr.py` are the subclasses that choose which entry to evict;
`manager.py`, `memoization.py` and `stats.py` are the rest. It imports only the standard library,
so nothing is stubbed. 1,437 lines of Python under `src/` in pr05 (838 of them in `cache.py`).

Each `versions/prNN/` runs on its own: `python3 -m pytest` (pytest only, no network).
`conftest.py` puts `src/` on the import path and runs `async def` tests with `asyncio.run`
(upstream uses pytest-asyncio).

What was cut from upstream, the same way in every version:
- `tests/test_typing.py`: it runs mypy over typed examples and needs `typing_extensions`.
- `test_cache_memoize_async_runtime_error_regression` in `tests/test_cache.py`: it starts a
  `python` subprocess.
- Upstream also runs the doctests in `src/` and measures coverage; `pytest.ini` here runs
  `tests/` only.

Every other test module is there as it is upstream (212 tests in pr01, 296 in pr05).

`ground_truth/build_tools/make_versions.py` does the cutting, from a clone of the upstream repo.

## PRs

Each PR is the slice at that upstream PR's merge commit: the five consecutive upstream PRs that
change `cache.py` or `lfu.py`, ending with #60. The tickets are the upstream PRs' own titles and
descriptions, verbatim (`ground_truth/build_tools/make_tickets.py`).

| PR | Upstream | Merge commit | What changes in the slice |
|---|---|---|---|
| 1 | #54 | 7266e91 | `Cache.expire(key, ttl)`: renew or drop one entry's TTL |
| 2 | #55 | 3b0d5d1 | `delete_expired()` keeps entries a callback refreshed during the sweep |
| 3 | #56 | 9811d74 | reads let timer and `on_delete` callback errors through |
| 4 | #58 | b71bb61 | LFU counts an entry only if it still exists after `on_set` |
| 5 | #60 | b7fa080 | LFU ghost counters; how eviction handles an empty cache or a stale key |

PR 5's version is the corrected code: #60's merge with the code change of the fix PR applied
(`ground_truth/fix.patch`, `cache.py` only). The fix PR's new test file is not applied.

## Variants

`ground_truth/prs/pr05.yaml` has one harmful variant, `cacheout-60-1`: the fix undone as exact
text edits (`ground_truth/build_tools/make_variants.py`). With it, `cache.py` is byte for byte
#60's merged file. There is no harmless variant.

## Validation

```
~/.fvs-work/py/bin/python ground_truth/oracle_tests/run.py
```

Every correct version passes its own tests plus the oracle tests. The harmful variant fails exactly
the oracle test listed for it, and passes the version's own tests.
