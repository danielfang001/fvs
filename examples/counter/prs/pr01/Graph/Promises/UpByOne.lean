import Fvs.Spec
import Counter.WF

namespace Graph.Promises.UpByOne
open Counter

/-- Each reported value is one more than the one before; a reset goes back to 0. -/
def upFrom : Nat → List Event → Bool
  | _, [] => true
  | p, .ext (.incremented n) :: r => decide (n = p + 1) && upFrom n r
  | _, .ext .reset :: r => upFrom 0 r
  | p, _ :: r => upFrom p r

/-- `inc()` always returns one more than the last value it returned, or 1
after a reset or at the start. -/
def spec : Fvs.Spec Event where
  holds evs _ := upFrom 0 evs = true
  dec _ _ := inferInstance

/-- Forbidden: 1 then 3. -/
def bad : List Event × Bool :=
  ([.ext (.created 3), .ext (.incremented 1), .ext (.incremented 3)], false)

end Graph.Promises.UpByOne
