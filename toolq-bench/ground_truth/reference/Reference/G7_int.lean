import Reference.Common
import Reference.G7

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G7-int (internal, from PR 8). Ledger text:

QueueFull is raised exactly when accepting would put more than max_pending
tasks in the queue waiting to be taken. Retries of accepted tasks are exempt.

At each submission's decision (its first `accepted`/`rejected` event; a group
of k calls is decided as one), with q = tasks waiting in the queue just
before it:
1. `rejected _ full` exactly when max_pending is set and q + k > max_pending,
   unless the submission was refused for another reason (shutdown, or
   `other`, which is G1's job).
2. Retries are exempt: `requeued` is never checked against max_pending, and a
   task that was accepted is never accepted or rejected again. -/
def g7IntDecided (evs : List Event) : Bool :=
  let xs := extEvents evs
  allAt evs fun i e =>
    let pre := evs.take i
    let decide (t : Nat) (why : Option Why) : Bool :=
      let fresh := !(pre.any (· == .ext (.accepted t)))
      let (k, first) := match groupOf xs t with
        | none => (1, true)
        | some (_, calls) => (calls.length, !(pre.any fun e => match e with
            | .ext x => isDecision calls x
            | _ => false))
      let over := match maxPending xs with
        | some n => queueSize pre + k > n
        | none => false
      fresh && (!first || match why with
        | some .full => over
        | some .shutDown | some .other => true
        | none => !over)
    match e with
    | .ext (.accepted t) => decide t none
    | .ext (.rejected t w) => decide t (some w)
    | _ => true

def G7_int : Option (Spec Event) := some (boolSpec fun evs _ => g7IntDecided evs)

end Reference
