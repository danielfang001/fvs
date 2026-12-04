import Fvs.Spec

/-!
# Preservation: the new model behaves like the old one

`new.RefinesOn old P` says: every run of `new`, on a config where `P` holds,
emits events that some run of `old` also emits, and is complete exactly when
that run is. For a pool, `P` is "one worker": with one worker the pool must
act like the single-worker queue. For a refactor, `P` is `fun _ => true`.

Any spec `old` satisfies then holds on `new` for those configs, so old proofs
carry over without being redone (`satisfiesOn_of_refinesOn`).

The usual way to prove it is a simulation (`refinesOn_of_sim`): relate each
state of `new` to a state of `old`, and show each step of `new` is matched
by zero or more steps of `old` that emit the same events.
-/

namespace Fvs

/-- A spec that is a property of the events alone, such as a well-formedness
rule: `model.Satisfies (Spec.ofPred Toolq.WF)` says every run is well-formed. -/
def Spec.ofPred {E} (P : List E → Prop) [∀ evs, Decidable (P evs)] : Spec E where
  holds evs _ := P evs
  dec _ _ := inferInstance

namespace Model

variable {X I : Type}

def RefinesOn (new old : Model X I) (P : new.Config → Bool) : Prop :=
  ∀ c, new.valid c = true → P c = true → ∀ steps evs done, new.outcome c steps = some (evs, done) →
    ∃ c' steps', old.valid c' = true ∧ old.outcome c' steps' = some (evs, done)

theorem satisfiesOn_of_refinesOn {new old : Model X I} {P : new.Config → Bool} {S : Spec (Ev X I)}
    (h : new.RefinesOn old P) (ho : old.Satisfies S) :
    ∀ c, new.valid c = true → P c = true → ∀ steps evs done, new.outcome c steps = some (evs, done) → S.holds evs done := by
  intro c hv hP steps evs done hout
  obtain ⟨c', steps', hv', hout'⟩ := h c hv hP steps evs done hout
  exact ho c' hv' steps' evs done hout'

/-- With `P` true everywhere (a refactor), every spec of the old model holds on the new one. -/
theorem satisfies_of_refinesOn {new old : Model X I} {S : Spec (Ev X I)}
    (h : new.RefinesOn old (fun _ => true)) (ho : old.Satisfies S) : new.Satisfies S :=
  fun c hv steps evs done hout => satisfiesOn_of_refinesOn h ho c hv rfl steps evs done hout

theorem execFrom_prefix (M : Model X I) (c : M.Config) :
    ∀ steps s pre evs, M.execFrom c s (pre ++ evs) steps = (M.execFrom c s evs steps).map (fun p => (p.1, pre ++ p.2)) := by
  intro steps
  induction steps with
  | nil => intro s pre evs; simp [execFrom]
  | cons st rest ih =>
    intro s pre evs
    simp only [execFrom]
    split
    · rfl
    · rw [List.append_assoc]; exact ih _ pre _

theorem execFrom_append (M : Model X I) (c : M.Config) :
    ∀ a b s evs, M.execFrom c s evs (a ++ b) = (M.execFrom c s evs a).bind (fun p => M.execFrom c p.1 p.2 b) := by
  intro a
  induction a with
  | nil => intro b s evs; simp [execFrom]
  | cons st rest ih =>
    intro b s evs
    simp only [List.cons_append, execFrom]
    split
    · rfl
    · exact ih b _ _

/-- A run is complete exactly when no step is enabled (by `complete`, the
candidate list doesn't matter). -/
theorem stuck_eq_false_iff (M : Model X I) (c : M.Config) (s : M.State) :
    M.stuck c s = false ↔ ∃ st, (M.step c s st).isSome := by
  unfold stuck enabled
  constructor
  · intro h
    cases hl : (M.candidates c s).filter (fun st => (M.step c s st).isSome) with
    | nil => simp [hl] at h
    | cons st _ =>
      have : st ∈ (M.candidates c s).filter (fun st => (M.step c s st).isSome) := by simp [hl]
      exact ⟨st, (List.mem_filter.mp this).2⟩
  · intro ⟨st, h⟩
    cases hs : M.step c s st with
    | none => simp [hs] at h
    | some s' =>
      have hm : st ∈ (M.candidates c s).filter (fun st => (M.step c s st).isSome) :=
        List.mem_filter.mpr ⟨M.complete c s st s' hs, by simp [hs]⟩
      cases hl : (M.candidates c s).filter (fun st => (M.step c s st).isSome) with
      | nil => simp [hl] at hm
      | cons _ _ => rfl

/-- Two states are complete together when some step is enabled in one exactly
when some step is enabled in the other. -/
theorem stuck_eq (new old : Model X I) (c : new.Config) (s : new.State) (c' : old.Config) (t : old.State)
    (h : (∃ st, (new.step c s st).isSome) ↔ (∃ st, (old.step c' t st).isSome)) :
    new.stuck c s = old.stuck c' t := by
  have h1 := stuck_eq_false_iff new c s
  have h2 := stuck_eq_false_iff old c' t
  cases a : new.stuck c s <;> cases b : old.stuck c' t <;> simp_all

/-- Simulation: `R c s t` relates a state `s` of `new` to a state `t` of `old`.
Each step of `new` is matched by a list of steps of `old` (often one, or none
for a step that emits nothing) that emits the same events. -/
theorem refinesOn_of_sim (new old : Model X I) (P : new.Config → Bool) (cfg : new.Config → old.Config)
    (R : new.Config → new.State → old.State → Prop)
    (hvalid : ∀ c, new.valid c = true → P c = true → old.valid (cfg c) = true)
    (hinit : ∀ c, new.valid c = true → P c = true →
      R c (new.init c) (old.init (cfg c)) ∧ new.initObs c = old.initObs (cfg c))
    (hstep : ∀ c s t st s', new.valid c = true → P c = true → R c s t → new.step c s st = some s' →
      ∃ sts t', old.execFrom (cfg c) t [] sts = some (t', new.obs c s st) ∧ R c s' t')
    (hstuck : ∀ c s t, new.valid c = true → P c = true → R c s t → new.stuck c s = old.stuck (cfg c) t) :
    new.RefinesOn old P := by
  intro c hv hP steps evs done hout
  let c' := cfg c
  have key : ∀ steps s evs t ss, R c s t →
      old.execFrom c' (old.init c') (old.initObs c') ss = some (t, evs) →
      ∀ s2 evs2, new.execFrom c s evs steps = some (s2, evs2) →
      ∃ ss' t2, old.execFrom c' (old.init c') (old.initObs c') ss' = some (t2, evs2) ∧ R c s2 t2 := by
    intro steps
    induction steps with
    | nil =>
      intro s evs t ss hR hold s2 evs2 h
      simp only [execFrom, Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h
      exact ⟨ss, t, hold, hR⟩
    | cons st rest ih =>
      intro s evs t ss hR hold s2 evs2 h
      simp only [execFrom] at h
      split at h
      · contradiction
      · rename_i s' hs
        obtain ⟨sts, t', hsts, hR'⟩ := hstep c s t st s' hv hP hR hs
        have hold' : old.execFrom c' (old.init c') (old.initObs c') (ss ++ sts) = some (t', evs ++ new.obs c s st) := by
          rw [execFrom_append, hold]
          simp only [Option.bind_some]
          have := execFrom_prefix old c' sts t evs []
          simp only [List.append_nil] at this
          rw [this, hsts]
          rfl
        exact ih s' _ t' _ hR' hold' s2 evs2 h
  simp only [outcome, exec, Option.map_eq_some_iff] at hout
  obtain ⟨⟨s2, evs2⟩, hex, heq⟩ := hout
  simp only [Prod.mk.injEq] at heq
  obtain ⟨rfl, rfl⟩ := heq
  obtain ⟨hR0, hobs0⟩ := hinit c hv hP
  obtain ⟨ss', t2, hold, hR2⟩ := key steps (new.init c) (new.initObs c) (old.init c') [] hR0
    (by simp [execFrom, hobs0]; rfl) s2 evs2 hex
  refine ⟨c', ss', hvalid c hv hP, ?_⟩
  simp only [outcome, exec, hold, Option.map_some, hstuck c s2 t2 hv hP hR2]
  rfl

end Model
end Fvs
