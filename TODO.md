# TODO

Items are added only after the user approves them. Agents propose; they don't add.

## Re-prove only what a change breaks

**Problem.** Every PR calls the re-prove agent, whether or not the old proofs
still work. It reads each old proof, adapts it and runs the check. For a
one-line change, that is an agent doing what Lean could confirm in seconds.
Re-proving is about $8 of a $13 to $20 PR run.

**What the graph already saves.** Specs are written and reviewed once: a
locked spec from PR 1 isn't redrafted or re-reviewed in PR 5, so people review
only what's new. Re-proving keeps those specs checked as the code changes,
starting from the earlier proof. For a small change, Lean only has to confirm
the old proof still goes through.

**Fix, with two pieces we already have.**
1. Retry the old proof mechanically first. The re-prove check can already copy
   the previous version's proofs, rename V4 to V5 and compile them, but only
   does so when a proof is missing. Run it first for every locked spec, and
   call the agent only for specs whose old proof breaks. The buggy-version
   runs already do this; when the bug didn't touch the proofs, re-proving
   went from about $8 to $1.50.
2. The "V5 behaves like V4" proof (`preserves_V{n}`): where the old setting
   holds, every run of the new model is a run of the old one. One such proof
   carries every earlier proof across through `satisfies_of_refinesOn`, with
   no proof per spec. It is meant for small changes and refactors, but it
   never succeeded in the M6 run. Find out why.

**When.** After M6 finishes, so the current run's measurements stay consistent.
