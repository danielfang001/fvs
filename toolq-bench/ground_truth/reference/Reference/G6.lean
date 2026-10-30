import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G6 (external, from PR 7). Ledger text:

A group's future resolves with each call's result exactly once, in call order. If any call fails after its retries, the group fails with that call's error. An empty group resolves to [].

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G6 : Option (Spec Event) := none

end Reference
