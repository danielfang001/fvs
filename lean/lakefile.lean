import Lake
open Lake DSL

-- Shared library for every system's models and specs. No system-specific code here.
package «fvs» where

@[default_target]
lean_lib Fvs
