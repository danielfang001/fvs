import Fvs
import Counter.Events

/-! # Model of counter.py at PR 4 -/

namespace Graph.Model
open Fvs Counter

structure Config where
  limit : Nat
  deriving DecidableEq, Repr

structure State where
  count : Nat := 0
  deriving DecidableEq, Repr

inductive Step where
  /-- `inc()`: counter.py 8-11 -/
  | inc
  /-- `reset()`: counter.py 13-16 -/
  | reset
  /-- `reset_if_full()`: counter.py 18-20 -/
  | resetIfFull
  deriving DecidableEq, Repr

def valid (c : Config) : Bool := c.limit ≤ 100

def step (c : Config) (s : State) : Step → Option State
  | .inc => if s.count < c.limit then some { s with count := s.count + 1 } else none
  | .reset => if s.count = 0 then none else some { s with count := 0 }
  | .resetIfFull => if s.count = c.limit then some { s with count := 0 } else none

def obs (_ : Config) (s : State) : Step → List Event
  | .inc => [.ext (.incremented (s.count + 1))]
  | .reset => [.ext .reset]
  | .resetIfFull => [.ext .reset]

def model : Fvs.Model Ext Impl where
  Config := Config
  State := State
  Step := Step
  valid := valid
  init _ := {}
  initObs c := [.ext (.created c.limit)]
  step := step
  candidates _ _ := [.inc, .reset, .resetIfFull]
  complete := by intro c s st s' _; cases st <;> simp
  obs := obs

/-- Small cases for bounded checks: (config, depth). -/
def checks : List (Config × Nat) := [(⟨2⟩, 6), (⟨3⟩, 8)]

end Graph.Model
