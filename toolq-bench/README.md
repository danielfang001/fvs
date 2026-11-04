# toolq-bench

A small, fully known benchmark for evaluating the spec graph engine. It is the
**dev set**: use it to build and debug the engine. A real-world **test set**
(for example the history of `ThreadPoolExecutor` in the CPython repository) is
still to be chosen; keep it untouched until the engine works on this one.

`toolq` is a fake but realistic Python library: a queue that runs an AI agent's
tool calls on background workers. Its history has 8 pull requests that cover
every situation the engine's gate must handle.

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

## What the engine may see

| Path | Visible to the engine? | Contents |
|---|---|---|
| `repo/` (built by `scripts/build_repo.py`) | **Yes** | The toolq git history, one tag per PR, with the repo's own unit tests |
| `tickets/prNN.md` | **Yes** | The issue text for each PR, with numbered requirements |
| `versions/` | No (source for `repo/`) | A snapshot of the code at each PR |
| `ground_truth/` | **Never** | Guarantee ledger, expected spec outcome per PR, mutants, oracle tests, spec mutation operators |

The engine and both baselines must never read `ground_truth/` or `versions/`.
Only the evaluation harness reads them.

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

There are 30 mutants (22 harmful, 8 harmless) and 1 real bug pair.

## Scripts

```bash
pip install pytest pyyaml
python scripts/build_repo.py              # creates ./repo with tagged history
python scripts/check_bench.py --repeat 3  # verifies all ground truth
```

`check_bench.py` confirms that every version passes its own tests and all
oracle tests, every harmful mutant fails at least one test for its guarantee,
every harmless mutant passes everything, and the buggy PR 4 commit fails G5.

Two mutants are races. To make them reproducible, `m03-1` includes a 1 ms
pause between peeking at and removing a task (as a log call there would), and
the G5 oracle test slows down the first retry hand-off. Run with `--repeat`
after any change to confirm the results are stable.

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
  and graph hit rate per PR, across the 8-PR sequence.
