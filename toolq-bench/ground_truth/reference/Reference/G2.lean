import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G2 (external, from PR 1). Ledger text:

With one worker, tasks make their first attempt in the order they were accepted.

When the run's settings say 1 worker (or don't mention workers): whenever a
task b makes its first attempt (`callStarted b 1`), every task accepted before
b has already made its first attempt or been cancelled. Order is the order of
`accepted` events, not task ids. -/
def g2Ordered (xs : List Ext) : Bool :=
  allAt xs fun i e => match e with
    | .callStarted b 1 =>
      let pre := xs.take i
      match acceptedAt xs b with
      | none => true
      | some ab => (acceptedIds (xs.take ab)).all fun a =>
          pre.any (isFirstCall a) || pre.any (fun e => e == .cancelCalled a true)
    | _ => true

def G2 : Option (Spec Event) := some (Spec.ofExt (boolSpec fun xs _ =>
  workers xs != 1 || g2Ordered xs))

end Reference
