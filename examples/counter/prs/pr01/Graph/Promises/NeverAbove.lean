import Fvs.Spec
import Counter.WF

namespace Graph.Promises.NeverAbove
open Counter

/-- Every `incremented n` in `evs` has `n ≤ L`. -/
def within (L : Nat) : List Event → Bool
  | [] => true
  | .ext (.incremented n) :: r => decide (n ≤ L) && within L r
  | _ :: r => within L r

/-- The counter never reports a value above the limit it was created with. -/
def spec : Fvs.Spec Event where
  holds evs _ := (match evs with
    | .ext (.created L) :: r => within L r
    | _ => true) = true
  dec _ _ := inferInstance

/-- Forbidden: made with limit 1, then reports 2. -/
def bad : List Event × Bool :=
  ([.ext (.created 1), .ext (.incremented 1), .ext (.incremented 2)], false)

end Graph.Promises.NeverAbove
