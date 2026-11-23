# Stand-in for the bench: upstream treg.domain.money is not in this slice; every name is a placeholder.
from treg._standin import module_getattr

__getattr__ = module_getattr('treg.domain.money')
