import Reference.Common
import Reference.G1

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G1' (external, from PR 8). Ledger text:

Every accepted task's future is resolved exactly once, unless the caller
cancels it first. submit rejects a task only when the queue is shut down
(RuntimeError) or full (QueueFull). Submit after shutdown raises
(RuntimeError). Retries of accepted tasks are never rejected.
shutdown(wait=True) returns once every accepted task is resolved.

Same as G1, except clause 1 becomes:
1'. `accepted t` only if no `shutdownCalled` came before (submit after
    shutdown raises). `rejected t shutDown` only if a `shutdownCalled` came
    before. (Whether a `rejected t full` was justified is G7's job.) A task
    that was accepted is never rejected afterwards. -/
def g1pDecided (xs : List Ext) : Bool :=
  allAt xs fun i e => match e with
    | .accepted _ => !((xs.take i).any isShutdownCalled)
    | .rejected t why =>
      let pre := xs.take i
      !(pre.any (isAccepted t)) && (why != .shutDown || pre.any isShutdownCalled)
    | _ => true

def G1p : Option (Spec Event) := some (Spec.ofExt (boolSpec fun xs done =>
  g1pDecided xs && resolvedAtMostOnce xs && shutdownWaits xs && (!done || allResolvedAtEnd xs)))

end Reference
