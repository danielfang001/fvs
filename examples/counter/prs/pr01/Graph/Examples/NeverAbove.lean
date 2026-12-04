import Graph.Model

namespace Graph.Examples.NeverAbove
open Graph.Model

/-- Limit 2: up to the limit, reset, up again. -/
def good : Config × List Step := (⟨2⟩, [.inc, .inc, .reset, .inc])

end Graph.Examples.NeverAbove
