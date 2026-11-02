# Answer key changelog (HELD OUT)

Changes to the frozen answer key: the vocabulary (`interface/Toolq/Events.lean`),
`WF`, the ledger, the reference specs and mutant labels. Each needs approval, a
new freeze tag and an entry here.

## reference-frozen-v2 (2026-11-02): vocabulary revision 3

All three gaps were found by checking the mutants against the frozen files
(gaps 1 and 2) or by bounded-checking the reference specs on the engine's PR 1
model of correct code (gap 3). Details: `../mutant_assumptions.md`.

**Gap 1: `taken` could miss m03-1.** `taken t w` was emitted where worker w
*removes* t. In m03-1 two workers peek the same task and both run it, but only
one removes it, so only one emitted `taken` and G3 (one holder at a time) never
saw two holders.
- `Events.lean`: `taken t w` is now emitted by the step in which w's take gets t
  as the task it will run. In correct code that is still the region that removes t.
- Test: m03-1's trace (two `taken 1`) violates G3.

**Gap 2: no event for `submit` raising something else (m06-3).** In m06-3,
equal priorities make `heappush` compare `Task` objects and the second `submit`
raises `TypeError`. No `Why` fitted, so a faithful model had nothing to emit.
- `Events.lean`: new `Why.other`, with no `@since` (any version could do this).
- G1 clause 1: a rejection is allowed only as `rejected t shutDown` after a
  shutdown. G1' clause 1': `rejected t other` is never allowed. G7-int ignores
  `other` (it checks QueueFull only).
- **m06-3 relabelled G2 to G1** in `../prs/pr06.yaml`. It never starts a task out
  of order, so it doesn't violate G2'; it violates G1. `check_bench.py` passes
  with the new label: a G1 oracle test fails on m06-3.
- Miss labelling (engine, `fvs-eval/src/reference.rs`): `model_lost_bug` only
  if *every* reference spec in force holds on the mutant model. m01-3 and m04-2
  also break G1 besides their labelled guarantee.
- Tests: the m06-3 trace violates G1 and G1', holds for G2' and G7-int.

**Gap 3: shutdown returns couldn't be paired with their calls.**
`shutdownReturned` didn't say which call returned. With one
`shutdown(wait=False)` and one `shutdown(wait=True)` overlapping, the first
returning at once looked like the waiting call returning early. G1 failed on
correct code (the engine's PR 1 model, M2 run `full-1`).
- `Events.lean`: `shutdownCalled s wait` and `shutdownReturned s`, with s = 1,
  2, ... in the order the model's threads call `shutdown`.
- `WF` clause 4: each s is called at most once, returns at most once, and only
  after its call.
- G1 and G1': clause 3 checks a return only against its own call
  (`shutdownReturned s` after `shutdownCalled s true`); clause 4 requires every
  call to return on complete runs.
- Tests: the M2 two-shutdown trace now passes G1 and G1'; the waiting call
  returning early still fails; WF accepts ids out of order and rejects a
  repeated call, a return before its call, and a double return.

**Also fixed (not asked for): a leak in `WF.lean`.** Two comment lines
mentioned group calls without `@since 7`, so the PR 1 to 6 copies the engine
sees revealed that `submit_group` would exist. Both lines now end in
`-- @since 7`; the rules are unchanged. A new engine test
(`interface_reveals_no_later_feature`) strips every interface file for each PR
and fails on any later feature's name.

**New standing check.** Before eval results for a PR are trusted, every
reference spec in force is bounded-checked on the engine's model of the correct
code (`fvs answer-key-check`). A violation means the model or this answer key is
wrong, and is investigated before that PR is scored. Checks record the
answer-key version (hash of `FROZEN`), so a check made before a refreeze
doesn't count after it.

## reference-frozen-v1 (2026-11-01)

First freeze: vocabulary revision 2, `WF`, the ledger with the G2/G2'/G7
corrections, and the twelve reference specs after review.
