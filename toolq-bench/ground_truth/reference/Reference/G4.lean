import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G4 (external, from PR 4). Ledger text:

A call that raises an Exception is attempted again until it succeeds or has
been attempted retries + 1 times; then its future holds the last exception.

With k = the task's `retries` (missing = 0). At every point:
1. Attempt m ≥ 2 starts only after attempt m - 1 ended in an `Exception`, and
   only if m ≤ k + 1. (No retry after success or after a `BaseException`, and
   no attempt past the limit.)
2. `resolved t (error m)` only after attempt m ended in an `Exception` with
   m = k + 1 (the last allowed), or in a `BaseException` (never retried).
On complete runs:
3. An attempt n ending in an `Exception` is followed by attempt n + 1 if
   n ≤ k, and otherwise by `resolved t (error n)`. -/
def g4Safe (xs : List Ext) : Bool :=
  allAt xs fun i e => match e with
    | .callStarted t m =>
      m ≤ 1 || ((xs.take i).any (· == .callEnded t (m - 1) .exc) && m - 1 ≤ retriesOf xs t)
    | .resolved t (.error m) =>
      (xs.take i).any fun e =>
        (e == .callEnded t m .exc && m == retriesOf xs t + 1) || e == .callEnded t m .baseExc
    | _ => true

def g4End (xs : List Ext) : Bool :=
  allAt xs fun i e => match e with
    | .callEnded t n .exc =>
      let post := xs.drop (i + 1)
      if n ≤ retriesOf xs t then post.any (· == .callStarted t (n + 1))
      else post.any (· == .resolved t (.error n))
    | _ => true

def G4 : Option (Spec Event) := some (Spec.ofExt (boolSpec fun xs done =>
  g4Safe xs && (!done || g4End xs)))

end Reference
