# Stand-in for the bench: the MCP OAuth server. No token reads as one of its access tokens here.


def read_access_token_any(token: str, resource_version: str) -> dict | None:
    return None
