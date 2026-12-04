# The answer key (never shown to the agents)

## The bug (#60)

When the cache is full, `Cache.evict()` deletes entries in a loop, and each deletion calls the
user's `on_delete` callback. #60 made that loop catch `StopIteration` (now its signal for "the cache
is empty") and `KeyError` (its signal for "the LFU policy picked a key that is gone") from anywhere
inside `_popitem()`, which includes the callback. So an error the callback raises is taken for one of
those signals:

- `StopIteration` from the callback: eviction stops and `set()` returns normally. Example: a
  `Cache(maxsize=2)` holds `first` and `second`, `on_delete` raises `StopIteration`;
  `set("new", 3)` deletes `first`, swallows the error and stores `new`. The caller never learns that
  its callback failed.
- `KeyError` from the callback: eviction goes on to the next entry instead of stopping.

Before #60 the loop caught only `KeyError` (then its signal for "empty"), so a callback's
`StopIteration` reached the caller. That part is the regression. A callback's `KeyError` was already
swallowed before #60 (the loop stopped instead of going on); #60 changed how, not whether.

## The earlier ticket that states the broken behavior

PR 3's ticket (#56, "Propagate timer and expiration callback errors from cache reads"):

> Timer and deletion callback errors then propagate unchanged, without running the missing-value
> default or incrementing hit/miss statistics for the interrupted read.
>
> This follows the callback error-propagation behavior described in #51, ...

and its problem statement is the same mistake on the read path: "A timer or expiration-triggered
`on_delete` callback raising `KeyError` is treated as an ordinary miss". #56 fixes it for reads
only; capacity eviction is not mentioned. #51 (merged 2026-11-01, before PR 1 of this bench, not in
the slice's history) says it for every deletion: "Exceptions from callbacks propagate, including
KeyError". So the rule the bug breaks is stated two PRs before it, by a ticket in the bench, but for
a different code path (reads) than the one #60 changes (eviction).

## The fix (#74, merged 2026-11-25)

https://github.com/dgilland/cacheout/pull/74. The eviction loop now catches two private exception
classes, `_EmptyCacheError(StopIteration)` and `_MissingCacheKeyError(KeyError)`, which only
`_popitem()` itself raises, so the callback's own exception propagates. Code change: `fix.patch`
(the fix PR's change to `src/cacheout/cache.py`; it applies to #60's file with only line offsets,
because 11 other PRs and 3 direct commits landed between them, and was rewritten as a diff
against #60's file). The fix
PR's own description:

> When capacity eviction invokes `on_delete`, a callback's `KeyError` is mistaken for a stale
> eviction key and its `StopIteration` is mistaken for an empty cache. Eviction can silently continue
> deleting entries or allow an interrupted insertion to finish. Distinguish internal eviction signals
> from callback errors so the original callback exception propagates immediately, retaining
> completed deletion bookkeeping.
>
> Validation: eight regressions fail on the upstream baseline. After the fix, all 351 tests pass
> with Python 3.12, including direct eviction and insertion for Cache and LFUCache, exact exception
> identity, remaining entries, statistics, and recovery. Ruff, mypy, and `git diff --check` pass.

The fix PR does not name #60. That #60 is the origin is shown by the code: the lines
`except StopIteration: break`, `except KeyError: pass` and
`raise StopIteration("popitem(): cache is empty")` that the fix replaces are all added by #60
(`git show b7fa080`).

## Oracle tests

`oracle_tests/test_oracle_pr05.py`: the fix PR's new test file (`tests/test_eviction_errors.py`)
as it is, one test function with 12 cases (`Cache`/`LFUCache` x `evict()`/`set()` x
`KeyError`/`StopIteration`/`ValueError` from `on_delete`). On the buggy variant 8 cases fail (every
`KeyError` and `StopIteration` case); on the corrected version all pass. `run.py` checks this.

Run on PR 4's code (before #60), the 4 `StopIteration` cases pass and the 4 `KeyError` cases fail:
the `StopIteration` cases are the regression, the `KeyError` cases an older bug that the fix also
removes. The corrected PR 5 is therefore stricter than PR 4 for a callback's `KeyError` during
eviction.

## Notes

- Correct PR 5 is #60 plus the fix's code change, as in the treg benches. #60's other change (LFU
  ghost counters, `lfu.py`) is kept.
- Between #60 and #74 upstream, 11 PRs and 3 direct commits landed (one of them, b990a1d,
  reworked memoization keys). None of them changes `set`, `evict`, `popitem`, `_popitem` or
  `_delete`: those functions are identical at #60 and right before #74.
