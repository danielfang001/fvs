import Lake
open Lake DSL

-- Hand-written PR 1 model of toolq, used to test the Lean conventions. Not engine output.
package «toolq-v1» where

require fvs from "../../lean"

lean_lib Toolq where
  srcDir := "../../toolq-bench/interface"

@[default_target]
lean_lib Example
