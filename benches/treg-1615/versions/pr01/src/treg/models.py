# Stand-in for the bench: the two tables the checkout path uses, as plain objects (upstream: SQLModel).
from treg._standin import module_getattr


class Col:
    """A column on the class, for `update(...).where(Model.col == x)`."""

    def __init__(self, name):
        self.name = name

    def __eq__(self, other):
        return ("eq", self.name, other)

    def __le__(self, other):
        return ("le", self.name, other)

    __hash__ = object.__hash__


class Model:
    __pk__ = "id"
    __defaults__: dict = {}

    def __init_subclass__(cls):
        for name in cls.__defaults__:
            setattr(cls, name, Col(name))

    def __init__(self, **kwargs):
        for name, value in {**self.__defaults__, **kwargs}.items():
            self.__dict__[name] = value


class Org(Model):
    __pk__ = "id"
    __defaults__ = {"id": None, "name": "", "slug": "", "suspended": False, "stripe_customer_id": None}


class EnterpriseSSO(Model):
    __pk__ = "org_id"
    __defaults__ = {
        "org_id": None, "plan": None, "subscription_status": None, "stripe_subscription_id": None,
        "workos_org_id": None, "workos_cleanup_completed_at": None, "connection_id": None,
        "directory_id": None, "directory_active": False, "enforced": False,
        "cancel_at_period_end": False, "checkout_token": None, "checkout_pending_until": 0,
        "checkout_url": None,
    }


__getattr__ = module_getattr("treg.models")
