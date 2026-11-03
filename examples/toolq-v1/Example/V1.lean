import Fvs
import Toolq.WF

/-!
# toolq at PR 1, by hand

Source: `toolq/queue.py` at tag `pr-01`. One worker; callers submit up to
`maxSubmits` tasks, may cancel each one once, and call `shutdown(wait=True)`.

Steps and the code they cover (one caller thread):
- `submit`: `ToolQueue.submit` creating the `Task` (assigns the id)
- `enqueue`: `ToolQueue.submit`, the `with self._cond:` block
- `take`: `ToolQueue._next`, the `with self._cond:` block, when a task is waiting
- `exit`: `ToolQueue._next` returning `None`, then `_run` returning
- `begin`: `_execute`, `set_running_or_notify_cancel` (atomic inside `Future`)
- `finish r`: `_execute`, the call returns or raises, then `set_result` / `set_exception`
- `cancel t`: the caller's `future.cancel()`
- `shutdown`, `shutdownReturn`: `ToolQueue.shutdown`, before and after `join`

Assumptions relied on: a `with` block on a lock is one atomic step;
`Future.cancel` and `set_running_or_notify_cancel` are atomic.
-/

namespace Example.V1
open Toolq Fvs

structure Config where
  maxSubmits : Nat
  cancels : Bool
  deriving Repr

inductive Fut where
  | pending | running | done | cancelled
  deriving DecidableEq, Repr

inductive Wk where
  | idle | holding (t : Nat) | running (t : Nat) | exited
  deriving DecidableEq, Repr

inductive Shut where
  | none | waiting | returned
  deriving DecidableEq, Repr

structure State where
  next : Nat                 -- id the next submit gets
  pending : List Nat
  closed : Bool
  worker : Wk
  futs : List (Nat × Fut)
  cancelTried : List Nat
  inSubmit : Option Nat      -- the caller is inside submit with this task, before the lock
  shut : Shut
  deriving Repr

inductive Step where
  | submit | enqueue | take | exit | begin | finish (r : Ret)
  | cancel (t : Nat) | shutdown | shutdownReturn
  deriving DecidableEq, Repr

def fut (s : State) (t : Nat) : Option Fut := (s.futs.find? (·.1 == t)).map (·.2)

def setFut (s : State) (t : Nat) (f : Fut) : State :=
  { s with futs := s.futs.map fun p => if p.1 == t then (t, f) else p }

def init (_ : Config) : State :=
  { next := 1, pending := [], closed := false, worker := .idle, futs := [], cancelTried := [], inSubmit := none, shut := .none }

def step (c : Config) (s : State) : Step → Option State
  | .submit =>
    if s.next > c.maxSubmits || s.inSubmit.isSome || s.shut == .waiting then none
    else some { s with next := s.next + 1, inSubmit := some s.next }
  | .enqueue =>
    match s.inSubmit with
    | none => none
    | some t =>
      if s.closed then some { s with inSubmit := none }
      else some { s with inSubmit := none, pending := s.pending ++ [t], futs := s.futs ++ [(t, .pending)] }
  | .take =>
    match s.worker, s.pending with
    | .idle, t :: rest => some { s with worker := .holding t, pending := rest }
    | _, _ => none
  | .exit =>
    if s.worker == .idle && s.pending.isEmpty && s.closed then some { s with worker := .exited } else none
  | .begin =>
    match s.worker with
    | .holding t =>
      if fut s t == some .cancelled then some { s with worker := .idle }
      else some { setFut s t .running with worker := .running t }
    | _ => none
  | .finish _ =>
    match s.worker with
    | .running t => some { setFut s t .done with worker := .idle }
    | _ => none
  | .cancel t =>
    if t < s.next && c.cancels && s.inSubmit.isNone && s.shut != .waiting && !(s.cancelTried.contains t) && (fut s t).isSome then
      let s' := { s with cancelTried := s.cancelTried ++ [t] }
      if fut s t == some .pending then some (setFut s' t .cancelled) else some s'
    else none
  | .shutdown =>
    if s.shut == .none && s.inSubmit.isNone then some { s with closed := true, shut := .waiting } else none
  | .shutdownReturn =>
    if s.shut == .waiting && s.worker == .exited then some { s with shut := .returned } else none

def candidates (_ : Config) (s : State) : List Step :=
  [.submit, .enqueue, .take, .exit, .begin, .finish .ok, .finish .exc, .finish .baseExc, .shutdown, .shutdownReturn]
    ++ (List.range s.next).map Step.cancel

/-- `candidates` lists every step `step` accepts. -/
theorem step_complete (c : Config) (s : State) (st : Step) (s' : State)
    (h : step c s st = some s') : st ∈ candidates c s := by
  cases st with
  | cancel t =>
    simp only [step] at h
    split at h
    · simp only [candidates, List.mem_append, List.mem_map, List.mem_range]
      exact Or.inr ⟨t, by simp_all, rfl⟩
    · contradiction
  | finish r => cases r <;> simp [candidates]
  | _ => simp [candidates]

def obs (_ : Config) (s : State) : Step → List Event
  | .submit => [.ext (.submitCalled s.next [])]
  | .enqueue => match s.inSubmit with
    | some t => [.ext (if s.closed then .rejected t .shutDown else .accepted t)]
    | none => []
  | .take => match s.worker, s.pending with
    | .idle, t :: _ => [.impl (.taken t 0)]
    | _, _ => []
  | .exit => []
  | .begin => match s.worker with
    | .holding t => if fut s t == some .cancelled then [.ext (.started t), .impl (.released t 0)]
                    else [.ext (.started t), .ext (.callStarted t 1)]
    | _ => []
  | .finish r => match s.worker with
    | .running t =>
      [.ext (.callEnded t 1 r), .ext (.resolved t (if r == .ok then .value 1 else .error 1)), .impl (.released t 0)]
    | _ => []
  | .cancel t => [.ext (.cancelCalled t (fut s t == some .pending))]
  | .shutdown => [.ext (.shutdownCalled 1 true)]  -- one shutdown call, id 1
  | .shutdownReturn => [.ext (.shutdownReturned 1)]

def model : Model Ext Impl where
  Config := Config
  State := State
  Step := Step
  valid _ := true
  init := init
  initObs _ := [.ext (.created [])]
  step := step
  candidates := candidates
  complete := step_complete
  obs := obs

/-! ## Specs (examples of each kind) -/

def isShutdownCalled : Ext → Bool | .shutdownCalled _ _ => true | _ => false
def isShutdownReturned : Ext → Bool | .shutdownReturned _ => true | _ => false
def resolvedId : Ext → Option Nat | .resolved t _ => some t | _ => none
def startedId : Ext → Option Nat | .started t => some t | _ => none
def acceptedId : Ext → Option Nat | .accepted t => some t | _ => none
def cancelledId : Ext → Option Nat | .cancelCalled t true => some t | _ => none

/-- Trace: `shutdown` never returns more often than it was called. -/
def shutdownReturnsOnce : Spec Ext where
  holds evs _ := evs.countP isShutdownReturned ≤ evs.countP isShutdownCalled
  dec _ _ := inferInstance

/-- Trace: a future is resolved at most once. -/
def resolvedOnce : Spec Ext where
  holds evs _ := (evs.filterMap resolvedId).Nodup
  dec _ _ := inferInstance

/-- Trace: futures start in submission order. -/
def startsInOrder : Spec Ext where
  holds evs _ := (evs.filterMap startedId).Pairwise (· < ·)
  dec _ _ := inferInstance

/-- Terminal: once nothing more can happen, every accepted task was resolved or cancelled. -/
def allResolved : Spec Ext where
  holds evs done := done = true →
    ∀ t ∈ evs.filterMap acceptedId, t ∈ evs.filterMap resolvedId ∨ t ∈ evs.filterMap cancelledId
  dec _ _ := inferInstance

/-! ## A proof -/

def shutPending (s : State) : Nat := if s.shut = .waiting then 1 else 0

theorem shutdownReturnsOnce_holds : model.Satisfies shutdownReturnsOnce.ofExt := by
  apply Model.satisfies_of_inv (P := fun _ s evs =>
    (extEvents evs).countP isShutdownReturned + shutPending s = (extEvents evs).countP isShutdownCalled)
  · intro c _; rfl
  · intro c s evs st s' _ hP hs
    simp only [extEvents, List.filterMap_append, List.countP_append] at hP ⊢
    cases st <;> simp only [model, step] at hs <;> simp only [model, obs]
    all_goals (repeat' split at hs) <;> (try contradiction) <;> (try (injection hs with hs; subst hs))
    all_goals (repeat' split) <;> simp_all [shutPending, isShutdownCalled, isShutdownReturned, setFut] <;> omega
  · intro c s evs _ hP
    simp only [Spec.ofExt, shutdownReturnsOnce]
    omega

/-! ## A broken copy: take the newest task instead of the oldest -/

def stepLifo (c : Config) (s : State) : Step → Option State
  | .take => match s.worker, s.pending.reverse with
    | .idle, t :: rest => some { s with worker := .holding t, pending := rest.reverse }
    | _, _ => none
  | st => step c s st

def obsLifo (c : Config) (s : State) : Step → List Event
  | .take => match s.worker, s.pending.reverse with
    | .idle, t :: _ => [.impl (.taken t 0)]
    | _, _ => []
  | st => obs c s st

def lifo : Model Ext Impl :=
  { model with
    step := stepLifo, obs := obsLifo
    complete := fun c s st s' h => by
      cases st with
      | take => show Step.take ∈ candidates c s; simp [candidates]
      | _ => exact step_complete c s _ s' h }

/-- The counterexample found by the bounded check, confirmed by the kernel. -/
theorem lifo_breaks_order : ¬ lifo.Satisfies startsInOrder.ofExt :=
  Witness.refutes lifo _ ({ maxSubmits := 2, cancels := false } : Config)
    [.submit, .enqueue, .submit, .enqueue, .take, .begin, .finish .ok, .take, .begin] (by decide)

end Example.V1
