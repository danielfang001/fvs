import Toolq.Events

/-!
# Well-formed traces (trusted, human-audited)

STATUS: draft by Claude for audit, revision 2. Not yet approved.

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

/-- Tasks an event submits: `submitCalled`, or every call of a `groupSubmitCalled`. -/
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

/-- 1. Exactly one `created`, and it is the first event.
    2. Each task id is submitted at most once (by `submitCalled` or as a group call).
    3. No event mentions a task before (or in the same event as) its submit. -/
def WF (evs : List Event) : Prop :=
  (evs.head?.map Event.isCreated = some true ∧ evs.countP Event.isCreated = 1) ∧
  (submitted evs).Nodup ∧
  ∀ i (h : i < evs.length), ∀ t, (evs[i]).task? = some t → t ∈ submitted (evs.take (i + 1))

instance (evs : List Event) : Decidable (WF evs) := by
  unfold WF; exact inferInstance

end Toolq
