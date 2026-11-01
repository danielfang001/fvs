import Reference.Common

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- G5 (internal, from PR 4). Ledger text:

A task is attempted at most retries + 1 times.

Counts `callStarted t _` events, which are the model's own count of calls
of the function, not any counter in the code. -/
def G5 : Option (Spec Event) := some (Spec.ofExt (boolSpec fun xs _ =>
  (acceptedIds xs).eraseDups.all fun t => xs.countP (isCall t) ≤ retriesOf xs t + 1))

end Reference
