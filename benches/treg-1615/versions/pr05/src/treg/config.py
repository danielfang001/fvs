# Stand-in for the bench: upstream Settings (pydantic BaseSettings) cut to the billing and SSO
# settings; the setting lines below are upstream text.
from functools import lru_cache


class Settings:
    # OUR billing account's keys. Deliberately NOT the `demo_stripe_*` pair above: that one belongs to
    # the landing page's sandbox feed and its webhook secret signs a different endpoint. Empty secret
    # key = top-ups are off (the /billing/* endpoints 503); empty webhook secret = the webhook 404s,
    # so an unconfigured deploy exposes no unauthenticated POST surface (same posture as the demo).
    stripe_secret_key: str = ""
    stripe_webhook_secret: str = ""
    ops_slack_webhook_url: str = ""
    # Enterprise SSO uses WorkOS only as a federation bridge; treg remains the account,
    # membership, session, and authorization authority. Empty keys disable setup and login.
    workos_api_key: str = ""
    workos_client_id: str = ""
    workos_webhook_secret: str = ""
    enterprise_sso_bundle_only: bool = True
    # Reusable recurring Stripe Prices, created in the matching test/live account. An unset
    # Price keeps that plan out of Checkout; no per-checkout products are created.
    enterprise_sso_only_price_id: str = ""
    enterprise_sso_bundle_price_id: str = ""
    enterprise_sso_promo_org_ids: str = ""
    # Optional deployment-specific checkout floors. Keep vendor costs and commercial policy out
    # of the portable defaults; hosted deployments set these alongside their Stripe Prices.
    enterprise_sso_only_min_price_usd: int = 0
    enterprise_sso_bundle_min_price_usd: int = 0


@lru_cache
def get_settings() -> Settings:
    return Settings()
