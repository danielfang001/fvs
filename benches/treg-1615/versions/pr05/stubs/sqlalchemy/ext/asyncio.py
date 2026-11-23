# Stand-in for the bench: upstream sqlalchemy.ext.asyncio is not in this slice; every name is a placeholder.
from treg._standin import module_getattr

__getattr__ = module_getattr('sqlalchemy.ext.asyncio')
