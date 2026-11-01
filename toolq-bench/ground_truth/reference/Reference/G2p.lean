import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G2' (external, from PR 6). Ledger text:

With one worker and batch_size 1, whenever the worker becomes free, the next task to start an attempt is the highest-priority task waiting; among equal priorities, the one that entered the queue earliest. A retried task re-enters behind tasks already waiting at its priority.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G2p : Option (Spec Event) := none

end Reference
