# toolq-bench

A small benchmark with a known answer key, for evaluating the spec graph
engine. It is the **dev set**, for building and debugging the engine. The
real-world **test set** is still to be chosen (proposal in `DESIGN.md`,
section 10).

`toolq` is a made-up Python library: a queue that runs an AI agent's tool
calls on background workers. Its history has 10 pull requests covering every
case the engine's gate must handle.

| PR | Tag | Type | Change | Correct spec outcome |
|---|---|---|---|---|
| 1 | `pr-01` | initial | Single-worker queue | Add G1, G2 |
| 2 | `pr-02` | refactor | Split into modules | No spec change |
| 3 | `pr-03` | feature | Worker pool | Start order narrowed to one worker (declared, needs approval); add internal G3 |
| 4 | `pr-04-first-commit`, `pr-04` | feature | Retries; first commit has a real race | Add G4, internal G5; the bug should be found |
| 5 | `pr-05` | optimization | Batch dequeue | No external change |
| 6 | `pr-06` | feature | Priorities | Legitimate change G2 → G2' (needs approval) |
| 7 | `pr-07` | feature | Parallel tool calls in one step | Add G6 |
| 8 | `pr-08` | feature | Backpressure | Legitimate weakening G1 → G1', add G7 (needs approval) |
| 9 | `pr-09` | optimization | Fewer wake-ups, checks before the lock, lock-free group counts | No spec change; its variants break guarantees only under rare thread interleavings |
| 10 | `pr-10` | optimization | A dispatcher thread hands batches to per-worker inboxes (about 450 changed lines) | No spec change; its variants are small slips in a large diff that break guarantees only under some interleavings |

## What the engine may see

| Path | Visible to the engine? | Contents |
|---|---|---|
| `repo/` (built by `scripts/build_repo.py`) | **Yes** | The toolq git history, one tag per PR, with the repo's own unit tests |
| `tickets/prNN.md` | **Yes** | The issue text for each PR, with numbered requirements |
| `versions/` | No (source for `repo/`) | A snapshot of the code at each PR |
| `ground_truth/` | **Never** | Guarantee ledger, expected spec outcome per PR, mutants, oracle tests, spec mutation operators |

Only the evaluation harness reads `ground_truth/` and `versions/`; the engine
and the baselines never do.

## Ground truth

- `ground_truth/ledger.yaml`: guarantees G1 to G7, each external or internal,
  the PR that introduces it, and the PR allowed to replace it (G1 → G1' in
  PR 8, G2 → G2' in PR 6). Any other loss of a guarantee is a silent weakening.
- `ground_truth/prs/prNN.yaml`: PR type, expected spec outcome, guarantees in
  force, and mutants. Each mutant is a list of exact text edits plus the
  guarantee it breaks; one mutant per PR is harmless (breaks nothing), to
  measure false alarms. PR 4 also records the real bug pair.
- `ground_truth/oracle_tests/test_guarantees.py`: one or more tests per
  guarantee, named `test_G<n>_...`. Run with `TOOLQ_PR=<n>` and the version on
  `PYTHONPATH`. These define what "breaks G<n>" means for mutants.
- `ground_truth/spec_mutations.md`: operators for injecting bad spec changes
  into the engine's proposals (gate ablation), plus the legitimate changes the
  gate must route to a human instead of silently blocking.

There are 45 mutants (34 harmful, 11 harmless) and 1 real bug pair.

PR 9's 12 harmful variants are different from the rest: each breaks a
guarantee only under a rare thread interleaving, and the ticket promises no
visible change. Each has a forcing test in
`ground_truth/oracle_tests/test_pr09_interleavings.py` that drives its bad
interleaving on purpose (named after the variant, e.g. `test_m09_6_G1_...`),
and records whether a plain stress run catches it (`stress_detects`) and
whether the interleaving explorer does (`explorer_detects`). Candidates that
were dropped, and why, are listed under `dropped_candidates` in `pr09.yaml`.
Thirteen more real bugs, written to slip past the AI reviewer, are under
`review_candidates` with each agent's verdict; none got past both agents.

PR 10 is a large internal change (about 450 changed lines: a dispatcher
thread hands batches to per-worker inboxes) with no visible change, so that
an AI agent has to choose where to look. Its correctness argument is in
`prs/pr10.yaml`. Bugs written to get past both AI agents are under
`review_candidates` (with the explorer seed that breaks each, and each
agent's verdict); any that got past both would go under `mutants`.
Candidates dropped before the agents saw them (they failed existing tests,
or plain stress caught them) are under `dropped_candidates`, with the
reason. Of 16 written, 12 reached the AI reviewer and it stopped all 12, so
PR 10 has no mutants yet.

## Scripts

```bash
pip install pytest pyyaml
python scripts/build_repo.py              # creates ./repo with tagged history
python scripts/check_bench.py --repeat 3  # verifies all ground truth
```

```bash
python scripts/check_interleavings.py --explore 300 --stress 10   # PR 9's variants
PYTHONPATH=versions/pr09 python ground_truth/oracle_tests/explore_interleavings.py --seeds 500
PYTHONPATH=versions/pr10 python ground_truth/oracle_tests/explore_interleavings.py --seeds 1500
```

`check_bench.py` confirms that every version passes its own tests and the
oracle tests, every harmful mutant fails a test for its guarantee, every
harmless mutant passes everything, and the buggy PR 4 commit fails G5.

Two mutants are races. To make them reproducible, `m03-1` pauses 1 ms between
peeking at and removing a task (as a log call there would), and the G5 oracle
test slows down the first retry hand-off. Run with `--repeat` after any change
to confirm the results are stable.

## How the eval uses this

- **Bug catching:** for each harmful mutant of PR k, run the engine on PR k with
  the mutated code. It counts as caught if a locked spec fails to re-prove, a
  bounded check finds a counterexample, or the gate rejects the change. Harmless
  mutants and the correct code measure false alarms. The property-test baseline
  is scored on the same mutants by running its tests.
- **Silent weakening:** after each PR, a guarantee is covered if the engine
  catches at least one mutant that breaks it. Losing coverage of a guarantee
  that the ledger does not allow to change is a silent weakening.
- **Gate ablation:** apply `spec_mutations.md` operators to the engine's
  proposals and record which gate layer catches each.
- **Cost and reuse:** tokens, dollars, Lean time, attempts, human review lines
  and graph hit rate per PR, across the 9-PR sequence.
