import Toolq.Events

/-!
# Well-formed traces (trusted, human-audited)

STATUS: revision 3, approved and frozen 2026-11-02. (Revision 3 adds clause 4,
for shutdown call ids.)

The gate decides strengthen vs weaken by proving `new → old` on every trace
that satisfies `WF`. Every model must also prove that its own traces satisfy
`WF`, otherwise that result doesn't apply to it.

Keep this weak. Each clause added here is something specs no longer have to
promise, so a strong `WF` can hide a weakening.

`WF` is decidable, so the bounded checker can test a model against it too.
-/

-- Later PRs add constructors, so a `_` case may match nothing in early PRs.
set_option match.ignoreUnusedAlts true

namespace Toolq

/-- Tasks an event submits: `submitCalled` submits its task.
  A `groupSubmitCalled` submits every call of the group.  -- @since 7
-/
def Event.submits : Event → List Nat
  | .ext (.submitCalled t _) => [t]
  | .ext (.groupSubmitCalled _ calls _) => calls  -- @since 7
  | _ => []

/-- The task an event is about, if any. -/
def Event.task? : Event → Option Nat
  | .ext (.submitCalled t _) | .ext (.accepted t) | .ext (.rejected t _) | .ext (.started t)
  | .ext (.callStarted t _) | .ext (.callEnded t _ _) | .ext (.resolved t _)
  | .ext (.cancelCalled t _) => some t
  | .impl (.taken t _) | .impl (.released t _) => some t
  | .impl (.requeued t) => some t  -- @since 4
  | _ => none

def Event.isCreated : Event → Bool
  | .ext (.created _) => true
  | _ => false

def submitted (evs : List Event) : List Nat := evs.flatMap Event.submits

def Event.shutdownCall? : Event → Option Nat
  | .ext (.shutdownCalled s _) => some s
  | _ => none

def Event.shutdownReturn? : Event → Option Nat
  | .ext (.shutdownReturned s) => some s
  | _ => none

/-- 1. Exactly one `created`, and it is the first event.
    2. Each task id is submitted at most once.
       (A group call counts as submitted by its `groupSubmitCalled`.)  -- @since 7
    3. No event mentions a task before (or in the same event as) its submit.
    4. Each shutdown call id is called at most once and returns at most once,
       and only after its call. -/
def WF (evs : List Event) : Prop :=
  (evs.head?.map Event.isCreated = some true ∧ evs.countP Event.isCreated = 1) ∧
  (submitted evs).Nodup ∧
  (∀ i (h : i < evs.length), ∀ t, (evs[i]).task? = some t → t ∈ submitted (evs.take (i + 1))) ∧
  (evs.filterMap Event.shutdownCall?).Nodup ∧
  (evs.filterMap Event.shutdownReturn?).Nodup ∧
  ∀ i (h : i < evs.length), ∀ s, (evs[i]).shutdownReturn? = some s →
    s ∈ (evs.take i).filterMap Event.shutdownCall?

instance (evs : List Event) : Decidable (WF evs) := by
  unfold WF; exact inferInstance

end Toolq
