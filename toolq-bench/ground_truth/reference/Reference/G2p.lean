import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G2' (external, from PR 6). Ledger text:

Tasks are taken highest priority first. Within a priority, tasks are taken in the order they entered the queue; a retried task re-enters behind tasks already waiting at its priority.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G2p : Option (Spec Event) := none

end Reference
