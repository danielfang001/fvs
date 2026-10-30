# M0 design proposal

Covers what `ENGINE_BRIEF.md` asks for before code: repository layout, database
schema, Lean model conventions. Places where this proposal departs from the
brief are marked **Change** with the reason.

## 1. Repository layout

```
fvs/
  ENGINE_BRIEF.md
  DESIGN.md
  toolq-bench/              dev set, unchanged. ground_truth/ and versions/ are read only by fvs-eval
  tools/memcap.py           memory cap for every Lean and cargo job
  lean/                     Lean package `Fvs`: shared library, no system-specific code
    Fvs/Model.lean          the Model structure, runs, reachability
    Fvs/Spec.lean           spec kinds and what "holds" means for each
    Fvs/Bounded.lean        trace enumeration for bounded checks
    Fvs/Check.lean          soundness hygiene helpers
  engine/                   Rust workspace
    crates/
      fvs-core              ids, node and edge types, config, the `Visible` path type (hold-out)
      fvs-store             database access, migrations/
      fvs-lean              Lean REPL pool, hygiene checks, bounded-check runner
      fvs-llm               agent runner, cache, cost accounting, transcript audit
      fvs-pipeline          the 10 pipeline steps for one PR
      fvs-gate              the 6 gate layers, each one switchable
      fvs-api               HTTP server for the frontend
      fvs-eval              mutant runs, baselines, spec mutations, simulated reviewer, metrics, report
      fvs-cli               ingest, run-pr, review, eval, report
  runs/<run_id>/            not in git (each graph is its own git repo, see below)
    snapshot/               what the engine may see for the current PR (built by the harness)
    graph/                  Lean package with this run's graph; one commit per admitted PR, tagged pr-NN
    logs/                   every prompt, transcript and Lean call
```

**Each run gets its own graph repo.** The brief says Lean files in git are the
source of truth. Four conditions × 3 runs × 8 PRs produce different graphs, so
each run keeps its own `graph/` repo. A mutant run of PR k starts from the
condition's graph at tag `pr-(k-1)`, built on the correct code.

## 2. Database

**Change: SQLite instead of Postgres** (still through `sqlx`, so switching back
later means changing the connection string and a few SQL types). Reasons: one
user, one machine, no server to run (Postgres isn't installed here, only
Docker); the database is only an index over git files; the frontend reads JSON
from the API, not the database.

Tables (all rows carry `run_id`):

| table | one row per | main columns |
|---|---|---|
| `runs` | engine run | condition (B1/B2/B3/full), repeat index, engine git commit, config (gate layers on/off, model, budget) |
| `pr_runs` | PR processed in a run | pr, tag, base tag, variant (`correct`, a mutant id, or `bug-first-commit`), PR kind (refactor/optimization/feature), status |
| `requirements` | ticket requirement | pr, `R1`.., text |
| `nodes` | axiom, model, lemma or spec | kind, level (external/internal), Lean name, file, graph commit, statement, doc comment, status (draft/proved/bounded/locked/rejected/superseded), evidence kind (proof/bounded check/none), introduced in PR, superseded by |
| `model_sources` | file a model describes | model node, file path, repo commit, step-to-lines map |
| `edges` | "A is used to prove B" | from node, to node |
| `proof_history` | locked spec re-proved on a model version | spec, model, PR, result (proved/bounded ok/counterexample/failed/timeout), counterexample trace, Lean seconds |
| `spec_changes` | edit to a spec in a PR | old node, new node, type (add/strengthen/weaken/remove/unchanged), declared (yes/no), justifying requirement |
| `examples` | good or bad scenario | spec, kind, trace, expected, actual |
| `gate_log` | gate layer decision | spec change, layer, enabled, verdict (pass/flag/reject), details (JSON) |
| `reviews` | human or simulated decision | node or spec change, reviewer, decision, lines shown, minutes |
| `findings` | reported problem | kind (code bug / spec too strong), trace, spec |
| `llm_calls` | model call | stage, model, cache key, cache hit, tokens, dollars, wall time, log path, audit result |
| `lean_calls` | Lean job | stage, kind, CPU seconds, ok, log path |
| `eval_cells` | eval unit | condition, repeat, PR, variant, status, caught (yes/no), caught by (re-proof / bounded check / gate layer N) |

## 3. Lean model conventions

### Model

A model is a closed system: workers **and** callers are inside it. Every
action is a labeled step. Steps are executable, so every model can be
bounded-checked.

```lean
structure Model (Event : Type) where
  Config : Type          -- e.g. workers, max submits, max retries
  State  : Type
  Step   : Type          -- labeled actions: submit t, take w, finishOk w, finishErr w, cancel t, shutdown ...
  init   : Config → State
  step   : Config → State → Step → Option State   -- none = not enabled
  enabled : Config → State → List Step            -- every enabled step, for enumeration
  obs    : State → Step → Option Event            -- what a caller can see this step do
  -- plus DecidableEq / Repr instances
```

**How Python code maps to steps:**
- One step per region that holds a lock (`with self._cond:` is one step).
- One step per statement outside a lock that touches shared state. Example:
  PR 4's buggy commit does `requeue(task)` and then `task.attempts += 1`
  outside the lock, so these are two steps. Another worker can step in
  between, and that's the bug. If the model merged them into one step, the bug
  would vanish.
- A tool call's result is a nondeterministic choice: `finishOk`,
  `finishErr`, `finishBaseErr`.
- Callers' actions (submit, cancel, shutdown) are steps, limited by
  `Config.maxSubmits` so the state space is finite.

Each model records a **step-to-lines map** (which source lines each step
covers). Used to check that a model of mutated code actually contains the
mutation, see section 5.

### Specs

**Change: external specs are stated over a shared event type, not a model's
state.** If G1 talks about `V1.State.pending`, it doesn't even typecheck on
model V3, so "re-prove locked specs unchanged" is impossible. So:

- `Toolq/Interface.lean` defines `Event` (submitted t, rejected t, started t,
  resolved t result, cancelled t, shutdownCalled, shutdownReturned ...).
  Constructors can be added, never changed. Changing one is a spec change
  request.
- An **external spec** is a function of any model with that event type:
  `def G1 (M : Model Event) : Prop`. Re-proving it on version k is a new
  theorem `G1_V4 : G1 V4.model`. The spec file never changes.
- An **internal spec** may name one model's state (e.g. "a task is held by at
  most one worker"). It is re-proved on later versions only if they keep that
  state. Otherwise it needs a preservation lemma or a declared change.

Three spec kinds, each with a fixed meaning of "holds":

| kind | form | example |
|---|---|---|
| invariant | every reachable state satisfies P | at most one worker holds a task |
| trace | every finite run's event list satisfies Q | resolved at most once; started in submission order |
| terminal | every reachable state with no enabled steps satisfies P | after shutdown, every accepted task is resolved |

"Terminal" handles "eventually" claims without temporal logic: if a run can't
go on and some task is unresolved, that's a deadlock or a lost task.

**Change: no Lean `axiom` declarations.** A Lean `axiom` makes `#print axioms`
useless as a check. Graph "axiom" nodes are written-down modeling assumptions
(e.g. "a `with` block on a lock is one atomic step", "`Future.set_result` on a
resolved future raises"), linked to the models that rely on them. The only
allowed Lean axioms are `propext`, `Classical.choice`, `Quot.sound`.

### Spec diff (gate layer 2)

"New implies old" has to be proved **for every model**, `∀ M, new M → old M`.
On the current model alone it means nothing: if both specs are proved there,
each implies the other trivially. The brief doesn't say this; the
implementation will.

### Preservation lemma

Trace inclusion on a restricted config: for example, every event list of V3
with `workers = 1` is an event list of V1, and the other way around. A refactor
that changes no behavior (PR 2) adds no new model version.

### Bounded checks

Enumerating traces inside the kernel (`decide`) is too slow for thousands of
traces, and `native_decide` isn't allowed as evidence. So:
- search runs as compiled Lean code (fast), at small configs (e.g. 2 workers, 3 tasks, 1 retry);
- a counterexample it finds is replayed as one concrete trace and checked by the kernel with `decide`;
- a search that finds nothing is recorded as `bounded ok (config, depth)`, never as a proof.

### Lean version

**Change: Lean 4.34.1, no Mathlib.** It's already installed in `~/.elan`
system-wide, so the project-local `.toolchain/elan` (2.6 GB, Lean 4.31.0) can
be deleted. M0 will confirm the community `repl` has a matching version.

## 4. Hold-out enforcement

- The harness builds `runs/<id>/snapshot/` for each PR: a fresh git repo
  replayed from the bench up to PR k's tag only (no later commits or tags in
  the object store), plus `tickets/pr01..prNN.md`. For a mutant run, the
  mutation is applied to the working tree as the PR's commit.
- In Rust, engine code can only open files through a `Visible` path type,
  which the harness creates and which rejects anything outside `snapshot/` and
  the run's own `graph/`. Only `fvs-eval` can read `ground_truth/` and
  `versions/`.
- Agents run with file tools confined to their workspace (same mechanism as the
  old engine), and every transcript is audited for attempts to read outside it.

## 5. Changes to the evaluation

1. **Check model faithfulness for mutant runs.** When the engine models
   mutated code, it might model what the code should do and drop the mutation.
   The eval records whether the step-to-lines map covers the mutated lines and
   whether the model differs from the correct-code model on a bounded run.
   This separates "the gate missed it" from "the model hid it".
2. **Measure silent weakening on the specs too.** Each guarantee has mutants
   only in some PRs. G3 has mutants only in PR 3, so if the graph silently drops
   G3 in PR 5, no mutant notices. Proposal: also count, after each PR, every
   ledger guarantee in force that no longer has a locked, re-proved spec mapped
   to it. The simulated reviewer makes the mapping when it approves a spec.
   (The other fix is porting old mutants forward to later versions, which
   changes the bench.)
3. **Report what caught each mutant** (re-proof, bounded check, or which gate
   layer). A gate rejecting for an unrelated reason shouldn't count the same as
   a re-proof failure.

## 6. Decisions needed

1. **How to call the model.** The brief says plain HTTP calls with a cache
   keyed on the full request. Writing a Lean model takes many compile-and-fix
   rounds, which an agent (`claude -p`, as in the old engine) handles well.
   There's also no `ANTHROPIC_API_KEY` in this environment.
   **Recommend: agent**, with the cache keyed on (model, prompt, hash of every
   workspace file, tool settings, repeat index). A cache hit restores the saved
   output files and transcript. Replaying a run means reading saved
   transcripts. The baselines use the same agent setup, for fairness.
2. **Which model.** Rough size: 39 variants per condition (8 correct PRs,
   22 harmful mutants, 8 harmless mutants, 1 bug commit) × 4 conditions × 3
   repeats ≈ 470 PR runs, plus the gate ablation. At $2 to $5 per PR run, that
   comes to $1,000 to $2,500. **Recommend: Sonnet 5.5** for everything, and
   Haiku 5.5 for the back-translation check (gate layer 3a), so the second
   model is a different one.
3. **Frontend JSON format.** I need the Spec Graph Explorer's `docs/schema.md`
   (path or copy) before M1.
4. **Approve the changes above**: SQLite, specs over a shared event type, no
   Lean axioms, implication proved for every model, Lean 4.34.1, and the two
   eval additions.

## 7. What M0 delivers

- Rust workspace with the crates above (most still empty).
- `lean/` package with `Model`, spec kinds, bounded-check enumerator, and a
  hand-written PR 1 model as a test of the conventions (not engine output).
- REPL pool running under `memcap.py`: start, send a command, restore a saved
  environment, kill on timeout.
- Agent runner with cache, cost accounting and audit.
- SQLite schema and migrations.
- Snapshot builder and the `Visible` path type, with a test that reading
  `ground_truth/` from engine code fails.
