# reset() at 0 does nothing

Calling `reset()` on a counter that is already at 0 does nothing and returns
False, so callers can tell whether anything was reset.
