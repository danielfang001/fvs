import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G1 (external, from PR 1). Ledger text:

Every task submitted before shutdown is accepted, and its future is resolved exactly once, unless the caller cancels it first. submit after shutdown raises. shutdown(wait=True) returns once every accepted task is resolved, and returns promptly when nothing is queued.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G1 : Option (Spec Event) := none

end Reference
