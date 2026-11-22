import Fvs.Spec

/-!
# Invariants, one lemma per step

An invariant is a predicate on (config, state, events so far) that holds at
the start and is kept by every step. Proving "kept by every step" as one lemma
means a case split over every step inside one proof: change any step and the
whole lemma breaks, and with it every promise built on it.

So each step gets its own lemma, stated with `Keeps`:

```
theorem take (w : Nat) : Fvs.Keeps model P (.take w) := ...
theorem cancel (t : Nat) : Fvs.Keeps model P (.cancel t) := ...
```

and `fvs_steps Ns` (in `Fvs.Steps`) proves `∀ st, Keeps model P st` by `cases st` and applying
`Ns.<constructor name>` to each case. A PR that changes `take` breaks only
`take`; a PR that adds a step gets "unknown constant Ns.newStep", which names
exactly the missing lemma.

An invariant that needs another to be kept (`B` is kept only where `A` holds)
uses `KeepsUnder` and `Invariant.and`.
-/

namespace Fvs

variable {X I : Type}

/-- `P` holds at the start of every run on a valid config. -/
def Starts (M : Model X I) (P : M.Config → M.State → List (Ev X I) → Prop) : Prop :=
  ∀ c, M.valid c = true → P c (M.init c) (M.initObs c)

/-- Step `st` keeps `P`: from any state where `P` holds and `st` is enabled. -/
def Keeps (M : Model X I) (P : M.Config → M.State → List (Ev X I) → Prop) (st : M.Step) : Prop :=
  ∀ c s evs s', M.valid c = true → P c s evs → M.step c s st = some s' →
    P c s' (evs ++ M.obs c s st)

/-- Step `st` keeps `P` wherever `A` also holds. -/
def KeepsUnder (M : Model X I) (A P : M.Config → M.State → List (Ev X I) → Prop) (st : M.Step) : Prop :=
  ∀ c s evs s', M.valid c = true → A c s evs → P c s evs → M.step c s st = some s' →
    P c s' (evs ++ M.obs c s st)

/-- A predicate that holds on every reachable (state, events) pair. -/
structure Invariant (M : Model X I) where
  P : M.Config → M.State → List (Ev X I) → Prop
  init : Starts M P
  step : ∀ st, Keeps M P st

/-- Extend invariant `A` with `P`, where `P` is kept wherever `A` holds. -/
def Invariant.and {M : Model X I} (A : Invariant M) (P : M.Config → M.State → List (Ev X I) → Prop)
    (init : Starts M P) (step : ∀ st, KeepsUnder M A.P P st) : Invariant M where
  P c s evs := A.P c s evs ∧ P c s evs
  init c hc := ⟨A.init c hc, init c hc⟩
  step st c s evs s' hc h hs := ⟨A.step st c s evs s' hc h.1 hs, step st c s evs s' hc h.1 h.2 hs⟩

/-- A promise follows from an invariant that implies it in every reachable state. -/
theorem Model.satisfies_of_invariant (M : Model X I) (S : Spec (Ev X I)) (inv : Invariant M)
    (h : ∀ c s evs, M.valid c = true → inv.P c s evs → S.holds evs (M.stuck c s)) :
    M.Satisfies S :=
  M.satisfies_of_inv S inv.P inv.init (fun c s evs st s' hc hP hs => inv.step st c s evs s' hc hP hs) h

end Fvs
