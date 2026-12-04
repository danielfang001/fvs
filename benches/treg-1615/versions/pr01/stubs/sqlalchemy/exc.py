# Stand-in for the bench: the two database errors billing.py catches.


class IntegrityError(Exception):
    pass


class OperationalError(Exception):
    pass
