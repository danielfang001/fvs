import Reference.G1
import Reference.G1p
import Reference.G2
import Reference.G2_int
import Reference.G2p
import Reference.G2p_int
import Reference.G3
import Reference.G4
import Reference.G5
import Reference.G6
import Reference.G7
import Reference.G7_int

/-!
# Hand-made traces for the reference specs

`ok S trace done` is true when the spec holds. `done = true` means the run is
complete (nothing more can happen). Each `#guard` runs when the file is built.
-/

namespace Reference.Tests
open Toolq Fvs Reference

def ok (S : Option (Spec Event)) (evs : List Event) (done : Bool := false) : Bool :=
  match S with
  | some s => @decide (s.holds evs done) (s.dec evs done)
  | none => false

def X (xs : List Ext) : List Event := xs.map .ext

/-- One task, run to the end and resolved. -/
def oneTask : List Ext :=
  [.created [], .submitCalled 1 [], .accepted 1, .started 1, .callStarted 1 1, .callEnded 1 1 .ok,
   .resolved 1 (.value 1), .shutdownCalled 1 true, .shutdownReturned 1]

/-! ## G1 -/
#guard ok G1 (X oneTask) true
-- resolved twice (Python would raise on the second; still a violation)
#guard !ok G1 (X (oneTask.take 7 ++ [.resolved 1 (.value 1)]))
-- accepted after shutdown
#guard !ok G1 (X [.created [], .shutdownCalled 1 true, .submitCalled 1 [], .accepted 1])
#guard ok G1 (X [.created [], .shutdownCalled 1 true, .submitCalled 1 [], .rejected 1 .shutDown, .shutdownReturned 1]) true
-- shutdown(wait=True) returned before the task was resolved
#guard !ok G1 (X [.created [], .submitCalled 1 [], .accepted 1, .shutdownCalled 1 true, .shutdownReturned 1])
-- an unresolved task is fine mid-run, but not when the run is complete
#guard ok G1 (X [.created [], .submitCalled 1 [], .accepted 1]) false
#guard !ok G1 (X [.created [], .submitCalled 1 [], .accepted 1]) true
-- a successful cancel is the resolution; a worker resolving it again is a violation
#guard ok G1 (X [.created [], .submitCalled 1 [], .accepted 1, .cancelCalled 1 true, .shutdownCalled 1 true, .shutdownReturned 1]) true
#guard !ok G1 (X [.created [], .submitCalled 1 [], .accepted 1, .cancelCalled 1 true, .resolved 1 (.value 1)])
-- shutdown that never returns, on a complete run
#guard !ok G1 (X [.created [], .shutdownCalled 1 true]) true

/-! ## G1' -/
#guard ok G1p (X oneTask) true
-- submit after shutdown raises
#guard !ok G1p (X [.created [], .shutdownCalled 1 true, .submitCalled 1 [], .accepted 1])
#guard ok G1p (X [.created [], .shutdownCalled 1 true, .submitCalled 1 [], .rejected 1 .shutDown, .shutdownReturned 1]) true
#guard ok G1p (X [.created [.maxPending (some 1)], .submitCalled 1 [], .rejected 1 .full])
#guard !ok G1p (X [.created [], .submitCalled 1 [], .rejected 1 .shutDown])             -- not shut down
#guard !ok G1p (X [.created [], .submitCalled 1 [], .accepted 1, .rejected 1 .full])     -- a retry rejected

/-! ## G2 (one worker; order of acceptance) -/
def twoAccepted : List Ext := [.created [], .submitCalled 1 [], .submitCalled 2 [], .accepted 2, .accepted 1]
-- 2 was accepted first, so 2 must start first (acceptance order, not id order)
#guard ok G2 (X (twoAccepted ++ [.started 2, .callStarted 2 1]))
#guard !ok G2 (X (twoAccepted ++ [.started 1, .callStarted 1 1]))
-- skipping a cancelled task is fine
#guard ok G2 (X (twoAccepted ++ [.cancelCalled 2 true, .started 1, .callStarted 1 1]))
-- with two workers G2 says nothing
#guard ok G2 (X ([.created [.workers 2]] ++ twoAccepted.drop 1 ++ [.started 1, .callStarted 1 1]))

/-! ## G2-int -/
#guard ok G2_int (X twoAccepted ++ [.impl (.taken 2 0), .impl (.taken 1 1)])
#guard !ok G2_int (X twoAccepted ++ [.impl (.taken 1 0)])
-- a cancelled task is still taken in order
#guard !ok G2_int (X (twoAccepted ++ [.cancelCalled 2 true]) ++ [.impl (.taken 1 0)])

/-! ## G2' (one worker, batch size 1, priorities) -/
def prioSetup : List Ext :=
  [.created [.workers 1, .batchSize 1], .submitCalled 1 [.retries 1, .priority 0], .accepted 1,
   .started 1, .callStarted 1 1,
   .submitCalled 2 [.retries 0, .priority 0], .accepted 2,
   .submitCalled 3 [.retries 0, .priority 5], .accepted 3]
-- task 1 finishes; 3 (priority 5) must go before 2 (priority 0)
#guard ok G2p (X (prioSetup ++ [.callEnded 1 1 .ok, .resolved 1 (.value 1), .started 3, .callStarted 3 1]))
#guard !ok G2p (X (prioSetup ++ [.callEnded 1 1 .ok, .resolved 1 (.value 1), .started 2, .callStarted 2 1]))
-- task 1 fails and will be retried: it goes behind 3 and also behind 2 (same priority, already waiting)
#guard !ok G2p (X (prioSetup ++ [.callEnded 1 1 .exc, .callStarted 1 2]))
-- batch size 4: G2' says nothing
#guard ok G2p (X ([.created [.workers 1, .batchSize 4]] ++ prioSetup.drop 1 ++
  [.callEnded 1 1 .ok, .resolved 1 (.value 1), .started 2, .callStarted 2 1]))

/-! ## G2'-int -/
def prioQueue : List Event :=
  X [.created [.workers 2, .batchSize 1], .submitCalled 1 [.priority 0], .accepted 1,
     .submitCalled 2 [.priority 5], .accepted 2]
#guard ok G2p_int (prioQueue ++ [.impl (.taken 2 0), .impl (.taken 1 1)])
#guard !ok G2p_int (prioQueue ++ [.impl (.taken 1 0)])
-- a requeued task re-enters behind a task of its priority that is already waiting
def requeueCase : List Event :=
  X [.created [], .submitCalled 1 [.retries 1, .priority 0], .accepted 1] ++ [.impl (.taken 1 0)] ++
  X [.submitCalled 2 [.priority 0], .accepted 2] ++ [.impl (.requeued 1)]
#guard ok G2p_int (requeueCase ++ [.impl (.taken 2 0)])
#guard !ok G2p_int (requeueCase ++ [.impl (.taken 1 0)])

/-! ## G3 -/
def oneIn : List Event := X [.created [.workers 2], .submitCalled 1 [], .accepted 1]
#guard ok G3 (oneIn ++ [.impl (.taken 1 0), .impl (.released 1 0), .impl (.taken 1 1)])
#guard !ok G3 (oneIn ++ [.impl (.taken 1 0), .impl (.taken 1 1)])

/-! ## G4 (retries = 1) -/
def retried : List Ext :=
  [.created [], .submitCalled 1 [.retries 1], .accepted 1, .started 1, .callStarted 1 1, .callEnded 1 1 .exc]
#guard ok G4 (X (retried ++ [.callStarted 1 2, .callEnded 1 2 .exc, .resolved 1 (.error 2)])) true
#guard !ok G4 (X (retried ++ [.resolved 1 (.error 1)]))                                        -- gave up early
#guard !ok G4 (X (retried ++ [.callStarted 1 2, .callEnded 1 2 .exc, .callStarted 1 3]))      -- past the limit
#guard !ok G4 (X retried) true                                                                -- the retry never came
#guard !ok G4 (X [.created [], .submitCalled 1 [.retries 1], .accepted 1, .started 1, .callStarted 1 1,
                  .callEnded 1 1 .ok, .callStarted 1 2])                                       -- retried after success
#guard ok G4 (X [.created [], .submitCalled 1 [.retries 1], .accepted 1, .started 1, .callStarted 1 1,
                 .callEnded 1 1 .baseExc, .resolved 1 (.error 1)]) true                        -- BaseException: no retry

/-! ## G5 -/
#guard ok G5 (X (retried ++ [.callStarted 1 2]))
#guard !ok G5 (X (retried ++ [.callStarted 1 2, .callEnded 1 2 .exc, .callStarted 1 3]))

/-! ## G6 -/
def group : List Ext :=
  [.created [], .groupSubmitCalled 1 [1, 2] [], .accepted 1, .accepted 2, .groupAccepted 1,
   .callStarted 1 1, .callStarted 2 1, .callEnded 2 1 .ok, .resolved 2 (.value 1), .callEnded 1 1 .ok, .resolved 1 (.value 1)]
#guard ok G6 (X (group ++ [.groupResolved 1 [(1, 1), (2, 1)]])) true
#guard !ok G6 (X (group ++ [.groupResolved 1 [(2, 1), (1, 1)]]))       -- completion order, not call order
#guard !ok G6 (X (group ++ [.groupResolved 1 [(1, 1), (2, 1)], .groupResolved 1 [(1, 1), (2, 1)]]))
#guard !ok G6 (X (group ++ [.groupFailed 1 1]))                         -- call 1 didn't fail
-- each result needs the call's future resolved with that value, not just the call returning
#guard !ok G6 (X ((group.take 8) ++ [.callEnded 1 1 .ok, .groupResolved 1 [(1, 1), (2, 1)]]))
#guard !ok G6 (X group) true                                            -- never resolved
#guard ok G6 (X [.created [], .groupSubmitCalled 1 [] [], .groupResolved 1 [], .groupAccepted 1]) true
#guard !ok G6 (X [.created [], .groupSubmitCalled 1 [] [], .groupAccepted 1]) true

/-! ## G7 (max_pending = 1) -/
def full1 : List Ext := [.created [.maxPending (some 1)], .submitCalled 1 [], .accepted 1]
#guard ok G7 (X (full1 ++ [.submitCalled 2 [], .rejected 2 .full])) true
-- task 1 already started, so nothing is waiting: rejecting 2 is wrong
#guard !ok G7 (X (full1 ++ [.started 1, .callStarted 1 1, .submitCalled 2 [], .rejected 2 .full]))
#guard !ok G7 (X [.created [.maxPending none], .submitCalled 1 [], .rejected 1 .full])
-- a group rejected after some calls got in (partial acceptance), then one starts
#guard !ok G7 (X [.created [.maxPending (some 1)], .groupSubmitCalled 1 [1, 2] [], .accepted 1, .rejected 2 .full,
                  .groupRejected 1 .full, .started 1, .callStarted 1 1])
#guard !ok G7 (X [.created [], .submitCalled 1 []]) true                 -- submit never returned
-- a group of k: rejected only when not-yet-started + k > max_pending
def waiting (n : Nat) : List Ext := (List.range n).flatMap fun i => [.submitCalled (i + 1) [], .accepted (i + 1)]
#guard ok G7 (X ([.created [.maxPending (some 4)]] ++ waiting 3 ++
  [.groupSubmitCalled 1 [4, 5] [], .rejected 4 .full, .rejected 5 .full, .groupRejected 1 .full]))   -- 3 + 2 > 4
#guard !ok G7 (X ([.created [.maxPending (some 4)]] ++ waiting 2 ++
  [.groupSubmitCalled 1 [3, 4] [], .rejected 3 .full, .rejected 4 .full, .groupRejected 1 .full]))   -- 2 + 2 = 4

/-! ## G7-int (max_pending = 1) -/
def q1 : List Event := X full1
#guard ok G7_int (q1 ++ X [.submitCalled 2 [], .rejected 2 .full])
#guard !ok G7_int (q1 ++ [.impl (.taken 1 0)] ++ X [.submitCalled 2 [], .rejected 2 .full])   -- queue was empty
#guard ok G7_int (q1 ++ [.impl (.taken 1 0)] ++ X [.submitCalled 2 [], .accepted 2])
#guard !ok G7_int (q1 ++ X [.submitCalled 2 [], .accepted 2])                                  -- over the limit
-- a retry may go over the limit
#guard ok G7_int (q1 ++ [.impl (.taken 1 0)] ++ X [.submitCalled 2 [], .accepted 2] ++ [.impl (.requeued 1)])
-- a group of 2 never fits under max_pending 1
#guard ok G7_int (X [.created [.maxPending (some 1)], .groupSubmitCalled 1 [1, 2] [], .rejected 1 .full, .rejected 2 .full])
#guard !ok G7_int (X [.created [.maxPending (some 1)], .groupSubmitCalled 1 [1, 2] [], .accepted 1, .rejected 2 .full])

/-! ## Revision 3 (2026-11-02): one block per change. See ../CHANGELOG.md. -/

/-! ### Gap 3: shutdown call ids -/
-- The M2 false alarm, on correct code: call 1 (wait=False) returns at once while
-- call 2 (wait=True) is still waiting for task 1. This must pass G1 and G1'.
def twoShutdowns : List Ext :=
  [.created [], .submitCalled 1 [], .accepted 1, .shutdownCalled 1 false, .shutdownCalled 2 true, .shutdownReturned 1]
#guard ok G1 (X twoShutdowns)
#guard ok G1p (X twoShutdowns)
-- ...and the run finishes: the task resolves, then call 2 returns.
#guard ok G1 (X (twoShutdowns ++ [.started 1, .callStarted 1 1, .callEnded 1 1 .ok, .resolved 1 (.value 1),
                                 .shutdownReturned 2])) true
-- The waiting call itself returning before task 1 resolves is still a violation.
#guard !ok G1 (X (twoShutdowns ++ [.shutdownReturned 2]))
#guard !ok G1p (X (twoShutdowns ++ [.shutdownReturned 2]))
-- On a complete run every call must return, not just one of them.
#guard !ok G1 (X [.created [], .shutdownCalled 1 true, .shutdownCalled 2 false, .shutdownReturned 2]) true
-- WF: ids called once, returned at most once, and only after the call.
#guard decide (WF (X [.created [], .shutdownCalled 2 true, .shutdownCalled 1 false, .shutdownReturned 1, .shutdownReturned 2]))
#guard !decide (WF (X [.created [], .shutdownCalled 1 true, .shutdownCalled 1 false]))
#guard !decide (WF (X [.created [], .shutdownReturned 1, .shutdownCalled 1 true]))
#guard !decide (WF (X [.created [], .shutdownCalled 1 true, .shutdownReturned 1, .shutdownReturned 1]))

/-! ### Gap 2: `Why.other` (m06-3, relabelled G1) -/
-- m06-3: two tasks with equal priority; the second `submit` raises TypeError from
-- heappush. No shutdown came before, so G1 (in force at PR 6) is violated.
def m063 : List Ext :=
  [.created [.workers 1, .batchSize 1], .submitCalled 1 [.retries 0, .priority 0], .accepted 1,
   .submitCalled 2 [.retries 0, .priority 0], .rejected 2 .other]
#guard !ok G1 (X m063)
-- G1 allows only RuntimeError after shutdown, so `other` fails even then.
#guard !ok G1 (X [.created [], .shutdownCalled 1 true, .submitCalled 1 [], .rejected 1 .other])
#guard !ok G1p (X m063)
#guard !ok G1p (X [.created [], .shutdownCalled 1 true, .submitCalled 1 [], .rejected 1 .other])
-- G7-int checks QueueFull only; an `other` refusal is not its concern.
#guard ok G7_int (X [.created [.maxPending (some 1)], .submitCalled 1 [], .rejected 1 .other])
-- m06-3 never starts a task out of order, so G2' holds on the same trace.
#guard ok G2p (X m063)

/-! ### Gap 1: `taken` is the task a worker will run (m03-1) -/
-- m03-1: both workers peek task 1, sleep, and both get it from `take`, though only
-- worker 0 removes it. Both emit `taken`, so G3 sees two holders.
#guard !ok G3 (oneIn ++ [.impl (.taken 1 0), .ext (.started 1), .impl (.taken 1 1), .ext (.started 1)])
-- Correct code: worker 1 gets the task only after worker 0 released it.
#guard ok G3 (oneIn ++ [.impl (.taken 1 0), .ext (.started 1), .ext (.callStarted 1 1), .ext (.callEnded 1 1 .ok),
                        .ext (.resolved 1 (.value 1)), .impl (.released 1 0)])

end Reference.Tests
