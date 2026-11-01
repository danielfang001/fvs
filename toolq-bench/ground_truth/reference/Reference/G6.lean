import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G6 (external, from PR 7). Ledger text:

A group's future resolves with each call's result exactly once, in call
order. If any call fails after its retries, the group fails with that call's
error. An empty group resolves to [].

At every point:
1. A group future has at most one resolution attempt
   (`groupResolved` or `groupFailed`).
2. `groupResolved g results`: the tasks in `results` are exactly g's calls,
   in call order, and each (t, n) has `resolved t (value n)` before it.
3. `groupFailed g t`: t is a call of g, and t's future already failed (an
   error, or a successful cancel).
On complete runs:
4. Every accepted group has a resolution. Together with 2 and 3: an empty
   group resolves to `[]`; a group whose calls all succeed resolves; a group
   with a failed call fails.

Which failed call a group reports isn't checked against the first failure,
because two workers can fail calls at nearly the same time. -/
def isGroupResolution (g : Nat) : Ext → Bool
  | .groupResolved h _ | .groupFailed h _ => h == g
  | _ => false

def g6Safe (xs : List Ext) : Bool :=
  allAt xs fun i e =>
    let pre := xs.take i
    match e with
    | .groupResolved g results =>
      !(pre.any (isGroupResolution g)) && match groupCalls xs g with
        | none => false
        | some calls => results.map (·.1) == calls && results.all fun (t, n) => pre.any (· == .resolved t (.value n))
    | .groupFailed g t =>
      !(pre.any (isGroupResolution g)) && match groupCalls xs g with
        | none => false
        | some calls => calls.contains t && pre.any (isFailure t)
    | _ => true

def g6End (xs : List Ext) : Bool :=
  xs.all fun e => match e with
    | .groupAccepted g => xs.any (isGroupResolution g)
    | _ => true

def G6 : Option (Spec Event) := some (Spec.ofExt (boolSpec fun xs done =>
  g6Safe xs && (!done || g6End xs)))

end Reference
