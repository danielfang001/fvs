import Fvs.Spec

/-!
# Bounded checks

Enumerate every run of a small config up to a depth and check a spec at every
point. This is a search tool, run as compiled code: finding nothing is recorded
as "bounded ok (config, depth)", never as a proof. A counterexample it finds is
confirmed separately by the kernel with `Witness.fails`.
-/

namespace Fvs

structure BoundedResult (Step : Type) where
  /-- Steps of the first failing run found, if any. -/
  counterexample : Option (List Step)
  /-- Number of run prefixes checked. -/
  explored : Nat
  deriving Repr

namespace Model

variable {X I : Type} (M : Model X I)

/-- Depth-first search. `rev` holds the steps taken so far, newest first. -/
partial def searchFrom (S : Spec (Ev X I)) (c : M.Config) (fuel : Nat)
    (s : M.State) (evs : List (Ev X I)) (rev : List M.Step) (explored : Nat) :
    Option (List M.Step) × Nat :=
  let en := M.enabled c s
  if !decide (S.holds evs en.isEmpty) then (some rev.reverse, explored + 1)
  else if fuel = 0 then (none, explored + 1)
  else
    en.foldl (init := (none, explored + 1)) fun (found, n) st =>
      match found with
      | some _ => (found, n)
      | none =>
        match M.step c s st with
        | none => (none, n)
        | some s' => searchFrom S c (fuel - 1) s' (evs ++ M.obs c s st) (st :: rev) n

/-- Like `searchFrom`, but stops after `budget` run prefixes. -/
partial def searchWithin (S : Spec (Ev X I)) (c : M.Config) (fuel budget : Nat)
    (s : M.State) (evs : List (Ev X I)) (rev : List M.Step) (explored : Nat) :
    Option (List M.Step) × Nat :=
  if explored ≥ budget then (none, explored) else
  let en := M.enabled c s
  if !decide (S.holds evs en.isEmpty) then (some rev.reverse, explored + 1)
  else if fuel = 0 then (none, explored + 1)
  else
    en.foldl (init := (none, explored + 1)) fun (found, n) st =>
      match found with
      | some _ => (found, n)
      | none =>
        match M.step c s st with
        | none => (none, n)
        | some s' => searchWithin S c (fuel - 1) budget s' (evs ++ M.obs c s st) (st :: rev) n

/-- A bounded check with a budget. `complete` is false when the budget ran out
before every run up to `depth` was checked. -/
structure BudgetResult (Step : Type) where
  counterexample : Option (List Step)
  explored : Nat
  complete : Bool
  deriving Repr

def boundedWithin (S : Spec (Ev X I)) (c : M.Config) (depth budget : Nat) : BudgetResult M.Step :=
  let (cex, n) := M.searchWithin S c depth budget (M.init c) (M.initObs c) [] 0
  { counterexample := cex, explored := n, complete := cex.isSome || n < budget }

def bounded (S : Spec (Ev X I)) (c : M.Config) (depth : Nat) : BoundedResult M.Step :=
  let (cex, n) := M.searchFrom S c depth (M.init c) (M.initObs c) [] 0
  { counterexample := cex, explored := n }

end Model
end Fvs
