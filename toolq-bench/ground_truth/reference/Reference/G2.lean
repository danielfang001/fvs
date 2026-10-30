import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G2 (external, from PR 1). Ledger text:

Tasks are taken from the queue in submission order.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G2 : Option (Spec Event) := none

end Reference
