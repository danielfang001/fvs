import Toolq.Events

/-!
# Well-formed traces (trusted, human-audited)

STATUS: draft by Claude for audit. Not yet approved.

The gate decides strengthen vs weaken by proving `new → old` on every trace
that satisfies `WF`. Every model must also prove that its own traces satisfy
`WF`, otherwise that result doesn't apply to it.

Keep this weak. Each clause added here is something specs no longer have to
promise, so a strong `WF` can hide a weakening.
-/

-- Later PRs add constructors, so a `_` case may match nothing in early PRs.
set_option match.ignoreUnusedAlts true

namespace Toolq

/-- The task an event is about, if any. -/
def Ext.task? : Ext → Option Nat
  | .submitCalled t _ | .accepted t | .rejected t _ | .started t
  | .callStarted t _ | .callEnded t _ _ | .resolved t _ | .cancelCalled t _ => some t
  | _ => none

def Event.task? : Event → Option Nat
  | .ext e => e.task?
  | .impl (.taken t _) | .impl (.released t _) => some t
  | .impl _ => none

def isSubmit (t : Nat) : Event → Bool
  | .ext (.submitCalled u _) => u == t
  | _ => false

/-- 1. Each task id is submitted at most once.
    2. No event mentions a task before its submit. -/
def WF (evs : List Event) : Prop :=
  (∀ t, (evs.filter (isSubmit t)).length ≤ 1) ∧
  ∀ i (h : i < evs.length), ∀ t, (evs[i]).task? = some t →
    ∃ j, ∃ _ : j ≤ i, isSubmit t (evs[j]'(by omega)) = true

end Toolq
