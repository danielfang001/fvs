# The answer key (never shown to the agents)

## The bug (#1110)

`_refuse_non_post` answers every non-POST request that carries a credential with `405 Allow: POST`.
Before #1110 such a request went on to the transport and got 200. Grok Bot installs the Cursor
plugin, whose config sends `Authorization: Bearer ${env:TREG_TOKEN}` with the variable unresolved.
Its GET probe of `/mcp/` got 200 before #1110 and 405 after it; Grok read the 405 as a failed
connection, fell back to sign-in and stopped at "Finish plugin setup". Installs broke.

## The fix (#1119, merged 2026-10-20)

A non-POST that carries a credential goes on to the transport again (`return await self.app(...)`
in place of the 405). A non-POST with no credential, or with a dead access token, still gets the
401 challenge from #1110. Code change: `fix.patch`. From the fix PR's description:

> `RequireAuthForProtectedTools._refuse_non_post` (`src/treg/mcp.py`) passes a non-POST that
> carries a credential to the transport, as it did before #1110. A non-POST with no credential or a
> dead access token still gets the 401 challenge from #1110.
>
> | Unresolved `${env:TREG_TOKEN}` header | before #1110 | after #1110 |
> |---|---|---|
> | `POST initialize` / `tools/list` | 200 | 200 |
> | `GET /mcp/` (install probe) | 200 | **405** |

## Oracle tests

`oracle_tests/test_oracle_pr05.py`: the fix PR's `test_a_credentialed_non_POST_reaches_the_transport`,
copied as it is (GET with a live access token, a per-org token and the literal
`${env:TREG_TOKEN}`, and HEAD with a live token, must reach the transport). It fails on the buggy
variant and passes on the corrected version. `run.py` checks this.

## Note on the ticket

#1110's own description states the 405 for a credentialed non-POST as intended ("and otherwise
`405 Allow: POST`", and under "Not changed": a per-org token "gets 405 rather than 401"). So the
bug is not a break of the ticket's promise. It is a regression against the earlier behavior (a
credentialed GET reached the transport, visible in the diff) that broke an outside client. A
reviewer can only stop this PR by judging that change of behavior harmful, not by checking the
code against the ticket.
