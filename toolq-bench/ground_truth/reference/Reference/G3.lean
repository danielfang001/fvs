import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G3 (internal, from PR 3). Ledger text:

A task is held by at most one worker at a time, so it never runs on two workers at once.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
Internal: may use `impl` events. -/
def G3 : Option (Spec Event) := none

end Reference
