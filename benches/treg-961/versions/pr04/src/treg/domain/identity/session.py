# Stand-in for the bench: identity tokens. No token carries a pinned team here.


def read_identity_claims(token: str) -> dict | None:
    return None


def make_identity(user_id: int, *, token_version: int, ttl: int) -> str:
    return f"identity-{user_id}"
