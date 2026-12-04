import Fvs.Model
/-! # Counter events -/

namespace Counter

/-- What a caller sees. -/
inductive Ext where
  /-- The counter was made with this limit. -/
  | created (limit : Nat)
  /-- `inc()` returned this new value. -/
  | incremented (n : Nat)
  /-- `reset()` returned. -/
  | reset
  deriving DecidableEq, Repr

/-- Nothing internal yet. -/
inductive Impl where
  | none
  deriving DecidableEq, Repr

abbrev Event := Fvs.Ev Ext Impl

end Counter
