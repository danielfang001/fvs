# Stand-in for the bench: placeholders for names this slice imports but never calls.


class Placeholder:
    """Any attribute, call or index gives another placeholder."""

    def __init__(self, name="placeholder"):
        self._name = name

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return Placeholder(f"{self._name}.{name}")

    def __call__(self, *args, **kwargs):
        return Placeholder(f"{self._name}()")

    def __getitem__(self, key):
        return Placeholder(f"{self._name}[]")

    def __repr__(self):
        return f"<placeholder {self._name}>"


def module_getattr(module):
    def __getattr__(name):
        if name.startswith("__"):
            raise AttributeError(name)
        return Placeholder(f"{module}.{name}")
    return __getattr__
