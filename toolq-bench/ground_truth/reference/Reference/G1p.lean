import Fvs.Spec
import Toolq.Events

namespace Reference
open Toolq Fvs

/-- G1' (external, from PR 8). Ledger text:

Every accepted task's future is resolved exactly once, unless the caller cancels it first. submit rejects a task only when the queue is shut down (RuntimeError) or full (QueueFull). Retries of accepted tasks are never rejected. shutdown(wait=True) returns once every accepted task is resolved.

STUB: write by hand. `none` means not written yet; the eval harness skips a
guarantee whose reference spec is `none` and reports it as missing.
External: write it over `Ext` and lift with `Spec.ofExt`. -/
def G1p : Option (Spec Event) := none

end Reference
