import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G2-int (internal, from PR 1). Ledger text:

Tasks are taken from the queue in the order they were accepted.

Whenever a task b is taken for the first time, every task accepted before b
has already been taken. A cancelled task still counts: it stays in the queue
until a worker takes it. -/
def g2IntOrdered (evs : List Event) : Bool :=
  allAt evs fun i e => match e with
    | .impl (.taken b _) =>
      let pre := evs.take i
      if pre.any (isTaken b) then true
      else
        let acc := (List.range i).filter fun j => (evs[j]?.map fun e => e matches .ext (.accepted _)).getD false
        match acc.find? (fun j => evs[j]? == some (.ext (.accepted b))) with
        | none => true
        | some ab => (acc.filter (· < ab)).all fun j =>
            match evs[j]? with
            | some (.ext (.accepted a)) => pre.any (isTaken a)
            | _ => true
    | _ => true

def G2_int : Option (Spec Event) := some (boolSpec fun evs _ => g2IntOrdered evs)

end Reference
