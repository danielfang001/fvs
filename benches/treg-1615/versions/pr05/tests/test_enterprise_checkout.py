"""The Stripe catalog and checkout tests of upstream tests/test_enterprise_sso.py, copied as they
are. The rest of that file needs WorkOS, the web app and a database."""

import asyncio

import pytest

from treg.application import enterprise_billing
from treg.infra.db import session_maker
from treg.models import EnterpriseSSO, Org


def stripe_price(price_id="price_bundle", amount_cents=29900):
    return {"id": price_id, "active": True, "currency": "usd", "unit_amount": amount_cents,
            "billing_scheme": "per_unit", "recurring": {"interval": "month", "interval_count": 1,
                                                  "usage_type": "licensed"}}


async def test_catalog_can_offer_bundle_only(monkeypatch):
    from treg.config import get_settings
    settings = get_settings()
    monkeypatch.setattr(settings, "stripe_secret_key", "sk_stripe_test")
    monkeypatch.setattr(settings, "enterprise_sso_only_price_id", "price_sso")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "price_bundle")
    async def fake_call(operation, *, api_key, **kwargs):
        assert operation == enterprise_billing.stripe_adapter.PRICE_RETRIEVE
        return stripe_price(kwargs["id"], 17400 if kwargs["id"] == "price_sso" else 29900)
    monkeypatch.setattr(enterprise_billing.stripe_adapter, "call", fake_call)
    monkeypatch.setattr(settings, "enterprise_sso_bundle_only", False)
    assert {item["id"] for item in await enterprise_billing.catalog()} == {"sso", "sso_directory"}
    monkeypatch.setattr(settings, "enterprise_sso_bundle_only", True)
    assert [item["id"] for item in await enterprise_billing.catalog()] == ["sso_directory"]
    async def inactive_price(operation, *, api_key, **kwargs):
        return {**stripe_price(kwargs["id"]), "active": False}
    monkeypatch.setattr(enterprise_billing.stripe_adapter, "call", inactive_price)
    assert await enterprise_billing.catalog() == []
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "")
    assert await enterprise_billing.catalog() == []


async def test_stripe_price_floor_hides_offer_and_blocks_checkout(clients, monkeypatch):
    from treg.config import get_settings
    settings = get_settings()
    monkeypatch.setattr(settings, "stripe_secret_key", "sk_stripe_test")
    monkeypatch.setattr(settings, "stripe_webhook_secret", "whsec_test")
    monkeypatch.setattr(settings, "workos_api_key", "sk_workos_test")
    monkeypatch.setattr(settings, "workos_client_id", "client_test")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_only", True)
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "price_bundle")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_min_price_usd", 250)
    async def cheap_price(operation, *, api_key, **kwargs):
        assert operation == enterprise_billing.stripe_adapter.PRICE_RETRIEVE
        return stripe_price("price_bundle", 2900)
    monkeypatch.setattr(enterprise_billing.stripe_adapter, "call", cheap_price)
    assert await enterprise_billing.catalog() == []
    org_id = (await clients.get("/orgs")).json()[0]["org_id"]
    with pytest.raises(enterprise_billing.EnterpriseBillingError, match="configured minimum"):
        await enterprise_billing.start_checkout(org_id, "sso_directory",
            price_id="price_bundle", base="https://treg.example", email="owner@example.com")


async def test_checkout_uses_monthly_team_subscription_without_touching_balance(clients, monkeypatch):
    from treg.config import get_settings
    settings = get_settings()
    monkeypatch.setattr(settings, "workos_api_key", "sk_workos_test")
    monkeypatch.setattr(settings, "workos_client_id", "client_test")
    monkeypatch.setattr(settings, "stripe_secret_key", "sk_stripe_test")
    monkeypatch.setattr(settings, "stripe_webhook_secret", "whsec_test")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_only", True)
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "price_bundle")
    monkeypatch.setattr(settings, "enterprise_sso_promo_org_ids", "999999")
    org_id = (await clients.get("/orgs")).json()[0]["org_id"]
    calls = []
    async def fake_call(operation, *, api_key, **kwargs):
        assert api_key == "sk_stripe_test"
        calls.append((operation, kwargs))
        if operation == enterprise_billing.stripe_adapter.PRICE_RETRIEVE:
            assert kwargs == {"id": "price_bundle"}
            return stripe_price()
        if operation == enterprise_billing.stripe_adapter.CUSTOMER_CREATE:
            return {"id": "cus_test"}
        return {"url": "https://checkout.stripe.com/c/pay/test"}
    monkeypatch.setattr(enterprise_billing.stripe_adapter, "call", fake_call)
    result = await enterprise_billing.start_checkout(org_id, "sso_directory",
        price_id="price_bundle", base="https://treg.example", email="owner@example.com")
    assert result["url"].startswith("https://checkout.stripe.com/")
    checkout = calls[-1][1]
    assert checkout["mode"] == "subscription"
    assert checkout["line_items"] == [{"quantity": 1, "price": "price_bundle"}]
    assert checkout["allow_promotion_codes"] is False
    assert [operation for operation, _ in calls] == [
        enterprise_billing.stripe_adapter.PRICE_RETRIEVE,
        enterprise_billing.stripe_adapter.CUSTOMER_CREATE,
        enterprise_billing.stripe_adapter.CHECKOUT_SESSION_CREATE]
    assert checkout["subscription_data"]["metadata"]["treg_org_id"] == str(org_id)


async def test_checkout_offers_promotion_codes_only_to_allowed_team(clients, monkeypatch):
    from treg.config import get_settings
    settings = get_settings()
    monkeypatch.setattr(settings, "workos_api_key", "sk_workos_test")
    monkeypatch.setattr(settings, "workos_client_id", "client_test")
    monkeypatch.setattr(settings, "stripe_secret_key", "sk_stripe_test")
    monkeypatch.setattr(settings, "stripe_webhook_secret", "whsec_test")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "price_bundle")
    org_id = (await clients.get("/orgs")).json()[0]["org_id"]
    monkeypatch.setattr(settings, "enterprise_sso_promo_org_ids", f"999999, {org_id}")
    calls = []

    async def fake_call(operation, *, api_key, **kwargs):
        calls.append((operation, kwargs))
        if operation == enterprise_billing.stripe_adapter.PRICE_RETRIEVE:
            return stripe_price()
        if operation == enterprise_billing.stripe_adapter.CUSTOMER_CREATE:
            return {"id": "cus_test"}
        return {"url": "https://checkout.stripe.com/c/pay/test"}

    monkeypatch.setattr(enterprise_billing.stripe_adapter, "call", fake_call)
    await enterprise_billing.start_checkout(org_id, "sso_directory",
        price_id="price_bundle", base="https://treg.example", email="owner@example.com")
    assert calls[-1][1]["allow_promotion_codes"] is True


async def test_checkout_refuses_nonmonthly_or_inactive_price(clients, monkeypatch):
    from treg.config import get_settings
    settings = get_settings()
    monkeypatch.setattr(settings, "workos_api_key", "sk_workos_test")
    monkeypatch.setattr(settings, "workos_client_id", "client_test")
    monkeypatch.setattr(settings, "stripe_secret_key", "sk_stripe_test")
    monkeypatch.setattr(settings, "stripe_webhook_secret", "whsec_test")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_only", True)
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "price_wrong")
    org_id = (await clients.get("/orgs")).json()[0]["org_id"]
    calls = []

    async def fake_call(operation, *, api_key, **kwargs):
        calls.append(operation)
        price = stripe_price("price_wrong")
        price["recurring"]["interval"] = "year"
        return price

    monkeypatch.setattr(enterprise_billing.stripe_adapter, "call", fake_call)
    with pytest.raises(enterprise_billing.EnterpriseBillingError, match="flat monthly USD"):
        await enterprise_billing.start_checkout(org_id, "sso_directory",
            price_id="price_wrong", base="https://treg.example", email="owner@example.com")
    assert calls == [enterprise_billing.stripe_adapter.PRICE_RETRIEVE]
    async with session_maker() as db:
        assert (await db.get(EnterpriseSSO, org_id)).checkout_pending_until == 0


async def test_checkout_rejects_price_changed_since_plan_was_displayed(clients, monkeypatch):
    from treg.config import get_settings
    settings = get_settings()
    monkeypatch.setattr(settings, "workos_api_key", "sk_workos_test")
    monkeypatch.setattr(settings, "workos_client_id", "client_test")
    monkeypatch.setattr(settings, "stripe_secret_key", "sk_stripe_test")
    monkeypatch.setattr(settings, "stripe_webhook_secret", "whsec_test")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "price_new")
    org_id = (await clients.get("/orgs")).json()[0]["org_id"]
    with pytest.raises(enterprise_billing.EnterpriseBillingError, match="price changed"):
        await enterprise_billing.start_checkout(org_id, "sso_directory", price_id="price_old",
            base="https://treg.example", email="owner@example.com")
    async with session_maker() as db:
        assert await db.get(EnterpriseSSO, org_id) is None


async def test_two_checkout_clicks_create_only_one_stripe_session(clients, monkeypatch):
    from treg.config import get_settings
    settings = get_settings()
    monkeypatch.setattr(settings, "workos_api_key", "sk_workos_test")
    monkeypatch.setattr(settings, "workos_client_id", "client_test")
    monkeypatch.setattr(settings, "stripe_secret_key", "sk_stripe_test")
    monkeypatch.setattr(settings, "stripe_webhook_secret", "whsec_test")
    monkeypatch.setattr(settings, "enterprise_sso_bundle_price_id", "price_bundle")
    org_id = (await clients.get("/orgs")).json()[0]["org_id"]
    async with session_maker() as db:
        org = await db.get(Org, org_id)
        org.stripe_customer_id = "cus_test"
        db.add(org)
        await db.commit()
    calls = []
    async def fake_call(operation, *, api_key, **kwargs):
        calls.append(operation)
        await asyncio.sleep(0.02)
        if operation == enterprise_billing.stripe_adapter.PRICE_RETRIEVE:
            assert kwargs == {"id": "price_bundle"}
            return stripe_price()
        return {"url": "https://checkout.stripe.com/c/pay/test"}
    monkeypatch.setattr(enterprise_billing.stripe_adapter, "call", fake_call)
    results = await asyncio.gather(*(
        enterprise_billing.start_checkout(org_id, "sso_directory",
            price_id="price_bundle", base="https://treg.example", email="owner@example.com")
        for _ in range(2)), return_exceptions=True)
    assert sum(isinstance(item, dict) for item in results) == 1
    assert calls == [enterprise_billing.stripe_adapter.PRICE_RETRIEVE,
                     enterprise_billing.stripe_adapter.CHECKOUT_SESSION_CREATE]
    successful = next(item for item in results if isinstance(item, dict))
    assert (await enterprise_billing.start_checkout(org_id, "sso_directory",
        price_id="price_bundle", base="https://treg.example", email="owner@example.com"))["url"] == successful["url"]
