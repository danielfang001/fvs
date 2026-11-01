import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G2' (external, from PR 6). Ledger text:

With one worker and batch_size 1, whenever the worker becomes free, the next
task to start an attempt is the highest-priority task waiting; among equal
priorities, the one that entered the queue earliest. A retried task re-enters
behind tasks already waiting at its priority.

Applies when the settings say 1 worker and batch size 1 (missing = 1).

From caller-visible events only:
- The worker becomes free at: `created`; a `resolved`; an attempt ending in
  an `Exception` that will be retried; a start attempt on a cancelled future.
- A task enters the queue at `accepted`, and enters again at an attempt
  ending in an `Exception` that will be retried.
- At each attempt start (`callStarted s _`), look at the latest point f where
  the worker became free. Every task w that was waiting at f must not beat s:
  higher priority wins, and among equal priorities the earlier entry wins.

"Waiting at f" means: entered before f, no attempt or start attempt since,
and not cancelled before s starts. Two cases are left out because the
caller-visible events can't order them:
- the task put back at f itself, since the requeue happens after f;
- tasks that enter after f.
So a retry that jumps ahead of tasks already waiting is caught, but a race
between a retry and a submit at the same moment is not. -/
def isFreeAt (xs : List Ext) (i : Nat) : Bool :=
  match xs[i]? with
  | some (.created _) | some (.resolved _ _) => true
  | some (.callEnded t n .exc) => n ≤ retriesOf xs t
  | some (.started t) => (xs.take i).any (· == .cancelCalled t true)
  | _ => false

/-- Latest entry of t into the queue at a position below `upto`. -/
def entryBefore (xs : List Ext) (t upto : Nat) : Option Nat :=
  ((List.range upto).filter fun j => match (xs[j]? : Option Ext) with
    | some (.accepted u) => u == t
    | some (.callEnded u n .exc) => u == t && n ≤ retriesOf xs t
    | _ => false).getLast?

def g2pOrdered (xs : List Ext) : Bool :=
  allAt xs fun i e => match e with
    | .callStarted s _ =>
      match ((List.range i).filter (isFreeAt xs)).getLast?, entryBefore xs s i with
      | some f, some es =>
        (acceptedIds xs).eraseDups.all fun w =>
          w == s ||
          match entryBefore xs w (f + 1) with
          | none => true
          | some ew =>
            let leftSince := ((xs.drop (ew + 1)).take (f - ew)).any fun e => isCall w e || isStartAttempt w e
            ew == f || leftSince || (xs.take i).any (· == .cancelCalled w true) || before xs s es w ew
      | _, _ => true
    | _ => true

def G2p : Option (Spec Event) := some (Spec.ofExt (boolSpec fun xs _ =>
  workers xs != 1 || batchSize xs != 1 || g2pOrdered xs))

end Reference
