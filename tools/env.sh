# Source this file to use the project-local Lean toolchain:  source tools/env.sh

FVS_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]:-${(%):-%x}}")/.." && pwd)"
export FVS_ROOT
export FVS_TC="$FVS_ROOT/.toolchain"
export ELAN_HOME="$FVS_TC/elan"
export PATH="$ELAN_HOME/bin:$PATH"
