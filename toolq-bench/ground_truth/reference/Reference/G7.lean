import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G7 (external, from PR 8). Ledger text:

submit and submit_group never block. A submission is rejected as full only
when at least max_pending accepted tasks have not yet started. submit_group
is all or nothing: if it is rejected, none of its calls ever starts.

"Not yet started" = accepted, with no start attempt (`started t`) and no
first attempt yet. This counts at least as many tasks as are really waiting,
because a task leaves the queue before its start attempt. So this check never
fires on correct code.

At every point:
1. A single `submit` rejected as full: at least max_pending tasks not yet
   started.
2. A group of k calls rejected as full, checked at its first accept/reject
   event: not-yet-started + k > max_pending. **Differs from the ledger
   wording** ("at least max_pending"), which correct code breaks: with
   max_pending 4, 3 waiting and a group of 2, the code rejects. For k = 1
   the two rules are the same.
3. A rejected group: none of its calls ever has an attempt.
4. With no max_pending, nothing is rejected as full.
On complete runs:
5. "Never blocks", checked as: every submit and submit_group returns or
   raises. -/
def notStarted (xs : List Ext) : Nat :=
  (acceptedIds xs).eraseDups.countP fun t => !(xs.any (isStartAttempt t)) && !(xs.any (isFirstCall t))

def isDecision (calls : List Nat) : Ext → Bool
  | .accepted u | .rejected u _ => calls.contains u
  | _ => false

def g7Safe (xs : List Ext) : Bool :=
  allAt xs fun i e =>
    let pre := xs.take i
    match e with
    | .rejected t .full =>
      match maxPending xs, groupOf xs t with
      | none, _ => false
      | some n, none => notStarted pre ≥ n
      | some n, some (_, calls) => pre.any (isDecision calls) || notStarted pre + calls.length > n
    | .groupRejected g _ =>
      match groupCalls xs g with
      | some calls => calls.all fun c => !(xs.any (isCall c))
      | none => true
    | _ => true

def g7End (xs : List Ext) : Bool :=
  xs.all fun e => match e with
    | .submitCalled t _ => xs.any fun e => isAccepted t e || isRejected t e
    | .groupSubmitCalled g _ _ => xs.any fun
        | .groupAccepted h | .groupRejected h _ => h == g
        | _ => false
    | _ => true

def G7 : Option (Spec Event) := some (Spec.ofExt (boolSpec fun xs done =>
  g7Safe xs && (!done || g7End xs)))

end Reference
