# treg-1615

A real bug from treg (https://github.com/superdesigndev/treg, an API router for agent tools,
Python), set up as a bench.

| | Upstream PR | Merged |
|---|---|---|
| Buggy PR | #1615 feat(billing): allow SSO promo codes for approved teams | 2026-11-12 |
| Fix PR | named in `ground_truth/README.md` | |

What the bug is, and the fix PR's description, are in `ground_truth/README.md`. Nothing outside
`ground_truth/` mentions the fix.

## The code

`src/treg/application/billing.py` (2606 lines in pr05, the whole upstream file): the one module that
talks to Stripe. Most of it is prepaid top-ups; the last part is the company SSO subscription
(`catalog`, `status`, `start_checkout`, `handle_event`). `enterprise_billing.py` re-exports the SSO
part. Both are upstream text, unchanged.

Each `versions/prNN/` runs on its own: `python3 -m pytest` (pytest only, no network, no database).
`conftest.py` puts `src/` and `stubs/` on the import path.

Stand-ins (each says so on its first line), the same in every version:
- `config.py`: upstream `Settings` is a pydantic BaseSettings with about 500 fields. The stand-in is
  a plain class holding the upstream lines from "# OUR billing account's keys" to the SSO price
  floors, verbatim, and the upstream `get_settings`.
- `models.py`: `Org` and `EnterpriseSSO` as plain objects with the columns the checkout path reads.
  Other model names are placeholders.
- `infra/db.py`: an in-memory database with `session_maker()`, `get`, `add`, `commit` (a second
  row with the same primary key raises `IntegrityError`), `rollback`, and `execute` for
  `update(...).where(...).values(...)`.
- `infra/stripe.py`: the operation names; `call` refuses to run, and tests replace it.
- `stubs/sqlalchemy`, `stubs/sqlmodel`, and `adsconv`, `analytics`, `email`, `domain/money`,
  `domain/referrals`, `application/enterprise_sso`: placeholders (`_standin.py`), so billing.py
  imports. Only the SSO checkout and catalog paths run against them; the top-up code is there to read.

`tests/test_enterprise_checkout.py` holds the Stripe catalog and checkout tests of upstream
`tests/test_enterprise_sso.py` (6 in PRs 1 to 4, 7 in PR 5) and its `stripe_price` helper, copied as
they are. The import lines at the top are cut to what these tests use. Upstream's `clients` fixture
(the web app signed in as a team owner, with a database) is replaced in `conftest.py` by a stand-in
whose `GET /orgs` returns the one seeded team (id 1, slug `test-team`). `conftest.py` also runs
`async def` tests with `asyncio.run`, in place of pytest-asyncio.

`ground_truth/build_tools/make_versions.py` builds all of this from a clone of the upstream repo.

## PRs

Each PR is the slice at that upstream PR's merge commit. The tickets are the upstream PRs' own
titles and descriptions, verbatim, minus the "Generated with Claude Code" footer
(`ground_truth/build_tools/make_tickets.py`).

| PR | Upstream | Merge commit | What changes in the slice |
|---|---|---|---|
| 1 | #1113 | 4e64f760e | The SSO subscription billing, `start_checkout` included |
| 2 | #1164 | 6d704b750 | SSO invoice history in the payment list |
| 3 | #1485 | 14890e0dc | Tiered bonus on automatic top-ups |
| 4 | #1443 | 93f8de858 | Top-up bonus self-heal and Stripe reconciliation |
| 5 | #1615 | f0595de0a | The promotion-code allowlist (see below) |

The SSO part of billing.py did not change between #1113 and #1615, so PRs 2 to 4 are the merges in
between that changed billing.py elsewhere (top-ups and invoices).

PR 5's version is the corrected code: #1615's merge with the fix PR applied. The fix renames the
setting the tests set, so besides its code change (billing.py and config.py) its two edits to the
existing checkout tests are applied too; otherwise the version's own tests would fail on it.
`ground_truth/fix_slice.patch` shows the whole change on the slice.

## Variants

`ground_truth/prs/pr05.yaml` has one harmful variant, `treg-1615-1`: the fix undone as exact text
edits (`ground_truth/build_tools/make_variants.py`). With it, billing.py and the checkout tests are
byte for byte #1615's, and config.py has #1615's setting line. There is no harmless variant.

## Validation

```
~/.fvs-work/py/bin/python ground_truth/oracle_tests/run.py
```

Every correct version passes its own tests plus the oracle test. The harmful variant fails exactly
the oracle test listed for it, and passes the version's own tests.
