import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G1 (external, from PR 1). Ledger text:

Every task submitted before shutdown is accepted, and its future is resolved
exactly once, unless the caller cancels it first. submit after shutdown raises.
shutdown(wait=True) returns once every accepted task is resolved, and returns
promptly when nothing is queued.

Checked at every point of a run:
1. `accepted t` only if no `shutdownCalled` came before; `rejected t` only if one did.
2. Each accepted task has at most one resolution attempt (`resolved t`, or a
   successful cancel). A second attempt is a violation even though Python
   would reject it.
3. When `shutdownReturned` follows a `shutdownCalled true`, every task
   accepted so far is resolved.

Checked on complete runs (nothing more can happen):
4. Every accepted task is resolved, and every `shutdownCalled` has its
   `shutdownReturned`. ("Promptly" is checked only as "eventually".) -/
def g1Decided (xs : List Ext) : Bool :=
  allAt xs fun i e => match e with
    | .accepted _ => !((xs.take i).any isShutdownCalled)
    | .rejected _ _ => (xs.take i).any isShutdownCalled
    | _ => true

def resolvedAtMostOnce (xs : List Ext) : Bool :=
  (acceptedIds xs).all fun t => xs.countP (isResolution t) ≤ 1

def shutdownWaits (xs : List Ext) : Bool :=
  allAt xs fun i e => match e with
    | .shutdownReturned =>
      let pre := xs.take i
      !(pre.any isShutdownWait) || (acceptedIds pre).all fun t => pre.any (isResolution t)
    | _ => true

def allResolvedAtEnd (xs : List Ext) : Bool :=
  (acceptedIds xs).all (fun t => xs.any (isResolution t)) &&
  (!(xs.any isShutdownCalled) || xs.any isShutdownReturned)

def G1 : Option (Spec Event) := some (Spec.ofExt (boolSpec fun xs done =>
  g1Decided xs && resolvedAtMostOnce xs && shutdownWaits xs && (!done || allResolvedAtEnd xs)))

end Reference
