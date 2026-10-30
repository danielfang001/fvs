# Sourced by tools/memcap.py before every command: puts Lean (elan) and Rust (rustup) on PATH.
FVS_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]:-${(%):-%x}}")/.." && pwd)"
export FVS_ROOT
export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$PATH"
