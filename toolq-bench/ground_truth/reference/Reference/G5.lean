import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G5 (internal, from PR 4). Ledger text:

A task is attempted at most retries + 1 times.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
Internal: may use `impl` events. -/
def G5 : Option (Spec Event) := none

end Reference
