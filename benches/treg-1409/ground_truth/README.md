# The answer key (never shown to the agents)

## The bug (#1409)

`quoted_absent(q, rows)` takes every quoted phrase in the question as one the rows must mention,
including a phrase the search excludes. `Acme pricing -"careers"` with the row "Acme pricing plans"
is judged absent, so the `question_miss` rule that uses it turns a good page into a miss. The route
then tries the next provider (each attempt billed) and, once every provider "missed", answers 200
with `outcome: miss` and no results.

## The fix (#1412, merged 2026-11-03)

A quoted phrase whose token starts with `-` (`-"careers"`, `-intitle:"jobs"`) is skipped. Required
phrases are still checked: `"Acme" -"careers"` against rows that only mention careers is still a
miss. Code change: `fix.patch`. The fix PR's own description:

> `quoted_absent(q, results)` (added in #1409, wired into the `web.search` and `google.serp.organic`
> `question_miss` rule by #1411) treated every quoted phrase as one the rows must mention, including
> phrases the search operator excludes.
>
> `Acme pricing -"careers"` with rows like "Acme pricing plans" evaluated to a question miss. The
> route then moved on to the next provider (each attempt billed) and, once every provider "missed",
> returned 200 with `outcome: miss` and `output.results: null`.

## Oracle tests

`oracle_tests/test_oracle_pr05.py`: the three cases the fix PR added to the parametrized upstream
test. All three fail on the buggy variant and pass on the corrected version. `run.py` checks this.

## Note on the ticket

#1409's own description already states the buggy rule ("True only when the question quotes at
least one phrase ... and no row carries any quoted phrase"). Its examples do not cover an excluded
phrase. PR 4's ticket (#1407) treats `-site:` as "not a restriction", which is the same idea for
`site:`.
