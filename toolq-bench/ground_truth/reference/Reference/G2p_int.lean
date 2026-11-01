import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G2'-int (internal, from PR 6). Ledger text:

Tasks are taken highest priority first; among equal priorities, in the order they entered the queue. A retried task re-enters behind tasks already waiting at its priority.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
Internal: may use `impl` events. -/
def G2p_int : Option (Spec Event) := none

end Reference
