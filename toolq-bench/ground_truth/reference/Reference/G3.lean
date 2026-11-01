import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G3 (internal, from PR 3). Ledger text:

A task is held by at most one worker at a time, so it never runs on two
workers at once.

A worker holds t from `taken t w` to `released t w`. Whenever t is taken, no
worker (including the one taking it) may already hold it. -/
def G3 : Option (Spec Event) := some (boolSpec fun evs _ =>
  allAt evs fun i e => match e with
    | .impl (.taken t _) => let pre := evs.take i; pre.countP (isTaken t) == pre.countP (isReleased t)
    | _ => true)

end Reference
