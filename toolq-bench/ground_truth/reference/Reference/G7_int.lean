import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G7-int (internal, from PR 8). Ledger text:

QueueFull is raised exactly when accepting would put more than max_pending tasks in the queue waiting to be taken. Retries of accepted tasks are exempt.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
Internal: may use `impl` events. -/
def G7_int : Option (Spec Event) := none

end Reference
