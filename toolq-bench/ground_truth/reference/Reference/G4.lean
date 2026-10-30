import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G4 (external, from PR 4). Ledger text:

A call that raises an Exception is attempted again until it succeeds or has been attempted retries + 1 times; then its future holds the last exception.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G4 : Option (Spec Event) := none

end Reference
