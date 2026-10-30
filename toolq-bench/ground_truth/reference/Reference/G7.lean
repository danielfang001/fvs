import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G7 (external, from PR 8). Ledger text:

With max_pending set, submit never blocks: it raises QueueFull exactly when accepting would put more than max_pending tasks in the waiting queue. submit_group accepts all of its calls or none.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G7 : Option (Spec Event) := none

end Reference
