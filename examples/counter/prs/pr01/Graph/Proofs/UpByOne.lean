import Graph.Inv.Count

namespace Graph.Proofs.UpByOne
open Fvs Graph.Model Graph.Promises

theorem holds : model.Satisfies UpByOne.spec :=
  Model.satisfies_of_invariant model _ Graph.Inv.Count.inv fun c s evs _ h => by
    obtain ⟨r, rfl, _, _, hu, _⟩ := h
    exact hu

end Graph.Proofs.UpByOne
