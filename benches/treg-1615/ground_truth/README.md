# The answer key (never shown to the agents)

## The bug (#1615)

`start_checkout` offers Stripe's promotion-code field when the team's slug is listed in
`TREG_ENTERPRISE_SSO_PROMO_ORG_SLUGS`. A team can rename its slug. If the approved team `acme`
renames itself to `acme-2`, its checkout no longer offers the field. If another team then takes the
slug `acme`, that team gets the field, and with it the 100% first-invoice pilot code meant for the
approved team.

## The fix (#1616, merged 2026-11-12)

The allowlist names teams by their numeric id: `TREG_ENTERPRISE_SSO_PROMO_ORG_IDS`, compared with
`str(org_id)`. The fix PR's own description:

> Use stable numeric team IDs in `TREG_ENTERPRISE_SSO_PROMO_ORG_IDS` to decide whether SSO Checkout
> shows Stripe's promotion-code field. The setting still defaults to empty. Update the SSO checkout
> tests and money architecture fragment.
>
> The first implementation in #1615 used team slugs. A team can rename its slug, which would
> unexpectedly remove the promotion field or let a later team with that slug see it. Numeric team
> IDs identify the intended team across renames.

`fix.patch` is the upstream change (src and the checkout tests); `fix_slice.patch` is the same
change as it lands on the slice.

## Oracle test

`oracle_tests/test_oracle_pr05.py`, written for the bench (the fix PR added no new test; it only
moved the two existing tests to the new setting). The fix renames the setting, so the test writes
the operator's approval of team 1 (slug `test-team`) in both spellings, and each build reads the
one it has. Then team 1 renames its slug to `test-team-2`, and a new team 2 takes `test-team`.
Team 1's checkout must offer the promo field and team 2's must not. The buggy variant gets both
wrong; the corrected version passes. `run.py` checks this.

## Note on the ticket

#1615's ticket asks for exactly this design: "teams explicitly listed in
`TREG_ENTERPRISE_SSO_PROMO_ORG_SLUGS`", and its rollout says "set the exact approved team slug". To
stop the PR, a reviewer has to see that slugs can be renamed (the slice does not show the rename
route; it shows `Org.slug` and the numeric `org_id` side by side in `start_checkout`, and the
Stripe customer metadata carries both) and judge that a bad key for a pilot discount.
