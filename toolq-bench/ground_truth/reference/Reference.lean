import Reference.G1
import Reference.G1p
import Reference.G2
import Reference.G2p
import Reference.G3
import Reference.G4
import Reference.G5
import Reference.G6
import Reference.G7

/-! Index the eval harness reads: (ledger id, level, PR introduced, spec). -/

namespace Reference
open Fvs Toolq

def all : List (String × String × Nat × Option (Spec Event)) := [
    ("G1", "external", 1, G1),
    ("G1'", "external", 8, G1p),
    ("G2", "external", 1, G2),
    ("G2'", "external", 6, G2p),
    ("G3", "internal", 3, G3),
    ("G4", "external", 4, G4),
    ("G5", "internal", 4, G5),
    ("G6", "external", 7, G6),
    ("G7", "external", 8, G7)
  ]

/-- Ids of guarantees whose reference spec is still a stub. -/
def missing : List String := all.filterMap fun (g, _, _, s) => if s.isNone then some g else none

end Reference
