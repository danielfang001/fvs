import Fvs.Steps
import Graph.Model
import Graph.Promises.NeverAbove
import Graph.Promises.UpByOne

/-! # Invariant: the count matches what the counter has reported -/

namespace Graph.Inv.Count
open Fvs Counter Graph.Model Graph.Promises

/-- The value the last `incremented` reported; 0 after a reset or at the start. -/
def last : Nat → List Event → Nat
  | p, [] => p
  | _, .ext (.incremented n) :: r => last n r
  | _, .ext .reset :: r => last 0 r
  | p, _ :: r => last p r

theorem within_append (L : Nat) (a b : List Event) :
    NeverAbove.within L (a ++ b) = (NeverAbove.within L a && NeverAbove.within L b) := by
  induction a with
  | nil => simp [NeverAbove.within]
  | cons e r ih =>
    rcases e with (_ | _ | _) | _ <;> simp [NeverAbove.within, ih, Bool.and_assoc]

theorem upFrom_append (a b : List Event) : ∀ p,
    UpByOne.upFrom p (a ++ b) = (UpByOne.upFrom p a && UpByOne.upFrom (last p a) b) := by
  induction a with
  | nil => intro p; simp [UpByOne.upFrom, last]
  | cons e r ih =>
    intro p; rcases e with (_ | _ | _) | _ <;> simp [UpByOne.upFrom, last, ih, Bool.and_assoc]

theorem last_append (a b : List Event) : ∀ p, last p (a ++ b) = last (last p a) b := by
  induction a with
  | nil => intro p; rfl
  | cons e r ih => intro p; rcases e with (_ | _ | _) | _ <;> simp [last, ih]

/-- After `created limit`, the count is at most the limit, every report was
within the limit and one up from the last, and the last report is the count. -/
def P (c : Config) (s : State) (evs : List Event) : Prop :=
  ∃ r, evs = .ext (.created c.limit) :: r ∧ s.count ≤ c.limit ∧
    NeverAbove.within c.limit r = true ∧ UpByOne.upFrom 0 r = true ∧ last 0 r = s.count

theorem initial : Starts model P := by
  intro c _
  exact ⟨[], rfl, Nat.zero_le _, rfl, rfl, rfl⟩

theorem inc : Keeps model P Step.inc := by
  rintro c s evs s' _ ⟨r, rfl, hle, hw, hu, hl⟩ hs
  simp only [model, step] at hs
  split at hs
  · cases hs
    refine ⟨r ++ [.ext (.incremented (s.count + 1))], ?_, ?_, ?_, ?_, ?_⟩
    · simp [model, obs]
    · simp only; omega
    · simp [within_append, hw, NeverAbove.within]; omega
    · simp [upFrom_append, hu, hl, UpByOne.upFrom]
    · simp [last_append, last]
  · cases hs

theorem reset : Keeps model P Step.reset := by
  rintro c s evs s' _ ⟨r, rfl, hle, hw, hu, hl⟩ hs
  simp only [model, step] at hs
  split at hs
  · cases hs
  · cases hs
    refine ⟨r ++ [.ext .reset], ?_, ?_, ?_, ?_, ?_⟩
    · simp [model, obs]
    · simp
    · simp [within_append, hw, NeverAbove.within]
    · simp [upFrom_append, hu, UpByOne.upFrom]
    · simp [last_append, last]

theorem resetIfFull : Keeps model P Step.resetIfFull := by
  rintro c s evs s' _ ⟨r, rfl, hle, hw, hu, hl⟩ hs
  simp only [model, step] at hs
  split at hs
  · cases hs
    refine ⟨r ++ [.ext .reset], ?_, ?_, ?_, ?_, ?_⟩
    · simp [model, obs]
    · simp
    · simp [within_append, hw, NeverAbove.within]
    · simp [upFrom_append, hu, UpByOne.upFrom]
    · simp [last_append, last]
  · cases hs

def inv : Invariant model where
  P := P
  init := initial
  step := by fvs_steps Graph.Inv.Count

end Graph.Inv.Count
