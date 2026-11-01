import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G2'-int (internal, from PR 6). Ledger text:

Tasks are taken highest priority first; among equal priorities, in the order
they entered the queue. A retried task re-enters behind tasks already waiting
at its priority.

At each `taken s _`: s must beat every other task waiting in the queue at
that moment. A task enters at `accepted` or `requeued` and leaves at
`taken`. Higher priority wins; among equal priorities, the earlier (latest)
entry wins. A batch take emits several `taken` events in order, and each one
is compared with what is still waiting. -/
def g2pIntOrdered (evs : List Event) : Bool :=
  let xs := extEvents evs
  allAt evs fun i e => match e with
    | .impl (.taken s _) =>
      let pre := evs.take i
      match waitingSince pre s with
      | none => true
      | some es => (taskIds pre).all fun w =>
          w == s || match waitingSince pre w with
            | none => true
            | some ew => before xs s es w ew
    | _ => true

def G2p_int : Option (Spec Event) := some (boolSpec fun evs _ => g2pIntOrdered evs)

end Reference
