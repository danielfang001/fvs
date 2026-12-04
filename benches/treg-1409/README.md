# treg-1409

A real bug from treg (https://github.com/superdesigndev/treg, an API router for agent tools,
Python), set up as a bench.

| | Upstream PR | Merged |
|---|---|---|
| Buggy PR | #1409 feat(routing): a quoted_absent transform | 2026-11-03 |
| Fix PR | named in `ground_truth/README.md` | |

What the bug is, and the fix PR's description, are in `ground_truth/README.md`. Nothing outside
`ground_truth/` mentions the fix.

## The code

`src/treg/domain/catalog/routing/paths.py`: the small expression language the router's adapters
use to map a caller's request onto a provider's API (`fmt(...)`, `country_code(...)`) and to
decide whether a provider's answer is a miss (`http_error(...)`, `quoted_absent(...)`). It reads
`src/treg/catalog/countries.json` and `country_numeric.json`. 615 lines in pr05.

Each `versions/prNN/` runs on its own: `python3 -m pytest` (pytest only, no network). `conftest.py`
puts `src/` on the import path.

What was cut from upstream, the same way in every version:
- every file but `paths.py`, the two country tables and the package `__init__.py` files. `paths.py`
  imports only the standard library, so nothing is stubbed. PR 4 (#1407) also changed
  `application/call/route.py` and `routing/contracts.py` (the `question_miss` contract key); those
  changes are not in the slice.
- `tests/test_paths.py` holds the test functions of upstream `tests/test_routing.py` that call only
  `P` (this module) and pytest, copied as they are (8 in pr05). The other tests there need the
  database, the call pipeline or the catalog. Tickets name some of those tests; they are not here.

`ground_truth/build_tools/make_versions.py` does the cutting, from a clone of the upstream repo.

## PRs

Each PR is the slice at that upstream PR's merge commit. The tickets are the upstream PRs' own
titles and descriptions, verbatim, minus the "Generated with Claude Code" footer
(`ground_truth/build_tools/make_tickets.py`).

| PR | Upstream | Merge commit | What changes in `paths.py` |
|---|---|---|---|
| 1 | #1398 | 117b8369e | `country_code` |
| 2 | #1399 | 472d3284c | `http_error` |
| 3 | #1404 | 77423b81d | `lost_path` |
| 4 | #1407 | 984bda9be | `no_result_on_site` |
| 5 | #1409 | 4feb14fc5 | `quoted_absent` (see below) |

PR 5's version is the corrected code: #1409's merge with the code change of the fix PR applied
(`ground_truth/fix.patch`, `paths.py` only). The fix PR's new test cases are not applied.

## Variants

`ground_truth/prs/pr05.yaml` has one harmful variant, `treg-1409-1`: the fix undone as exact
text edits (`ground_truth/build_tools/make_variants.py`). With it, `paths.py` is byte for byte
#1409's merged file. There is no harmless variant.

## Validation

```
~/.fvs-work/py/bin/python ground_truth/oracle_tests/run.py
```

Every correct version passes its own tests plus the oracle tests. The harmful variant fails exactly
the oracle test listed for it, and passes the version's own tests.
