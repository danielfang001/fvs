# Design

How `ENGINE_BRIEF.md` is implemented. Places that depart from the brief are
marked **Change**, with the reason. Approved 2026-10-30 with refinements, which
are folded in below.

## 1. Repository layout

```
fvs/
  ENGINE_BRIEF.md, DESIGN.md
  tools/memcap.py            memory cap for every Lean and cargo job
  lean/                      Lean package `Fvs`: shared library, no system-specific code
    Fvs/Model.lean           Model structure, two event tiers, runs
    Fvs/Spec.lean            specs, Satisfies, Implies, proof rule, counterexample theorem
    Fvs/Bounded.lean         run enumeration for bounded checks
  toolq-bench/               dev set
    interface/Toolq/         event vocabulary and WF predicate (visible, revealed per PR)
    ground_truth/reference/  reference specs G1..G7 (held out; stubs for now)
  examples/toolq-v1/         hand-written PR 1 model that tests the conventions
  engine/                    Rust workspace
    crates/
      fvs-core               paths, costs, the `Visible` path type (hold-out)
      fvs-store              SQLite access and migrations
      fvs-lean               REPL pool, soundness checks
      fvs-llm                agent runner, cache, cost accounting, transcript audit
      fvs-eval               snapshots, mutants, reference-spec harness (only crate that reads ground_truth/)
      fvs-api                HTTP API in the frontend's format (axum)
      fvs-pipeline           one PR through the engine: workspace, agent stages, check tool, admission
      fvs-cli                `fvs` command
      (later) fvs-gate
  .toolchain/repl/           leanprover-community/repl, built for Lean 4.34.1 (not in git)
  runs/                      not in git
    bench-repo/              toolq history built by scripts/build_repo.py
    llm-cache/               agent cache, shared across eval runs
    <eval_id>/fvs.db         one database per eval run
    <eval_id>/<run_id>/      snapshot/, graph/ (own git repo, one commit per PR), eval-pkg/, logs/
```

An **eval run** is one `fvs eval` invocation. It holds several engine runs
(condition × repeat), and each engine run keeps its own graph repo. A mutant
run of PR k starts from that condition's graph at tag `pr-(k-1)`, built on the
correct code.

## 2. Database

**Change: SQLite instead of Postgres**, in WAL mode, one file per eval run, via
`sqlx`. Schema: `engine/crates/fvs-store/migrations/0001_init.sql`.

| table | one row per |
|---|---|
| `runs` | engine run: condition (`property_tests`, `specs_from_scratch`, `graph_no_gate`, `full`), repeat, engine commit, config |
| `pr_runs` | PR processed in a run, with variant (`correct`, mutant id, `bug-first-commit`) |
| `requirements` | ticket requirement |
| `nodes` | `axiom` (written assumption), `model`, `observation` (a model's obs function), `lemma`, `spec` |
| `model_sources` | file a model describes, with commit and step-to-lines map |
| `edges` | "`dst` depends on `src`": `proves` (src used to prove dst), `assumes` (model dst relies on assumption src), `observes` (dst is the observation function of model src) |

The graph API adds three edge types that link PRs, built from other tables when the graph is exported (not stored in `edges`, and not dependencies): `next_version` (model v(n-1) to model vn, from the served models), `replaces` (a locked spec to the spec a later PR replaced it with, from `spec_changes`, with `change` and `pr`), and `reproves` (a later model to an earlier PR's locked spec, from `proof_history`, with `result` and `pr`; one per model and spec).
| `gate_attempts` | gate attempt per PR, as the frontend shows it |
| `pr_reuse` | existing node a PR built on (also the graph hit rate's numerator) |
| `proof_history` | locked spec re-proved (or bounded-checked) on a model version |
| `spec_changes` | add / strengthen / weaken / remove / unchanged, declared or not, justifying requirement |
| `examples`, `gate_log`, `reviews`, `findings` | as in the brief |
| `llm_calls`, `lean_calls` | every model call and Lean job, with cost and log path |
| `eval_cells` | eval harness: caught, caught by what, miss label |
| `coverage` | eval harness: guarantee still covered after each PR, by mutant and by reference spec |

Blast radius follows all three edge kinds, so a changed assumption reaches
every model that relies on it and every spec proved on those models.

## 3. Lean conventions

### Models

A model (`Fvs.Model X I`) is a closed system, so the callers are part of it.
It has a config, a state, labeled steps, `step` (returns `none` when the step
is not enabled), `candidates` (steps to try when enumerating), `complete` (a
proof that `candidates` lists every step `step` accepts, in every state), and
`obs` (the events a step emits).

`complete` exists because the bounded checker only tries `candidates` while a
proof must cover every step. In run `full-3` the model's `cancel 0` acted on
task 1 (`0 - 1 = 0` in Lean), `candidates` only offered `cancel 1` and
`cancel 2`, and every bounded check passed on two specs that were false. Steps
that take an id must refuse every id that names nothing, which also makes
`complete` easy to prove.

**How Python maps to steps:**
- One step for each region that holds a lock.
- One step for each statement outside a lock that touches shared state. In PR
  4's buggy commit, `requeue(task)` and `task.attempts += 1` run outside the
  lock, so they are two steps. The bug lives in the gap between them.
- A tool call's result is a nondeterministic choice (`finish ok`, `finish exc`, ...).
- The callers' actions (submit, cancel, shutdown) are steps too. They are
  limited by the config, so every config has finitely many states.

Each model's doc comment lists:
- the source files and the commit it describes;
- which lines each step covers;
- which written assumptions it relies on.

The engine stores the assumptions as `assumes` edges.

### Events: two tiers, fixed vocabulary

- **Change: specs are written over events, never over a model's state.** That
  is what lets a locked spec be re-proved unchanged on every new model version.
- Tier 1 `ext`: what a caller can see. External specs may only use these
  (`Spec.ofExt`). The first event of every run is `created settings` (the
  `ToolQueue` constructor arguments), emitted by the model's `initObs`, so
  external specs can depend on settings like "with one worker". A task
  "starts" at its first `callStarted t 1`. It is "waiting" while it is
  accepted but not yet `taken`.
- Tier 2 `impl`: implementation events (a worker took a task, a task was
  put back). Internal specs such as G3 and G5 use these.
- The vocabulary (`toolq-bench/interface/Toolq/Events.lean`) and the
  well-formedness predicate (`WF.lean`) are trusted and written by a person.
  They are fixed for the whole benchmark, so the engine's models and the
  held-out reference specs compile against the same types.
- **Revealed per PR**: a line ending in `-- @since N` is removed from the
  engine's copy for PRs before N. At PR 1 the engine doesn't see `retries`,
  `priority`, `group...` or `full`. The eval compiles the engine's models
  against the complete file. For this to work, a `match` on events must end
  with a `_` case, and such files set `match.ignoreUnusedAlts` because in
  early PRs that case may match nothing.
- **Events record attempts.** A model emits an event for every call that tries
  to start or resolve a future, including calls Python rejects (a second
  `set_result`, a start on a cancelled future). Whether Python accepted the
  call follows from earlier events. Ids and attempt numbers are the model's
  own counts, never the code's counters. `Events.lean` lists the exact code
  point that emits each event, per PR.
- **Settings**: a model emits every setting its version has, with its
  effective value, defaults included.
- **`WF`** (decidable): exactly one `created`, and it comes first; each task is
  submitted at most once (by `submitCalled` or as a call of a
  `groupSubmitCalled`); no event mentions a task before its submit. The
  bounded checker tests models against it.
- Each model's `obs` and `initObs` functions are trusted artifacts: they need
  a person's audit when they are added or changed (an `observation` node). A
  wrong `obs` can make any spec hold.

### Specs

`Fvs.Spec E` is a decidable predicate on (event list, run is complete). All
three kinds fit this one shape:

| kind | how it's written | example |
|---|---|---|
| invariant | ignores "complete"; holds at every prefix | a task is held by at most one worker |
| trace | property of the event list | resolved at most once; started in submission order |
| terminal | `complete = true → ...` | once nothing more can happen, every accepted task is resolved |

`M.Satisfies S`: every run of every valid config satisfies S. To prove it,
use `Model.satisfies_of_inv`: give a predicate on (state, events so far) that
holds at the start, is kept by every step, and implies the spec.

**Change: no Lean `axiom` declarations.** The graph's axiom nodes are
written-down assumptions. Proofs may use only `propext`, `Classical.choice`
and `Quot.sound`.

### Spec diff (gate layer 2)

`Fvs.Implies WF new old`: on every trace that satisfies `WF`, `new` implies
`old`. Every model must also prove `M.Satisfies WF`. Otherwise the implication
result doesn't apply to that model.

### Bounded checks and counterexamples

`M.bounded S config depth` enumerates every run up to `depth`. It's a search:
when it finds nothing, the result is recorded as "bounded ok (config, depth)",
never as a proof. When it finds a counterexample, the run is confirmed by the
kernel through `Witness.refutes ... (by decide)`. Example from
`examples/toolq-v1`: a copy of PR 1 that takes the newest task instead of the
oldest. The search found a 7-step run that breaks "started in submission
order", and the kernel checked it. The correct PR 1 model passed bounded
checks over 1.8 million run prefixes (3 tasks, cancels allowed).

### Soundness checks on every agent-written file

`fvs-lean/src/hygiene.rs`. Comments and strings are removed first, then the
file is rejected if it contains:
- `sorry`, `admit`, `sorryAx`, or `native_decide`;
- an `axiom` declaration;
- `opaque`, `unsafe`, `implemented_by`, or `extern`;
- new notation, macros or elaborators;
- `#eval` or `IO`;
- `set_option`, except `maxHeartbeats`, `maxRecDepth` and `match.ignoreUnusedAlts`;
- an import outside the allow-list.

After that, `#print axioms` runs on every theorem.

### Lean version

**Change: Lean 4.34.1, no Mathlib.** It uses the system-wide `~/.elan`, and
the REPL is built from tag v4.34.0 with the toolchain set to 4.34.1.

## 4. Hold-out enforcement

- **Snapshots** (`fvs-eval/src/snapshot.rs`). The engine sees a new git repo
  that has only the tags up to the PR fetched, so later commits aren't even in
  its object store. It also gets the tickets up to that PR and the vocabulary
  revealed up to that PR.
  - For a mutant, the edits are amended into the PR's commit and the reflog is
    expired, so the correct code can't be recovered.
  - The marker file names the PR, never the variant.
  - Tests check each of these.
- **`Visible`** (`fvs-core/src/visible.rs`). Engine code opens files only
  through this type.
  - It accepts only a marked snapshot plus the run's graph, and refuses any
    root inside `toolq-bench/`.
  - Paths are resolved through symlinks.
  - The snapshot is read-only.
- **Agents** have no web or network tools. They get `Read`, `Write`, `Edit`,
  `Glob` and `Grep`, all confined to the workspace, and get `Bash` only when a
  stage needs a check command. Even then, only the exact listed commands and
  Claude Code's read-only commands (`cat`, `ls`, `grep` and the like, on paths
  inside the workspace) run; `--permission-prompts none` denies everything else.
- **No git history in reach** (fixed 2026-11-02). Git is one of those read-only
  commands, and from a workspace inside the fvs checkout `git log` and
  `git show` reached the checkout's history, which holds the answer key. Runs
  `full-0` and `full-2` printed commit subjects and freeze tag names this way
  (no file contents). Three layers now:
  1. Work folders live outside the checkout (`FVS_WORK`, default `~/.fvs-work`),
     and the runner refuses to start an agent if git finds any repository
     from its workspace.
  2. `GIT_CEILING_DIRECTORIES` stops git from searching above the workspace.
  3. `--disallowedTools Bash(git:*)` denies every git command.
  Probed with real calls: from a folder inside the checkout the call is refused;
  from `~/.fvs-work`, `git --version`, `git log` and
  `git -C <checkout> log` are all denied, and the check command still runs.
- **The runner checks the tool list.** It reads the tools and MCP servers the
  session reports at start, and fails the call (without caching it) if
  anything outside that list appears. Every transcript is audited for reads
  outside the workspace and for commands not on the allow-list.
- **Tested with real calls on 2026-11-01.**
  - Without Bash: the session listed only the five file tools, and web fetch,
    web search and `curl` were all unavailable.
  - With Bash limited to `cat a.txt`: that command ran; `curl` and a Python
    `urllib` request were both denied and flagged.

## 5. Evaluation additions

Both additions use the **reference specs** in `toolq-bench/ground_truth/reference/`.
These are the 12 ledger entries written as Lean predicates over events. The
engine can never read them. `Common.lean` holds shared helpers. A missing
setting means 1 worker, batch size 1 and no `max_pending`; a missing option
means 0 retries and priority 0. G2 and G2' use acceptance order, not id order.
`Tests.lean` has passing and failing traces for each spec, checked at build
time. `fvs reference-status` lists any that are still stubs. They are checked in
a per-run `eval-pkg/`, which compiles the run's graph against the complete
vocabulary next to the reference specs.

1. **Miss labels.** When a harmful mutant is not caught, the miss gets one of
   three labels:
   - `model_lost_bug`: every reference spec in force holds on the engine's
     model of the mutated code (bounded check), so the model doesn't show the
     bug. All specs in force count, not only the labelled guarantee: m01-3
     and m04-2 also break G1, and a model showing that still shows the bug;
   - `gate_let_through`: the model shows the bug, and a spec locked before
     the PR would have caught it, but the PR removed or weakened that spec;
   - `spec_too_weak`: the model shows the bug, but no spec rejects it.

   The step-to-lines coverage of the mutated lines is recorded as extra detail.
2. **Coverage from reference specs.** After each PR, every guarantee in force
   is checked against the locked specs, whether or not that PR has mutants
   for it.

Also reported: what caught each mutant (re-proof, bounded check, or which gate
layer).

3. **Answer-key check (standing rule).** Before any eval result for a PR is
   trusted, `fvs answer-key-check --eval E --run R --pr K` bounded-checks every
   reference spec in force at PR K on the engine's model of the *correct* code
   (`Graph.V<K>`, all its configs) and records the result in
   `answer_key_checks`. Correct code breaks no guarantee, so a violation means
   the engine's model or the answer key is wrong. It is investigated, and the
   one at fault is fixed (rerun the PR, or change the answer key with
   approval and refreeze), before anything from that PR is scored. Scoring
   calls `fvs_store::eval::answer_key_blocker`, which refuses unless the
   latest check of that PR is clean (no violated or missing spec) and was made
   against the current answer key (the hash of `FROZEN`).

### Answer key revisions

`ground_truth/reference/CHANGELOG.md` lists every change to the frozen files,
with its freeze tag. Current: `reference-frozen-v3` (2026-11-19). It added
PR 9 (an optimization whose variants break guarantees only under rare thread
interleavings) and one `@since 9` comment line in `Events.lean`; the ledger
and reference specs are unchanged. Before it, `reference-frozen-v2`
(2026-11-02, vocabulary revision 3) fixed gaps 1 to 3 (`taken` follows the
task a worker will run, `Why.other`, shutdown call ids) and relabelled m06-3
from G2 to G1.

### Ledger (corrected 2026-11-01)

G2, G2' and G7 each have an external form over `Ext` events and an internal
form (`G2-int`, `G2'-int`, `G7-int`) over `taken`. The ledger now has 12
entries.
- **Mutant labels are unchanged.** A label names a guarantee family, the way
  the oracle tests do: `test_G2_...` covers both G2 and G2'. The harness
  reads a label as the version in force at that PR by following
  `replaced_by` (`Bench::resolve_label`). So `G2` at PR 6 means G2', and `G1`
  at PR 8 means G1'.
- **The `-int` entries have no mutants**, so only coverage from reference
  specs tracks them.
- `make_stubs.py` regenerates the reference stubs from the ledger and never
  overwrites a spec someone has written.

## 6. Open decisions

Settled:
- **Model calls**: an agent (`claude -p`) with Opus 5.5 (`claude-opus-5-5`)
  for every condition and stage. A first real call worked: file tools stayed
  confined to the workspace, the attempt to read the ledger was blocked and
  flagged by the audit, and a rerun was served from the cache. Cost per PR
  run gets measured in M2.
- **Frontend format**: received; see section 8.

Still open:
1. **The answer-key check must finish its test cases before we grade.** (Noted
   2026-11-02.) It only tries the test cases (configs) the engine's agent wrote
   into its model, and it gives up on large ones after 300,000 runs. On PR 1 of
   `full-2` it "passed", but the two-shutdown case behind the M2 false alarm
   was one of the unfinished ones. Before M5 grading: make every model include
   one smallest test case (one task, one of each kind of call), by a rule in
   `CONVENTIONS.md` that `fvs-check model` enforces, and have the answer-key
   check treat "passed but unfinished" on every case as not good enough.
2. **`Events.lean` points at a held-out file.** The revision 3 status line says
   "see `ground_truth/reference/CHANGELOG.md` in the bench". The engine can't
   read it, but the vocabulary shouldn't name held-out paths. Fix needs
   approval and a refreeze (`reference-frozen-v3`).

Settled since: the reference specs were reviewed and frozen
(`reference-frozen-v1`, then `-v2`); the three frontend additions in section 8
are in the frontend repo.

## 7. M0 status

Done, with tests:
- Lean core with the proof rule and the counterexample theorem, checked on
  the PR 1 example: a real proof, bounded checks, and a kernel-confirmed
  counterexample.
- REPL pool under `memcap.py`. Covers start, a header environment, whole-file
  mode, timeout with kill and replace, and CPU seconds per command.
  (`memcap.py` now kills its child on SIGTERM; before, the child kept running.)
- Soundness checks: text checks plus `#print axioms`.
- Agent runner with cache, costs and audit. Tested with a fake `claude`.
- SQLite schema and migrations, in WAL mode.
- Snapshot builder, vocabulary stripping, mutant application, and `Visible`.
- Reference-spec stubs and harness pieces: loader, eval package generator,
  bounded-check command, miss labels.

`fvs` commands: `db-init`, `snapshot`, `repl`, `hygiene`, `reference-status`.

## 8. Frontend format (Spec Graph Explorer)

**M1 status: done.** `fvs-store/src/export.rs` builds the frontend's
`GraphFile` from one engine run. It includes correct-code PR runs only, so
mutant runs never show up. `fvs serve` serves the explorer itself at `/`
(the built `spec-graph-explorer/dist/`, rebuilt when its sources changed) and
the API under `/api`. It prints one line to stdout, the URL to open. The API:
- `GET /graph?upTo=`
- `GET /nodes/{id}`, which returns the node, its dependencies, its dependents
  and its proof records
- `GET /prs`, `GET /prs/{n}`
- `POST /reviews/{id}`: approve locks the node, reject blocks it. Rejecting a
  node that admitted nodes depend on is refused (409).

Inserting an edge checks the same rules as the frontend's `validate()`.
`tools/validate_graph.ts` runs the frontend's own `validate()` on an export.

**Check results.** Each node has `results` next to `checks`: the same checks
as data, so the explorer can show one line per check (for example "bounded:
3 setups, no counterexample, search cut off at 300,000") with details behind
a click. `checks` stays until the explorer stops reading it.

The export builds `results` by reading the stored check sentences back
(`fvs-store/src/results.rs`), so nothing new is stored. The sentences are the
engine's own format, so this is reliable, and runs made before `results`
existed (the M6 runs in `runs/m2`) get them without a rerun. New runs go
through the same code, so there is one place that turns a sentence into a
result and no second copy that could disagree with it.

Each result has a `check` name and that check's fields:

| `check` | fields | from the sentence |
|---|---|---|
| `examples` | `passed`, `failed` (always 0: a failing example stops admission), `examples` (each example; see "Examples" below; left out when the export couldn't read them) | "4 examples behave as expected." |
| `bounded` | `model` (the model of the PR that added the spec), `depth` (14), `limit` (300,000 run prefixes per config), `configs` | "Bounded check only, not proved: ..." |
| `proof` | `axioms`; `theorem` when the sentence names it | "'Graph.Proofs.x_V1' depends on axioms: [...]". "Proved; depends only on Lean's standard axioms." gives `propext`, `Classical.choice`, `Quot.sound` and no theorem. |
| `covers` | `requirements` (`R2`), `hazards` (`loss`, without `hazard:`) | "Covers R2, hazard:loss." |
| `well_formed` | `proved`, `theorem` (or null), `configs` (the small-run WF checks, left out when none) | "Every run is well-formed (Graph.Proofs.wf_V1).", "Well-formed on small runs only; ...", and every "WF holds on bounded runs: ..." line. A model gets one `well_formed` result. |
| `type_checks` | none | "type-checks" |
| `describes` | `files`, `commit` | "Describes a.py at pr01. Not proven to match the code." |
| `intent` | `ok` (false when the check's kind is `failed`), `reason` ("" when ok) | "Intent check: ..." for each problem found; "Intent check: nothing found." when gate layer 3 ran on the spec and found nothing. A spec layer 3 never ran on has no `intent` result (see "Intent" below). |
| `back_translation` | `text` (prose) | "Back-translation (...): ..." |
| `counterexample` | `kernelChecked`, `theorem` (a proof of the negation) or null, `configs` | a rejected spec's "kernel-checked ..." or "NOT kernel-confirmed ..." check |
| `superseded` | `by` (node id) | added by the export for a replaced spec |
| `other` | `kind`, `text` | any sentence not above, so nothing is lost |

"Waiting for a person's audit." and "Written modeling assumption. Not
proven." give no result: the node's status and kind already say it.

**Intent.** Gate layer 3 (back-translation, then the checklist agent) runs
on every new spec of a PR that gets past layers 1 and 2, whether or not the
layer is switched on (switched off, its flags only don't raise the review
level). A spec gets `{"ok": false}` for each problem the checklist names
for it, and `{"ok": true, "reason": ""}` when it names none. The pipeline
writes "Intent check: nothing found." for the second case. Runs made before
that (like `full-5`) only have the PR's layer 3 row in `gate_log`, so the
export adds the same check there: to every spec of a PR whose layer 3 row
exists and doesn't say "The back-translation did not finish" or "The
requirement checklist did not finish", and that has no intent check yet.
A spec gets no `intent` result when its PR has no layer 3 row (runs from
before layer 3, like `full-0` to `full-3`, and PRs 1 to 3 and 8 of `full-4`)
or when one of the two agents failed.

**Examples.** Each item of `examples` is
`{ good, note, passed, run }`:
- `good`: true when the spec must hold on the run, false when it must reject it.
- `note`: the example's note from `Graph/Examples/PR<k>.lean`.
- `passed`: the spec held on a good run, or rejected a bad one.
- `run`: a model run `{ model, config, steps }` (the model's node id, the
  config by field name like a bounded config's `inputs`, and the steps
  written like a bounded config's `counterexample`), or a hand-written event
  list `{ events, complete }`. An event is written the way an examples file
  writes it, without the `ext`/`impl` wrapper or namespaces:
  `callEnded 1 1 .ok`, `resolved 2 (.value 1)`. `taken`, `released` and
  `requeued` are internal events (`impl`); the rest are caller-visible.

Examples files often write `C` for `E (.created [])` (or `created [.workers 2]`
with settings). It is the `created` event: the queue's constructor call
with its settings, which every model emits first (`initObs`). The export
keeps it as `created [...]`, because it is part of the run the spec was
checked on. A well-formed run starts with exactly one `created`
(`Toolq/WF.lean`), and some specs read their limits from its settings (for
example the batch size), so a list without it would not show what the spec
saw.

Where the list comes from: a small Lean program
(`fvs-pipeline/src/examples.rs`) evaluates `Graph.PR<k>.examples` and prints
each example with Lean's own `repr` of its run and whether the spec held.
The examples files build their runs with helper functions (`three 2 ++
[...]`), so reading the Lean source would mean writing a Lean interpreter;
evaluating them is the only reliable way. The pipeline runs the program at
admission, where the graph repo is freshly built, and keeps each line in
the `examples` table (`trace` holds the whole line, note included; `kind`,
`expected` and `actual` are filled too). For runs made before that,
`fvs export` and `fvs serve` run the same program once on a copy of the
run's graph repo (about 10 seconds for `full-5`): the repo's own build is
stale for older PRs, so the copy is rebuilt first, and the run's repo and
database are never written. Both ways go through the same program and the
same code that makes it readable (`results::ExampleDump::served`).

A config is `{ inputs, counterexample, states, complete }`. `inputs` is the
model's `Config` by field name, in declared order; field names differ per
model version (V1 has `submits`, `shutdowns`, `cancels`). Nat, Bool and lists
become JSON numbers, bools and arrays; `none` is null and `some 2` is 2; any
other value stays a string. `counterexample` is a list of model steps
(`"Graph.V5.Step.take 1"`), not events, or null. `states` is how many run
prefixes the search tried. `complete: false` means it hit the limit before
trying every run up to the depth.

`proofHistory` entries keep `bound` and add `configs`, `bound` read the same
way (an empty list when `bound` holds no config, like "see checks").

A node's `lean` is served without its leading `/-- ... -/` doc comment,
because `doc` already holds it and the explorer showed it twice. The
database keeps the full text.

**Example graph.** `fvs example-graph` builds one from the hand-written
PR 1 model, and it passes `validate()`. Commands:

```
fvs example-graph --eval example
fvs serve --eval example --run example-pr1 --ui <spec-graph-explorer>   # prints http://127.0.0.1:8787/
fvs export --eval example --run example-pr1 --out graph.json
(cd spec-graph-explorer && npx vite-node <fvs>/tools/validate_graph.ts graph.json)
```

**Seed assumptions** come from `toolq-bench/interface/assumptions.yaml`
(a draft waiting for audit). Each has a `since` PR. The snapshot leaves out
later entries, and the store inserts an assumption only from its PR on and
hides it from earlier views. This keeps `heapq` (PR 6) and done callbacks
(PR 7) from reaching the engine early.

The original mapping notes follow.


Source: `spec-graph-explorer/docs/schema.md`. The API (M1) serves
`{ graph: { nodes, edges, prs, proofHistory }, meta }`, built from one
engine run's rows.

| frontend | from the engine |
|---|---|
| node `id` | the Lean name (stable across PRs) |
| `kind` | `axiom`, `model`, `lemma`, `spec` (see the `observation` row below) |
| `status` | axiom → `assumed`; proved model or lemma → `proven`; locked spec → `audited`; proved or bounded spec waiting for review → `pending_audit`; rejected → `blocked` with `blockedReason`. Drafts aren't exported. A superseded spec stays `audited`, with a `checks` entry naming its replacement. |
| `preservation` | lemmas that relate model v_k to v_(k-1) |
| `checks` | `#print axioms` output, bounded-check results, example results, in Lean's own wording |
| `results` | the same checks as data (see "Check results" above) |
| `codeRef` | `model_sources` |
| `doc`, `docProvenance` | need a `doc_provenance` column (added in M1) |
| edges | all three edge kinds, as "used to prove" |
| PR `gate` attempts | `gate_log` grouped by attempt; `layer` = first layer that blocked |
| PR `review` | `reviews` (lines shown, reviewer; `null` while waiting) |
| `proofHistory` | `proof_history` |

Places where the frontend format doesn't fit, with my recommendation:
1. **PR `type` has no `refactor`**, but toolq PR 2 is a refactor, and the gate
   treats refactors differently ("external specs must not change").
   Recommend adding `refactor` to the frontend.
2. **No `observation` kind.** Observation functions need their own audit, so
   they need a spot in the review queue. Recommend adding the kind, with the
   same statuses as specs. Without that change, they get folded into the
   model node as a `checks` entry, and their audit doesn't show as pending.
3. **`proofHistory.result` is only `ok` or `failed`.** A bounded check that
   passed would show as `ok`, the same as a proof. Recommend adding `bounded`.

## 9. M2: one PR end to end (no gate)

`fvs run-pr --eval E --run R --pr N` runs a PR in six steps:
1. **Snapshot** (harness side), seen only through `Visible`.
2. **Ingest**: parse the ticket; seed the assumptions this PR can see.
3. **Three agent stages** in `runs/E/R/work/prNN/`: model, then specs and
   examples, then proofs. The agent may run exactly
   `engine/bin/fvs-check model|specs|proofs`. After each stage the engine
   runs the check itself and sends the failures back, up to `--rounds` times.
4. **Graph repo**: the files are copied to `runs/E/R/graph/`, and every check
   runs again there. Only those results count.
5. **Unproved drafts** get the bounded check (depth 14, 300,000 run prefixes
   per config). A counterexample is replayed in the kernel
   (`Witness.refutes … (by decide)`) and recorded as an `undecided` finding.
6. **Admission**:
   - nodes (model, observation, specs) and their edges, including `assumes`
     edges from `modelMeta`;
   - model sources and proof records;
   - a gate attempt saying "no gate yet";
   - the review summary;
   - a commit in the graph repo, tagged `pr-NN`.

`fvs review --eval E --run R --reviewer NAME` shows each node waiting for
review, with its statement, doc and checks. It records approve or reject and
the minutes spent.

**What the check tool reports.**
- `model`: soundness checks, build, `modelMeta` as JSON, `WF` on bounded runs
  of every config.
- `specs`: 3 to 5 drafts; every example (each draft needs a good example that
  is a run of the model, and a bad example); a bounded check of every draft on
  the model.
- `proofs`: build, then `#print axioms` on every theorem.

**What the agent reads.** `ref/CONVENTIONS.md` (from `lean/docs/`) and
`ref/Mailbox.lean`, a worked example on a made-up system, so no toolq answer
is given away.

**M2 status: done (2026-11-01).** PR 1 ran end to end with Opus 5.5 (run
`full-1` in `runs/m2/`):
- **Results:** 5 external specs covering R1 to R4 and the hazards, all 5
  proved, using only the allowed axioms. 3 agent calls, $4.89; each stage
  passed its check on the first round. Waiting for review: the 5 specs and the
  observation function.
- **Frontend:** the graph passes its `validate()`.
- **Reference specs** (bounded, on the engine's model, complete up to depth
  14): G2 and G2-int hold. G1 is violated by a false alarm, from a vocabulary
  gap where shutdown returns can't be paired with their calls. See gap 3 in
  `ground_truth/mutant_assumptions.md`.
- **Timing** (added 2026-11-02): each PR run records its start, end and
  `wall_seconds` on `pr_runs`, whether it admits, fails or errors. Every Lean
  check it runs is a `lean_calls` row with its own `wall_seconds` (stage
  checks, admission checks, counterexample replays); agent calls already had
  `llm_calls.wall_seconds`. Both call tables also have `started_at` and
  `finished_at` (to the millisecond), so a finished run can be replayed in
  order. Run `full-2` predates this; its times were filled in from its log
  files' modification times. **Durations count only time the machine was
  awake** (the clock they use stops during sleep); start and end times are
  clock times. So a run that spanned a closed lid shows, for example,
  `wall_seconds` of 43 minutes between a start and end 1h 54m apart (`full-3`). `fvs run-pr` prints the split, for example
  `took 23m 10s: agent 18m 02s, Lean checks 4m 51s, other 17s`.
- **First attempt** (run `full-0`): the prompt named the wrong check command,
  so the agent couldn't run the check tool. It still produced a model the
  engine verified (2 proved, 3 bounded), for $7.75. Fixed, and a test now ties
  the prompt to the allowed command.

## 10. Live view (read-only)

The frontend shows a run as it happens. It never changes anything: starting
runs and approving nodes stay on the command line.

**How it works.** The engine appends one row per event to an `events` table as
the run goes. `fvs serve` (a separate process; SQLite in WAL mode lets it read
while `run-pr` writes) serves them. The browser polls about once a second for
events after the last id it has. On a `graph_changed` event it fetches
`api/graph` again; it never rebuilds the graph from events, so the graph has
one source of truth. A push stream (SSE) can replace polling later without
changing anything else. Events are for a person watching: they never go into
an agent's folder, and answer-key results never appear in them.

**API** (all under `/api`, JSON, camelCase):
- `GET /events?after=<id>&limit=<n>` -> `{ run, events: Event[], lastId }`.
  Oldest first; `after` defaults to 0, `limit` to 500 (at most 2000).
  `lastId` is the newest event id the engine has for the run (larger than the
  last returned id when `limit` cut the batch short). `run` names the run, so a
  client sees when `serve` was restarted on another run.
- `GET /status` -> `{ run, active, prs, lastEventId }`:
  - `active`: `{ pr, stage, round, since }` from a PR's `run_started` to its `run_finished`, else `null`. Between stages it keeps the stage last started; `stage` is `null` before the first one;
    `since` is when this round of the stage started;
  - `prs`: `[{ pr, status, startedAt, finishedAt, wallSeconds, usd }]`, with
    `status` one of `running`, `admitted`, `failed`, `error`.
- `GET /graph` as before.

**Event** = `{ id, pr, at, kind, data }`. `at` is an ISO time. `pr` is null
only for events not about one PR. Kinds and their `data`:

| kind | data |
|---|---|
| `run_started` | `{ variant, model }`; one PR's run (`run-pr`) starting |
| `stage_started` | `{ stage, round }`; stage is `model`, `specs`, `proofs` or `admission`; sent again for each feedback round |
| `agent_text` | `{ stage, round, text }`, the agent's words, at most 1000 characters |
| `agent_tool` | `{ stage, round, tool, target }`, e.g. `Edit` and a file path, or `Bash` and the command |
| `agent_tool_result` | `{ stage, round, tool, ok, preview }`, preview at most 600 characters |
| `agent_call_finished` | `{ stage, round, seconds, usd, cacheHit }` |
| `check_finished` | `{ stage, round, check, seconds, ok, failCount, fails }`, check = `model`, `reprove`, `specs` or `proofs` (admission runs several), fails = the first 20 FAIL lines |
| `drafts_updated` | `{ stage, round, check, drafts }` after a specs or proofs check. A specs check gives each draft `{ name, level, covers, doc, bounded }`, bounded `ok`, `cex` or `unchecked`; a proofs check gives `{ name, proof }`, proof `proved`, `refuted` or `none`. The browser merges them by name: these are the PR's drafts before it is admitted |
| `model_refuted` | `{ drafts }`: the proofs agent proved these drafts false, so the model agent gets the runs to check the model against the code |
| `gate_layer` | `{ stage, layer, name, on, verdict, reason }`, six per admission, layers 1 to 6 in order, just before admission's `stage_finished`. `on` is false for a layer turned off (its verdict is still recorded). verdict `pass`, `flag` or `reject`; layer 6's is the review level `light`, `standard` or `sign-off`. Layer 2 adds `changes: [{ old, new, change, verdict, reason }]`, one per spec change, and its own verdict is the worst of them, with no reason. Layer 6 adds `questions: [{ kind, subject }]`, the sign-off questions (kind `lost_proof` or `surviving_mutants`). verdict `skipped` when the layer did not run: all six when the proposal failed its own checks (with a reason), layers 3 to 6 when layer 1 or 2 blocked the PR (no reason) |
| `stage_finished` | `{ stage, ok }` |
| `graph_changed` | `{ reason }`, `admitted` or `reviewed` |
| `run_finished` | `{ status, seconds, usd, error? }`, status `admitted`, `failed` or `error` |

A cached agent call has no `agent_*` step events, only `agent_call_finished`
with `cacheHit: true`.

## 11. M3: gate layers 1 and 2

From PR 2 on, a PR builds on the locked specs of earlier PRs.

**Stages.** model, then **reprove** (gate layer 1, only when there are locked
specs), then specs, then proofs (only when there are new drafts), then
admission. The re-proving agent writes `Graph/Proofs/PR<k>.lean` with
`<name>_V<k>` (or `<name>_V<k>_false`) for every locked spec; the proofs agent
later adds to the same file. A locked spec proved false goes back to the model
agent once, like a draft proved false. The specs agent is told what re-proving
found before it drafts anything.

**Where a locked spec's statement lives.** A locked spec is draft `index` of
`Graph.PR<pr>.drafts`; every check states it as
`(Graph.PR<pr>.drafts[index]'(by decide)).spec`, so an agent can't restate it.
The engine writes the list into the workspace as `ref/locked.json` for the
check tool; its own checks read the database.

**Declaring a change.** A locked spec can't be edited. A draft with
`replaces := some "<name>"` replaces one; `Graph.PR<k>.removals` removes
some; `Graph.PR<k>.kind` says refactor, optimization or feature. For a
replacement the proofs file holds `<new>_strengthens : Fvs.Implies Toolq.WF new
old`, or `<new>_weakens`, its negation, usually by `Fvs.Implies.refutes` with
one well-formed trace.

**The decision** (`fvs-pipeline/src/gate.rs`, pure and unit-tested):
- Layer 1 rejects a locked spec the new model breaks (a proof of `_false`, or a
  kernel-confirmed bounded counterexample) that no declared change covers,
  and a refactor or optimization that changes an external locked spec (even
  one the new model breaks: a refactor can't declare a promise away). It
  flags locked specs only checked on small runs.
- Layer 2: add and strengthen pass; weaken (including "no strengthening proof
  found") and remove are flagged for sign-off, and rejected if they name no
  ticket requirement.
- `--gate-off 1,2` switches layers off for the ablation: an off layer is still
  computed and logged (`gate_log.enabled = 0`) but never blocks.

**What is recorded.** Each locked spec's result on the new model goes in
`proof_history`, not as an edge (an edge from a later model to an earlier spec
would point backwards). Changes go in `spec_changes`, each layer's verdict in
`gate_log`, and the summary in `gate_attempts`, which the explorer shows. A
blocked PR is closed with findings for the broken specs and admits nothing;
the graph repo is reset to the last admitted PR, and the PR's files stay in
its workspace.

**Review.** `fvs review` shows a replacement next to the locked spec it
replaces and whether it is a strengthening or a weakening. Approving it
retires the old spec (`superseded`, with `superseded_by`); approving a removal
retires the spec with no successor.

**Runs (`full-4`, PR 2 and 3).**
- PR 2 (split into modules): all 5 locked specs re-proved, kind refactor, no
  new specs, gate passed. $0.87, 8 minutes. Answer key clean.
- PR 3 (worker pool), first try: `startsInOrder` is false with 2 workers, the
  PR declared no change, and the gate blocked it. The answer key was clean, so
  this was a false alarm. The cause was the benchmark's tickets: the ledger's
  G2 says "with one worker", but no ticket said so, and PR 3's R2 said every
  earlier promise still holds. I read `ground_truth/` to find this (the
  engine never does); the benchmark's author fixed `tickets/pr03.md` (new R3)
  and `tickets/pr06.md` (same gap), and PR 3 was re-run from scratch.
- PR 3, second try: `startsInOrderOneWorker` replaces `startsInOrder` as a
  weakening justified by R3, flagged and approved at review; 3 new specs
  (`callsWithinPool`, `takenInOrder`, `takenOnce`), all proved. $11.52,
  55 minutes. Answer key clean.

**Not in M3**, and still to do:
- **M4 itself** (from the brief): gate layers 3 to 6 (intent alignment,
  behavior on examples, blast radius, routing), then PRs 4 to 8.
- **Two smaller items**, which fit into M4 but aren't its main part:
  - the "new model behaves like the old one" lemma, which the brief puts in
    the draft step (for example, PR 3 with one worker acts like PR 2);
  - a Lean proof that every run of a model is well-formed (`WF`). A
    strengthening proof only covers well-formed traces, and today `WF` is
    checked on small runs only.

## 12. M4: gate layers 3 to 6

The run order from PR 2 on: model → re-prove (layer 1) → **mutants** → specs →
proofs → admission, which runs every check again, then **back-translation
and checklist** (layer 3), and the gate decision for all six layers.

**Layer 3, intent alignment** (`fvs-pipeline/src/intent.rs`). Two agent calls,
each in its own folder, with no check tool:
1. Back-translation. The folder has the spec files of every PR so far with
   all comments, `doc`, `reason` and `requirement` strings and `covers` tags
   removed, plus the fixed event vocabulary and spec library. The agent writes
   what each new spec requires in plain English. It never sees the ticket.
2. Checklist. The folder has the ticket, each new draft (doc, tags, and its
   back-translation), the locked specs with how each fared on the new model,
   and the removals. The agent writes `alignment.json`: per spec, whether the
   doc matches the Lean and whether it promises more than the ticket asks;
   per requirement, `yes`, `partly`, `no` or `n/a`.

A mismatch, a requirement not fully covered, or a spec beyond the ticket is a
flag. Layer 3 never blocks: its findings are judgments by a model, so they
send the PR to a closer review. A step that doesn't finish is itself a flag.
The back-translation and the flags are added to each spec node's checks.

**Layer 4, behavior on examples.**
- The specs check already requires a good example that is a model run and a
  bad example for each draft. New: at least one bad example must be a
  well-formed trace. A spec that only rejects impossible traces promises
  nothing. This is how we check that a spec's conditions can actually occur;
  it checks well-formed traces, not runs of the model.
- **Model mutants.** After re-proving, a separate agent writes 2 or 3 mutants
  of the new model (`Fvs.Mutant`: the same model with a different `step`),
  each a plausible bug in this PR's diff, before any draft exists.
  `fvs check mutants` requires each to build and keep the events well-formed.
  The specs check runs each mutant against this PR's drafts, then the locked
  specs, stopping at the first that rejects it (budget 100,000 per search).
  Specs that don't hold on the model itself are left out: drafts the model
  breaks, and locked specs this PR replaces or removes. A mutant no spec
  rejects is fed back to the specs agent like a failure. If it remains at
  admission, layer 4 flags it.
- A draft the model breaks on a kernel-checked run is a bug in the code. The
  gate records `bug_found` at layer 4, writes a finding with the run, and
  doesn't admit the PR (as for PR 4's first commit).

**Layer 5, blast radius:** for each changed locked spec, every node that
depends on it through edges. Any dependent is a flag; 3 or more need
sign-off. In toolq specs are rarely used to prove other facts, so this is
usually empty.

**Layer 6, route:** one review level, stored in `pr_runs.risk`.
- `sign-off`: a declared weakening or removal, or a change with 3 or more
  dependents. The reviewer approves a weakening by typing the requirement
  that justifies it.
- `standard`: anything flagged by layers 1 to 5. That includes a
  strengthening when the model's runs aren't proved well-formed.
- `light`: add-only, aligned with the ticket, every mutant rejected.

`--gate-off 3,4,...` switches any layer off for the ablation. An off layer is
still computed and logged, but never blocks or raises the level. With
layer 6 off, every PR gets `standard`.

**Facts about the model** (in the re-prove stage, optional):
- `wf_V<k>` proves every run is well-formed. Without it a strengthening is
  flagged, since `Implies WF` only covers well-formed traces.
- `preserves_V<k>` proves that where `oldSetting` holds, every run of the new
  model is a run of the previous one with the same events and the same
  completeness. It becomes a lemma node (`preservation`), with an edge from
  each of the two models.

The library has `Fvs.Model.RefinesOn`, the simulation rule `refinesOn_of_sim`
(and `stuck_eq` for its last condition), and `satisfies_of_refinesOn`. In
`docs/Mailbox.lean`, a second mailbox version inherits the first one's proof
this way. Both facts are checked by statement, like spec theorems.
`oldSetting` must hold on at least one config, or the bounded checks never
test the old setting.

**Limits.**
- Layer 3's verdicts come from a model, and are only as good as its reading.
- Layer 4's mutants are written by a model too. A mutant that behaves like
  the correct code survives every spec; the specs agent can say so, but the
  flag stays for the reviewer.
- Mutants differ from the benchmark's code mutants (M5). These are bugs in
  the Lean model, used to check that the spec set has teeth before
  admission.

**Check speed.** The PR 4 run with the bug spent 19.5 of its 21 minutes in
Lean checks. Each bounded run was a separate search, one spec at a time, in
the `#eval` interpreter, on one core. Now:
- `boundedManyWithin` checks every spec in one search. It visits runs in the
  same order, so each spec gets the same counterexample as its own search.
- `parMap` runs configs (and mutant/config pairs) on separate threads.
- The five searching checks (`check::NATIVE`) are compiled: the engine turns
  each script's `#eval` lines into a `main`, and the lakefile has a
  `lean_exe` for each.

On PR 4's workspace, with identical reports: specs check 335 s to 13 s,
mutants 152 s to 7 s, re-prove 109 s to 14 s, model 30 s to 11 s.

## 13. M5: eval harness

Everything here is on the eval side: it may read `ground_truth/`, and its
agents work in `~/.fvs-work/eval-side/`, away from the engine's folders.

**Forks.** A mutant of PR k must meet the graph as it stood after PR k - 1,
and must not touch the run it came from. `fvs checkpoint` saves a run's
database right after a PR is reviewed (`runs/<eval>/checkpoints/<run>/after-prNN.db`).
`fvs fork` copies a checkpoint into its own eval folder: the database
(trimmed to PR k), the graph repo at tag `pr-k`, its own agent folders.

A fork replays the original run's agent calls from the cache when its inputs
are the same. The workspace lakefile names the run folder, so the cache key
hashes a fork's files as if its run folder were the original's
(`AgentReq::key_alias`).

**Mutant runs** (`fvs eval-mutant --pr k --variant m0k-1`). Fork after PR
k - 1, run PR k on the mutated code, then:
- blocked or a kernel-checked bug: caught at that layer;
- admitted: the simulated reviewer reviews it, and a rejection counts as
  caught at review;
- the guarantee's reference spec is checked on the engine's model of the
  mutated code. For a miss, this says why: `model_lost_bug` (the model
  doesn't show the bug), `spec_too_weak` (it does, and no spec caught it), or
  `gate_let_through` (it does, and a declared weakening was signed off).

`correct` and `bug-first-commit` are variants too. Results go to
`mutant_results`.

**Simulated reviewer** (`fvs sim-review`). An agent that sees the ledger
(what is in force after PR k, and what PR k may replace), the ticket and the
waiting items. It approves an item only if it matches the ledger: a spec may
be more detailed than the ledger, but must not promise what the ledger
contradicts; a weakening or removal may only drop what no guarantee in force
still promises.

**Baselines.**
- Property tests (`fvs run-tests`, `fvs eval-tests`). Each PR an agent
  writes Hypothesis tests from the ticket and the code, adding to the
  previous PR's suite. It may run them with `engine/bin/fvs-pytest`. Scoring
  runs the suite on the correct code and on every variant, up to 3 times;
  one failing run decides it. Results go to `test_results`. On PR 1 it
  caught all 3 harmful mutants and passed the harmless one, for $0.22.
- Specs from scratch: `eval-mutant --condition specs_from_scratch` forks
  from an empty graph for every PR, with the gate off.
- Graph without the gate: `eval-mutant --condition graph_no_gate` on a run
  made with every layer off. Without the gate nothing blocks, so both count
  as caught what any layer rejected; the gate log keeps that even for a
  layer switched off.

**Naive baselines** (`fvs naive --pr k --variant m0k-1 --mode review|lean`).
One agent call per variant decides whether the PR should be merged or
stopped, with none of the engine: no pipeline, checks, graph or gate. In
`review` mode it gets the tickets of PRs 1 to k, the variant's code at PR k
and the PR's diff, and may run any command except git, including Python with
pytest and Hypothesis ($5 budget). In `lean` mode it also gets what the
engine's agents get for Lean, with an empty graph and no locked specs: the
Fvs library, the vocabulary, CONVENTIONS.md, Mailbox.lean and a lakefile, and
runs Lean only through `engine/bin/fvs-lean` (6 GB cap; $15 budget). It never
sees the ledger, the mutants or other variants: the session runs under
`sandbox-exec`, unable to read the fvs checkout or other agents' folders, and
its folder name doesn't name the variant. It writes `verdict.json` (stop or
merge, and why); a missing or unreadable verdict counts as merge. Scoring:
the variant's guarantee is read from the ledger as in `eval-mutant`, and
`stopped` is a stop decision; a stop on a harmful variant is a catch, on
correct or harmless code a false alarm. For `lean`, the .lean files, whether
they build and which theorems use `sorry` are recorded, not scored. Results
go to `naive_results`.

**Gate ablation** (`fvs ablate --pr k --operator weaken [--gate-off 3]`).
Replay PR k in a fork from the cache, and just before admission let an
eval-side agent rewrite the accepted proposal with one operator from
`spec_mutations.md` (`Engine::inject`; the engine finds the files changed
and nothing else). The gate then judges the rewrite. Results go to
`ablation_results`, with the blocking layer, the layers that flagged it, the
review level, and the simulated reviewer's verdict.

**Report** (`fvs report --eval m2 [--runs full-4]`). One table per metric:
bug catching per PR and per guarantee, silent weakenings, the ablation by
operator and layer plus how the legitimate changes (PRs 3, 6, 8) were routed,
cost and reuse per PR, and the naive baselines' stop rates and cost.
`report.md`, and `report.html` with the chart.
Graph hit rate is facts reused (locked specs that still hold, assumptions
used) divided by facts needed (those plus the PR's new specs).

**Cost.** A mutant run costs about what the PR costs ($13 for `m05-1`),
since every agent stage reruns on the new code. One repeat of the full
condition is then about 8 PRs plus 31 variants: roughly $130 + $400. Three
conditions with Lean and three repeats each come to several thousand
dollars; the property-test baseline is a few dollars. An ablation replays
from the cache and costs the rewrite and layer 3 (about $1).

**M4 run results** (run `full-4`, PRs 4 to 8, reviewed as `claude-for-danielfang`):

| PR | outcome | review level | notes |
|---|---|---|---|
| 4, buggy first commit | bug found, layer 4 | - | kernel-checked run of the race; the bounded search stopped at 300,000 states first |
| 4 | admitted | sign-off | replaced two locked specs that were stronger than G1 and G3 |
| 5 | admitted | standard | layer 3: specs assume batch size 1 by default (ticket: 4) |
| 6 | admitted | sign-off | G2 to G2', 3 declared weakenings; `startsByPriorityOneWorker` checks only a task's first start |
| 7 | admitted | sign-off | 5 declared weakenings the ticket doesn't ask for; all 3 G6 mutants survived; the simulated reviewer rejected `attemptsAndGroupResults` (drops G4) |
| 8 | blocked, layer 1 | - | see below |

PR 8 is a false block. In PR 8's code, `submit_group([])` after shutdown
raises, but the empty group's future was already set. The locked
`submitAndGroupAnswered` says a raise means a rejection, so the model breaks
it. The ticket says submits may now fail, but the specs agent declared no
change to that spec, and nothing feeds the block back to it. Fix: give the
specs agent one round with the broken locked spec and its run, so it can
declare a change (which then goes to sign-off).

**First ablation batch: what it shows.** Every block came from the proposal
failing its own checks, never from a gate layer: after a weakening the
spec's own bad examples hold, after `scope_creep` the model breaks the
stronger draft, and after `drop` the draft still names the deleted proof.
These can't be switched off, so the runs with one layer off say nothing. Also,
each fork made its own rewrite, so the runs aren't the same change. To fix:
- one rewrite per PR and operator, reused for every layer switched off;
- the rewriter keeps the proposal passing its own checks (updates or
  deletes examples and proof references), as an author would;
- report "failed its own checks" as its own row, not as layer 1 or 4.

The two `drop` runs that removed a re-proof cleanly were admitted (PR 4 at
sign-off, PR 5 at standard) and approved: a locked spec that loses its proof
should need sign-off and show in review.

**Protocol 4 (2026-11-04).** Changes since the first batch:
- A locked spec proved on the previous model must be proved, refuted, or
  broken on a bounded run. Otherwise the engine retries the old proof with
  the model renamed (if it goes through, the check fails), and the proofs
  file must give a `-- left out: <name>: <why>` reason. Before this, the
  re-prove agent silently skipped proofs on correct code and the lost-proof
  questions were noise.
- A review rejection counts as a catch only when it rejects a spec the
  rewrite targeted (named in its change note). Before this, vacuous at PR 4
  "counted" because of an unrelated surviving mutant.
- The simulated reviewer sees the flags of the switched-on layers on each
  item.

| case | all layers on | layer whose removal loses the catch |
|---|---|---|
| drop, PR 4 | blocked, own checks | none |
| drop, PR 5 | lost-proof question rejected | 1 |
| vacuous, PR 4 | rejected after layer 3's flag | 3 |
| scope_creep, PR 4 | bug found, layer 4 | 4 |
| refactor_edit, PR 5 | blocked, layer 1 | none (review still rejects) |
| weaken, PR 3 | blocked, layer 1 (edited PR 1's file) | 1 |
| weaken, PR 6 | missed | caught only with layer 2 off |

Weaken at PR 6 (`<` to `≤`, dropping first-in-first-out among equal
priorities) was flagged correctly by layer 3 in all 5 runs; the reviewer
approved 4 times and rejected once on the same flag. One reviewer sample per
case can't measure this.

**Open, not built.** The system aims at the least human work, so a layer's
finding should be settled by the engine where it can, not passed to sign-off:
- a layer 3 "doc and Lean disagree" finding: send it back to the specs agent
  to fix, and re-check, before any review;
- a lost proof with a reason: have a separate agent try the proof once more
  before asking anyone;
- sample the simulated reviewer several times per case and report a rate.

## 14. M6: the eval on the dev set (2026-11-10 to 11-13)

One repeat of each condition on all 39 versions of `toolq-bench`: 8 correct
PRs, 8 harmless mutants, 23 harmful variants (22 mutants and PR 4's buggy
first commit). Opus 5.5 everywhere. Report: `runs/m2/report.md`, section 0.

**Conditions.**
- *Full engine* (`full-5`): graph and gate.
- *Graph without gate* (`nogate-0`): every layer computed, none blocks.
- *Specs from scratch* (`scratch-0`): each PR from an empty graph, no gate.
- *Specs from scratch with gate* (`scratch-gate-0`): the same with the gate
  on. Only layers 3, 4 and 6 have anything to check without a graph.
- *AI reviewer* (`naive-review-0`): one agent with the tickets, code, diff and
  Python decides stop or merge. None of our engine.
- *AI agent with Lean* (`naive-lean-0`): the same plus Lean and our library
  (`lean/Fvs`), free to use them as it likes. No pipeline, checks, graph or
  gate.

**Scoring, the same for all.** *Stopped*: the PR did not get in. *Alarm*:
stopped, or some layer would reject it (computed even when off). Before
2026-11-12 the conditions without a gate counted only layer alarms and missed
blocks by the checks every proposal must pass; 5 `nogate-0` rows were
rescored (each row's details say what it was).

| condition | harmful stopped | harmful with an alarm | correct or harmless stopped | agent cost |
|---|---|---|---|---|
| full engine | 23 / 23 | 23 / 23 | 5 / 16 | $335 + $99 chain |
| graph without gate | 5 / 23 | 23 / 23 | 0 / 16 | $85 (replay) |
| specs from scratch, no gate | 0 / 23 | 20 / 23 | 0 / 16 | $595 |
| specs from scratch with gate | 9 / 9 run (about 20 / 23 from the logged layers) | | 2 / 7 run | $137, partial |
| AI reviewer | 23 / 23 | | 6 / 16 | $3 |
| AI agent with Lean | 21 / 23 | | 3 / 16 | $20, plus 5 runs that hit the 1-hour limit (no verdict, scored merge) |

**What it shows.**
- The gate turns alarms into stops: without it, 18 of 23 harmful variants got
  in with an alarm in their log.
- The graph adds catches late: specs written from scratch missed `m07-1`,
  `m07-2` and `m08-2`, which the locked specs of earlier PRs catch.
- **A plain AI reviewer matches the engine on this benchmark** for about
  1/150 of the cost. An audit of its 39 runs found no cheating: no reads
  outside its folder, no hint words in what it saw, and it ran the code every
  time (for PR 4's first commit it wrote a two-thread race script).
- The false alarms come from the simulated reviewer (full engine) and from
  the naive agents arguing that correct PRs 5, 7 and 8 break earlier tickets'
  promises. Some may be real (see the PR 8 behavior change in section 12).
  `m05-h` (`take_batch` takes k + 1 tasks where the ticket says "up to b")
  was stopped by every condition and may be mislabeled harmless.

**Why the dev set can't tell the engine from a reviewer.** `toolq` is 217
lines of library code at PR 8, and the benchmark (code, tickets, mutants,
answer key) was written with the same model the agents run on. Its bugs are
small local edits that show in the diff and fail when the code runs. It does
not test what the engine is built for: bugs that appear only in rare
interleavings, promises from earlier PRs that a ticket doesn't restate, and
keeping proofs across many PRs. The dev set did its job (the pipeline works
end to end); the comparison needs the test set (section 15).

**Lessons kept.**
- Replays across engine versions miss the agent cache, because the key covers
  the engine's own check files in `.fvs/`. `nogate-1` and `scratch-gate-0`
  spent $167 on that before stopping.
- A check that runs Lean on a file must build its imports first; a cached
  agent answer doesn't build them (fixed in `Pkg::eval`).
- Specs from scratch costs more than the full engine ($15 against $8 per
  variant): every PR rebuilds the model, specs and proofs.

## 15. Proposal: the test set

The engine has to beat the two naive baselines on bugs people actually wrote
and reviewers actually missed.

**What a case is.** A real change to a real concurrent library, where a bug
went in and was fixed later, with: the code before and after the change, the
change's description (issue or PR text, as written), the later fix, and a
statement of what broke. The fix is the answer key; the agents never see it.

**Selection rules.**
1. *Concurrency.* Threads, locks, futures, queues or async code, where the bug
   shows only in some interleavings or under load.
2. *Missed in review.* The bug passed the project's own tests and review; the
   fix came in a later change.
3. *Not in the model's memory.* Prefer fixes after the model's training
   cutoff (June 2026), or from less-known projects. Check each case: give the
   AI reviewer only the issue title and ask it to name the fix; drop the case
   if it can.
4. *A history, not one change.* Several consecutive changes to the same
   module, so locked specs from earlier changes matter.
5. *Small enough to model.* The module involved fits in a few hundred lines.

**Where to look.** Python concurrency code with public history: CPython's
`concurrent.futures`, `queue` and `asyncio` (well known, so use only fixes
after the cutoff), and task-queue and pool libraries such as Celery, RQ,
Dramatiq, Huey, `trio`, `anyio`, and the connection pools in `httpx` and
`aiohttp`. Find candidates from closed issues and fixes labeled race,
deadlock, hang or thread safety.

**Controls.** For each case also run the code before the bug (correct), and
a harmless change near the same code, to measure false alarms the same way
as on the dev set.

**Size and cost.** Start with 10 cases from 2 or 3 projects. On the dev set a
case cost about $8 to $15 in the full engine, $0.10 in the AI reviewer and
about $1 in the AI agent with Lean, so 10 cases in all six conditions is
roughly $300 to $400.

**Who writes the answer key.** Not the model. A person reads each fix and
writes the one-sentence statement of what broke, so the answer key doesn't
share the agents' assumptions.
