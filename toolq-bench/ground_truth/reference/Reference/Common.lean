import Fvs.Spec
import Toolq.WF

/-!
# Helpers for the reference specs (held out)

Everything here reads an event list. `xs` is always the caller-visible part
(`Fvs.extEvents evs`). Positions are indexes into whichever list is named.

A missing setting means 1 worker, batch size 1, no `max_pending`.
A missing option means 0 retries, priority 0.
-/

set_option match.ignoreUnusedAlts true

namespace Reference
open Toolq Fvs

/-- A spec from a computed check (decidable for free). -/
def boolSpec {E} (f : List E → Bool → Bool) : Spec E where
  holds evs done := f evs done = true
  dec _ _ := inferInstance

/-! ## Settings and options -/

def settings (xs : List Ext) : List Setting :=
  match xs.head? with
  | some (.created ss) => ss
  | _ => []

def workers (xs : List Ext) : Nat :=
  ((settings xs).findSome? fun | .workers n => some n | _ => none).getD 1

def batchSize (xs : List Ext) : Nat :=
  ((settings xs).findSome? fun | .batchSize b => some b | _ => none).getD 1

def maxPending (xs : List Ext) : Option Nat :=
  ((settings xs).findSome? fun | .maxPending n => some n | _ => none).getD none

/-- Options a task was submitted with: its own `submitCalled`, or its group's. -/
def optsOf (xs : List Ext) (t : Nat) : List Opt :=
  (xs.findSome? fun
    | .submitCalled u o => if u = t then some o else none
    | .groupSubmitCalled _ calls o => if t ∈ calls then some o else none
    | _ => none).getD []

def retriesOf (xs : List Ext) (t : Nat) : Nat :=
  ((optsOf xs t).findSome? fun | .retries k => some k | _ => none).getD 0

def priorityOf (xs : List Ext) (t : Nat) : Int :=
  ((optsOf xs t).findSome? fun | .priority p => some p | _ => none).getD 0

/-! ## Event tests -/

def isAccepted (t : Nat) : Ext → Bool | .accepted u => u = t | _ => false
def isRejected (t : Nat) : Ext → Bool | .rejected u _ => u = t | _ => false
def isShutdownCalled : Ext → Bool | .shutdownCalled _ _ => true | _ => false
/-- Shutdown call s, made with `wait=True`. -/
def isShutdownWait (s : Nat) : Ext → Bool | .shutdownCalled u w => u = s && w | _ => false
def isShutdownReturned (s : Nat) : Ext → Bool | .shutdownReturned u => u = s | _ => false
def shutdownIds (xs : List Ext) : List Nat := xs.filterMap fun | .shutdownCalled s _ => some s | _ => none
def isStartAttempt (t : Nat) : Ext → Bool | .started u => u = t | _ => false
/-- The task's first attempt: `callStarted t 1`. -/
def isFirstCall (t : Nat) : Ext → Bool | .callStarted u n => u = t && n = 1 | _ => false
def isCall (t : Nat) : Ext → Bool | .callStarted u _ => u = t | _ => false

/-- An attempt to resolve t's future: `resolved t _`, or a cancel that succeeded. -/
def isResolution (t : Nat) : Ext → Bool
  | .resolved u _ => u = t
  | .cancelCalled u ok => u = t && ok
  | _ => false

def isFailure (t : Nat) : Ext → Bool
  | .resolved u (.error _) => u = t
  | .cancelCalled u ok => u = t && ok
  | _ => false

def acceptedIds (xs : List Ext) : List Nat := xs.filterMap fun | .accepted t => some t | _ => none

/-- Position of t's `accepted` event in `xs`, if any. -/
def acceptedAt (xs : List Ext) (t : Nat) : Option Nat := xs.findIdx? (isAccepted t)

/-! ## The queue, from implementation events

A task enters the queue at `accepted t` or `requeued t` and leaves at
`taken t _`. -/

def enters (t : Nat) : Event → Bool
  | .ext (.accepted u) | .impl (.requeued u) => u = t
  | _ => false

def isTaken (t : Nat) : Event → Bool | .impl (.taken u _) => u = t | _ => false
def isReleased (t : Nat) : Event → Bool | .impl (.released u _) => u = t | _ => false

/-- Position in `evs` of t's latest entry into the queue, if it is waiting
there now (entered and not taken since). -/
def waitingSince (evs : List Event) (t : Nat) : Option Nat :=
  let entries := (List.range evs.length).filter fun i => (evs[i]?.map (enters t)).getD false
  match entries.getLast? with
  | none => none
  | some e => if ((evs.drop (e + 1)).any (isTaken t)) then none else some e

/-- Every task id submitted (to bound quantifiers). -/
def taskIds (evs : List Event) : List Nat := (submitted evs).eraseDups

/-- Number of tasks waiting in the queue at the end of `evs`. -/
def queueSize (evs : List Event) : Nat :=
  (taskIds evs).countP fun t => (waitingSince evs t).isSome

/-- The group a task is a call of: (group id, its calls). -/
def groupOf (xs : List Ext) (t : Nat) : Option (Nat × List Nat) :=
  xs.findSome? fun | .groupSubmitCalled g calls _ => if t ∈ calls then some (g, calls) else none | _ => none

def groupCalls (xs : List Ext) (g : Nat) : Option (List Nat) :=
  xs.findSome? fun | .groupSubmitCalled h calls _ => if h = g then some calls else none | _ => none

/-- `∀ i < xs.length, f i (xs[i])`, as a Bool. -/
def allAt {α} (xs : List α) (f : Nat → α → Bool) : Bool :=
  (List.range xs.length).all fun i => (xs[i]?.map (f i)).getD true

/-- `a` should leave the queue before `b`: higher priority, or the same
priority and an earlier entry. -/
def before (xs : List Ext) (a ea b eb : Nat) : Bool :=
  priorityOf xs a > priorityOf xs b || (priorityOf xs a = priorityOf xs b && ea < eb)

end Reference
