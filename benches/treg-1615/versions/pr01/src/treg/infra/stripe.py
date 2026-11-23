# Stand-in for the bench: the operation names of upstream infra/stripe.py; tests replace `call`.
from treg._standin import module_getattr

CUSTOMER_CREATE = "Customer.create"
CHECKOUT_SESSION_CREATE = "checkout.Session.create"
PRICE_RETRIEVE = "Price.retrieve"


class StripeError(Exception):
    pass


async def call(operation, /, *, api_key, **kwargs):
    raise RuntimeError("no network in the bench: a test replaces stripe.call")


__getattr__ = module_getattr("treg.infra.stripe")
