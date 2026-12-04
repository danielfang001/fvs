"""Oracle test for the fix PR (#1616): the promotion-code field follows the approved team, not
the slug it has today.

The fix renames the setting (`enterprise_sso_promo_org_slugs` to `enterprise_sso_promo_org_ids`),
so the operator's approval is written in both spellings: team 1, slug `test-team`. Each build
reads the one it has. Then team 1 renames its slug, and a new team 2 takes the old slug."""

from treg.application import enterprise_billing
from treg.infra.db import session_maker
from treg.models import Org


def stripe_price(price_id="price_bundle", amount_cents=29900):
    return {"id": price_id, "active": True, "currency": "usd", "unit_amount": amount_cents,
            "billing_scheme": "per_unit", "recurring": {"interval": "month", "interval_count": 1,
                                                  "usage_type": "licensed"}}


async def test_promo_codes_follow_the_approved_team_not_its_slug(clients, monkeypatch):
    from treg.config import get_settings
    settings = get_settings()
    monkeypatch.setattr(settings, "workos_api_key", "sk_workos_test")
    monkeypatch.setattr(settings, "workos_client_id", "client_test")
    monkeypatch.setattr(settings, "stripe_secret_key", "sk_stripe_test")
    monkeypatch.setattr(settings, "stripe_webhook_secret", "whsec_test")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "price_bundle")
    org_id = (await clients.get("/orgs")).json()[0]["org_id"]
    async with session_maker() as db:
        approved = await db.get(Org, org_id)
        assert approved.slug == "test-team"
    monkeypatch.setattr(settings, "enterprise_sso_promo_org_slugs", "test-team", raising=False)
    monkeypatch.setattr(settings, "enterprise_sso_promo_org_ids", str(org_id), raising=False)
    calls = []

    async def fake_call(operation, *, api_key, **kwargs):
        calls.append((operation, kwargs))
        if operation == enterprise_billing.stripe_adapter.PRICE_RETRIEVE:
            return stripe_price()
        if operation == enterprise_billing.stripe_adapter.CUSTOMER_CREATE:
            return {"id": f"cus_{len(calls)}"}
        return {"url": f"https://checkout.stripe.com/c/pay/{len(calls)}"}

    monkeypatch.setattr(enterprise_billing.stripe_adapter, "call", fake_call)
    # The approved team renames itself.
    async with session_maker() as db:
        approved = await db.get(Org, org_id)
        approved.slug = "test-team-2"
        db.add(approved)
        await db.commit()
    # A new team takes the old slug.
    other_id = org_id + 1
    async with session_maker() as db:
        db.add(Org(id=other_id, name="Another team", slug="test-team"))
        await db.commit()
    await enterprise_billing.start_checkout(org_id, "sso_directory",
        price_id="price_bundle", base="https://treg.example", email="owner@example.com")
    assert calls[-1][1]["allow_promotion_codes"] is True, "the approved team lost its promo field"
    await enterprise_billing.start_checkout(other_id, "sso_directory",
        price_id="price_bundle", base="https://treg.example", email="owner@example.com")
    assert calls[-1][1]["allow_promotion_codes"] is False, "another team got the promo field"
