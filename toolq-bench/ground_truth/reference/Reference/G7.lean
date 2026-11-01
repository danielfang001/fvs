import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G7 (external, from PR 8). Ledger text:

submit and submit_group never block. A submission is rejected as full only when at least max_pending accepted tasks have not yet started. submit_group is all or nothing: if it is rejected, none of its calls ever starts.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G7 : Option (Spec Event) := none

end Reference
