import Graph.Inv.Count

namespace Graph.Proofs.NeverAbove
open Fvs Graph.Model Graph.Promises

theorem holds : model.Satisfies NeverAbove.spec :=
  Model.satisfies_of_invariant model _ Graph.Inv.Count.inv fun c s evs _ h => by
    obtain ⟨r, rfl, _, hw, _⟩ := h
    exact hw

end Graph.Proofs.NeverAbove
