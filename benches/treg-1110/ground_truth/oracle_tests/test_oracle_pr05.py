"""Regression test from the fix PR (#1119), copied as it is. Kept apart from versions/: the buggy
PR shipped without it."""


async def test_a_credentialed_non_POST_reaches_the_transport() -> None:
    """Grok Bot sends the Cursor plugin's `${env:TREG_TOKEN}` header unresolved; a 405 on its GET
    probe stopped installs at "Finish plugin setup", so any credential goes on as it did before."""
    from treg.domain.identity import mcp_oauth
    from treg.mcp import RequireAuthForProtectedTools

    live = mcp_oauth.make_access_token(user_id=7, org_id=3, audience=mcp_oauth.mcp_resource_url(),
                                       scope="treg:call")
    for method, token in [("GET", live), ("GET", "treg_per_org_token"),
                          ("GET", "${env:TREG_TOKEN}"), ("HEAD", live)]:
        reached = []

        async def transport(scope, receive, send):
            reached.append(scope["method"])

        scope = {"type": "http", "method": method,
                 "headers": [(b"authorization", f"Bearer {token}".encode())]}
        await RequireAuthForProtectedTools(transport)(scope, None, None)
        assert reached == [method], (method, token)
