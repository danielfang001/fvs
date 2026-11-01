import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G2-int (internal, from PR 1). Ledger text:

Tasks are taken from the queue in the order they were accepted.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
Internal: may use `impl` events. -/
def G2_int : Option (Spec Event) := none

end Reference
