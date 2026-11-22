#!/bin/bash
# Plays the counter example through fvs with no AI: the Lean files in prs/
# stand in for what an agent would write. Checks that
#   PR 2 (a config change) reuses every proof,
#   PR 3's model edit breaks only the reset lemma, and the fix merges,
#   PR 3's buggy version is stopped with a kernel-checked breaking run,
#   PR 4's new step names its missing lemma, and the fix merges.
# Usage: examples/counter/run.sh [work dir]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
F=${FVS2:-$root/engine/target-v2/debug/fvs2}
W=${1:-$(mktemp -d)}
rm -rf "$W"; mkdir -p "$W"; cd "$W"
P=$here/prs
fail() { echo "FAILED: $*"; exit 1; }
put() { cp -R "$1/." .fvs/lean/Graph/; }
expect() { grep -qF -- "$1" <<<"$out" || { echo "$out"; fail "expected: $1"; }; }

$F init --interface "$here/interface"

echo "== PR 1: the counter"
$F pr open 1 --ticket "$P/pr01/ticket.md" >/dev/null
put "$P/pr01/Graph"
out=$($F check); echo "$out"
expect "Promises: 2 (2 proved"
expect "Verdict if run now: MERGE"
$F verdict

echo "== PR 2: limits up to 100 (config only)"
$F pr open 2 --ticket "$P/pr02/ticket.md" >/dev/null
put "$P/pr02/Graph"
out=$($F check); echo "$out"
expect "Promises: 2 (2 proved"
grep -q "Broken declarations" <<<"$out" && fail "a config change broke a proof"
$F verdict

echo "== PR 3, buggy version: inc() allows one past the limit"
$F pr open 3 --ticket "$P/pr03-bug/ticket.md" >/dev/null
put "$P/pr03-bug/Graph"
put "$P/pr03/fix/Graph"
out=$($F check); echo "$out"
expect "NeverAbove [old]"
expect "BREAKS on"
out=$($F verdict); echo "$out"
expect "STOP"
expect "kernel-checked"

echo "== PR 3: reset() at 0 does nothing"
$F pr open 3 --ticket "$P/pr03/ticket.md" >/dev/null
put "$P/pr03/Graph"
out=$($F check); echo "$out"
expect "Graph.Inv.Count.reset ("
n=$(grep -c "^  Graph\." <<<"$out" || true)
[ "$n" = 1 ] || fail "expected exactly one broken declaration, got $n"
put "$P/pr03/fix/Graph"
out=$($F check); echo "$out"
expect "Promises: 2 (2 proved"
$F verdict

echo "== PR 4: reset_if_full()"
$F pr open 4 --ticket "$P/pr04/ticket.md" >/dev/null
put "$P/pr04/Graph"
out=$($F check); echo "$out"
expect "missing step lemma Graph.Inv.Count.resetIfFull"
put "$P/pr04/fix/Graph"
out=$($F check); echo "$out"
expect "Promises: 2 (2 proved"
$F verdict

echo "== log"
$F log
$F promises
echo "ALL CHECKS PASSED"
