# The answer key (never shown to the agents)

## The bug (#1174)

For a stored OAuth connection whose blob's `client_id` is one of treg's own apps, the refresh
(`HTTPXOAuthRefreshPort` with `oauth_providers.registry_client_secret`) sends treg's current client
secret from the environment, to the `token_uri` the blob names, and writes that secret back into
the blob. A team member controls the blob (`POST /secrets` with `kind: oauth`, `PATCH /secrets`, or
a bring-your-own connect), and treg's client ids are public (they appear in consent URLs). So a
blob that names treg's Google client id with `token_uri` set to the member's own server receives
treg's live Google client secret on the next refresh, and the secret is stored in a blob the team
can read through a local run. Rotating the secret does not help.

## The fix (#1176, merged 2026-10-23)

The decision moves to where the `Secret` row is known. `ensure_fresh` takes a `platform` callback,
`oauth_providers.platform_refresh_blob(provider, method, blob)`. It returns an outgoing blob only
when the row's `provider` is a registry provider, the blob's `client_id` equals that provider's
configured client id, and the refresh sends a client secret. The outgoing blob carries the env
secret and the provider's own `token_uri`. After the exchange, `client_secret` and `token_uri` are
restored to the stored blob's values. `HTTPXOAuthRefreshPort` sends only what it is given, so
`oauth.refresh(blob, client)` no longer substitutes any secret. Code change: `fix.patch`.

The fix PR's own description starts:

> ## Urgent: fixes a credential leak introduced by #1174 (live)
>
> #1174 made refresh use the deployment's current OAuth client secret whenever a stored blob's
> `client_id` matched one of treg's apps. But the secret was then sent to the blob's own `token_uri`
> and written back into the blob, and a team member controls that blob (`POST /secrets` with
> `kind: oauth`, `PATCH /secrets`, or a bring-your-own connect). treg's client ids are public (they
> appear in consent URLs), so a blob naming one with `token_uri` pointing at the member's own server
> received treg's live client secret on the next refresh. Rotating the secret does not help; the new
> secret leaks the same way.

## Oracle tests

`oracle_tests/test_oracle_pr05.py`: the fix PR's two new tests, driving `oauth.ensure_fresh` on
the bench's in-memory session instead of upstream's app database.
- `test_platform_connection_refreshes_at_the_providers_endpoint_with_current_secret`: a Google
  Search Console connection whose blob points at another host refreshes at
  `https://oauth2.googleapis.com/token` with the rotated secret, and the stored blob keeps its old
  secret.
- `test_a_blob_naming_treg_client_id_without_platform_provenance_never_gets_the_secret`: an
  uploaded blob (no provider) naming treg's client id and another `token_uri` is refreshed there
  with its own secret only; the rotated secret is in neither the request nor the stored blob.

Both fail on the buggy variant and pass on the corrected version. `run.py` checks this.

## Note on the ticket

#1174's description states the rule plainly ("when a blob's `client_id` is one this deployment
configures, refresh sends the current env secret ... and writes it back into the blob"). It does
not say where the blob's `token_uri` comes from or who can write the blob. The slice does not show
who can write a blob either (the secrets API is cut), so a reviewer has to know or ask that
stored OAuth blobs can be uploaded by a team member.
