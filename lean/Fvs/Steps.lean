import Lean
import Fvs.Inv

/-!
# `fvs_steps`

Kept apart from `Fvs.Inv` because it imports Lean's meta library, which costs
memory in every file that imports it. Invariant files import this module.
-/

namespace Fvs

/-- `fvs_steps Ns`: prove `∀ st, Keeps M P st` (or `KeepsUnder`) from one lemma
per constructor of the step type, named `Ns.<constructor>`. -/
syntax (name := fvsSteps) "fvs_steps " ident : tactic

open Lean Elab Tactic Meta in
@[tactic fvsSteps] def evalFvsSteps : Tactic := fun stx => do
  let ns := stx[1].getId
  evalTactic (← `(tactic| intro st))
  evalTactic (← `(tactic| cases st))
  for g in ← getUnsolvedGoals do
    let tag := (← g.getTag).eraseMacroScopes
    let ctor := tag.componentsRev.headD .anonymous
    let lemma := ns ++ ctor
    unless (← getEnv).contains lemma do
      throwError "missing step lemma {lemma} (one lemma per step: add it, or fix its name)"
    setGoals [g]
    evalTactic (← `(tactic| focus (apply $(mkIdent lemma); done)))
  setGoals []


end Fvs
