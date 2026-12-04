import Fvs.Model

/-!
# Specs

A spec is a decidable predicate on a run's event list and whether the run is
complete. All three spec kinds fit this one shape:

| kind | how to write it |
|---|---|
| invariant | ignore `complete`; every prefix of a run is also a run, so it is checked at every point |
| trace | a property of the whole event list so far |
| terminal | `complete = true → ...`: what must be true once nothing more can happen |

An external spec looks only at `ext` events (`Spec.ofExt`). Because specs never
mention a model's state, the same locked spec can be re-proved on every model
version, and two specs can be compared without any model (`Implies`).
-/

namespace Fvs

structure Spec (E : Type) where
  holds : List E → Bool → Prop
  dec : ∀ evs complete, Decidable (holds evs complete)

instance {E} (S : Spec E) (evs : List E) (c : Bool) : Decidable (S.holds evs c) := S.dec evs c

def extEvents {X I} (evs : List (Ev X I)) : List X :=
  evs.filterMap fun | .ext e => some e | .impl _ => none

/-- Lift a spec about caller-visible events to a spec about full traces. -/
def Spec.ofExt {X I} (S : Spec X) : Spec (Ev X I) where
  holds evs c := S.holds (extEvents evs) c
  dec evs c := S.dec (extEvents evs) c

def Model.Satisfies {X I} (M : Model X I) (S : Spec (Ev X I)) : Prop :=
  ∀ c, M.valid c = true → ∀ steps evs done, M.outcome c steps = some (evs, done) → S.holds evs done

/-- `new` implies `old` on every trace allowed by the well-formedness predicate
`wf`. This is the gate's test for strengthen vs weaken. It quantifies over
traces, not over one model: on the current model alone, two specs that both
hold would imply each other trivially. -/
def Implies {E} (wf : List E → Prop) (new old : Spec E) : Prop :=
  ∀ evs c, wf evs → new.holds evs c → old.holds evs c

/-- A well-formed trace where `new` holds and `old` doesn't: `new` is not
stronger than `old`, so replacing `old` with it is a weakening. With a
decidable `wf`, `by decide` checks the three facts. -/
theorem Implies.refutes {E} (wf : List E → Prop) [∀ evs, Decidable (wf evs)] (new old : Spec E)
    (evs : List E) (c : Bool) (h : (decide (wf evs) && decide (new.holds evs c) && !decide (old.holds evs c)) = true) :
    ¬ Implies wf new old := by
  intro hi
  simp only [Bool.and_eq_true, Bool.not_eq_true', decide_eq_true_eq, decide_eq_false_iff_not] at h
  exact h.2 (hi evs c h.1.1 h.1.2)

/-! ## Proof rule for specs

To prove `M.Satisfies S`, give a predicate `P` over (state, events so far)
that holds at the start, is kept by every step, and implies the spec. -/

theorem Model.execFrom_inv {X I} (M : Model X I) (c : M.Config)
    (P : M.State → List (Ev X I) → Prop)
    (hstep : ∀ s evs st s', P s evs → M.step c s st = some s' → P s' (evs ++ M.obs c s st)) :
    ∀ steps s evs t evs', P s evs → M.execFrom c s evs steps = some (t, evs') → P t evs' := by
  intro steps
  induction steps with
  | nil =>
    intro s evs t evs' hP h
    simp [Model.execFrom] at h
    obtain ⟨rfl, rfl⟩ := h
    exact hP
  | cons st rest ih =>
    intro s evs t evs' hP h
    simp only [Model.execFrom] at h
    split at h
    · contradiction
    · rename_i s' hs
      exact ih s' _ t evs' (hstep s evs st s' hP hs) h

theorem Model.satisfies_of_inv {X I} (M : Model X I) (S : Spec (Ev X I))
    (P : M.Config → M.State → List (Ev X I) → Prop)
    (hinit : ∀ c, M.valid c = true → P c (M.init c) (M.initObs c))
    (hstep : ∀ c s evs st s', M.valid c = true → P c s evs → M.step c s st = some s' →
      P c s' (evs ++ M.obs c s st))
    (hspec : ∀ c s evs, M.valid c = true → P c s evs → S.holds evs (M.stuck c s)) :
    M.Satisfies S := by
  intro c hc steps evs done h
  simp only [Model.outcome, Model.exec, Option.map_eq_some_iff] at h
  obtain ⟨⟨t, evs'⟩, hex, heq⟩ := h
  simp only [Prod.mk.injEq] at heq
  obtain ⟨rfl, rfl⟩ := heq
  exact hspec c t evs' hc
    (M.execFrom_inv c (P c) (fun s evs st s' hP hs => hstep c s evs st s' hc hP hs)
      steps _ _ t evs' (hinit c hc) hex)

/-! ## Counterexamples

A concrete run that breaks a spec. `Witness.fails` is computed by the kernel
with `decide`, so a counterexample needs no trust in the bounded checker. -/

def Witness.fails {X I} (M : Model X I) (S : Spec (Ev X I)) (c : M.Config) (steps : List M.Step) : Bool :=
  M.valid c && match M.outcome c steps with
    | some (evs, done) => !decide (S.holds evs done)
    | none => false

theorem Witness.refutes {X I} (M : Model X I) (S : Spec (Ev X I)) (c : M.Config) (steps : List M.Step)
    (h : Witness.fails M S c steps = true) : ¬ M.Satisfies S := by
  intro hsat
  simp only [Witness.fails, Bool.and_eq_true] at h
  obtain ⟨hc, h⟩ := h
  split at h
  · rename_i evs done ho
    have := hsat c hc steps evs done ho
    simp_all
  · contradiction

end Fvs
