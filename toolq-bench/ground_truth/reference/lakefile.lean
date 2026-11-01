import Lake
open Lake DSL

-- Held-out reference specs: the ledger G1..G7 as Lean predicates over toolq events.
-- Read only by the eval harness, never by the engine.
package «reference» where

require fvs from "../../../lean"

lean_lib Toolq where
  srcDir := "../../interface"

@[default_target]
lean_lib Reference where
  globs := #[.andSubmodules `Reference]
