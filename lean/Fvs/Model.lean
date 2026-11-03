/-!
# Models

A model is a closed system: the code under test **and** its callers. Every
action is a labeled step, and every step is executable, so any model can be
bounded-checked.

Events come in two tiers:
- `ext`: what a caller can see (a submit returning, a future resolving).
  External specs may only look at these.
- `impl`: implementation events (a worker taking a task). Internal specs use
  these.

What each step emits is decided by the model's `obs` function, and what the
start of a run emits by `initObs`. Both are trusted: a person audits them
whenever they are added or changed, because a wrong `obs` can make any spec
hold.
-/

namespace Fvs

inductive Ev (X I : Type) where
  | ext (e : X)
  | impl (e : I)
  deriving DecidableEq, Repr

structure Model (X I : Type) where
  Config : Type
  State : Type
  Step : Type
  /-- Configs the model is meant for (e.g. at least one worker). -/
  valid : Config → Bool
  init : Config → State
  /-- Events emitted when the run starts (e.g. the queue being created). -/
  initObs : Config → List (Ev X I)
  /-- `none` means the step is not enabled in this state. -/
  step : Config → State → Step → Option State
  /-- Every step that might be enabled. The bounded checker tries only these,
  because `Step` usually has infinitely many values (`cancel 0`, `cancel 1`, ...). -/
  candidates : Config → State → List Step
  /-- `candidates` misses no step that `step` accepts, in any state. Without
  this, the bounded checker could pass while skipping runs a proof must cover:
  a model whose `cancel 0` acts on task 1 passes every bounded check if
  `candidates` only offers `cancel 1` and `cancel 2`. -/
  complete : ∀ c s st s', step c s st = some s' → st ∈ candidates c s
  /-- Events emitted when `st` is taken in state `s`. -/
  obs : Config → State → Step → List (Ev X I)

namespace Model

variable {X I : Type} (M : Model X I)

def enabled (c : M.Config) (s : M.State) : List M.Step :=
  (M.candidates c s).filter fun st => (M.step c s st).isSome

/-- No step can be taken: the run is complete. -/
def stuck (c : M.Config) (s : M.State) : Bool :=
  (M.enabled c s).isEmpty

/-- Run `steps` from `s`, appending emitted events to `evs`. `none` if some
step is not enabled. -/
def execFrom (c : M.Config) : M.State → List (Ev X I) → List M.Step → Option (M.State × List (Ev X I))
  | s, evs, [] => some (s, evs)
  | s, evs, st :: rest =>
    match M.step c s st with
    | none => none
    | some s' => execFrom c s' (evs ++ M.obs c s st) rest

def exec (c : M.Config) (steps : List M.Step) : Option (M.State × List (Ev X I)) :=
  M.execFrom c (M.init c) (M.initObs c) steps

/-- The events of a run, and whether the run is complete. -/
def outcome (c : M.Config) (steps : List M.Step) : Option (List (Ev X I) × Bool) :=
  (M.exec c steps).map fun (s, evs) => (evs, M.stuck c s)

end Model
end Fvs
