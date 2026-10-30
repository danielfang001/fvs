# Engine brief: a self-growing spec graph for verifying PRs

## Background (you have no prior context, so read this first)

AI can now write machine-checked proofs in Lean, so the hard part of verifying
code is moving from "is the proof valid?" to "is the spec right?". When code
changes through pull requests, an AI agent that updates specs can quietly
weaken or drop old guarantees just to make a proof go through.

This project builds an **engine** that keeps a growing **spec graph** of Lean
facts about a codebase and updates it one PR at a time, with a **gate** that
stops bad spec changes. A separate frontend (Spec Graph Explorer) visualizes
the graph; its JSON format is in that repo's `docs/schema.md`, and this engine
must serve the same format.

**Research question.** When code evolves through PRs, does growing specs from
an audited, locked graph, behind a gate that requires old guarantees to be
preserved, catch more bugs and silently weaken fewer guarantees than writing
specs from scratch or writing property tests, at an acceptable cost?

## Core concepts

- **Node kinds**
  - **axiom**: assumed, never proved (standard library behavior, e.g. a mutex makes its body atomic).
  - **model**: a Lean description of the system at one version (states and steps). Each PR that changes behavior adds a new model version; old versions stay.
  - **lemma**: a proved helper fact. A **preservation lemma** proves the new model behaves like the old one in the old setting (e.g. "with one worker, the pool behaves like the single-worker queue").
  - **spec**: a requirement a human audits. **External** specs are promises to callers; **internal** specs are safety rules of the design.
- **Edges**: "A is used to prove B". Separately, **proof history** records each locked spec being re-proved on each new model version.
- **Locked**: once a spec is audited, agents can reuse it but never edit or delete it. Changing or weakening a locked spec requires an explicit spec change request that a human approves, justified by the ticket.
- **Demand-driven growth**: nodes are added only when a PR needs them. Nothing is built speculatively.
- **Model, not code**: the engine verifies a Lean model of the system's behavior, not the code line by line. Nothing proves the model matches the code; record which files and commit each model describes, and treat that gap as a known limitation.

## Pipeline for one PR

Input: the repo at the PR's tag and the previous tag, the diff, and the ticket.

1. **Ingest.** Check out both versions, compute the diff, read the ticket and split it into numbered requirements.
2. **Retrieve.** Map the changed files and functions to the graph: which model version, specs and lemmas they touch.
3. **Update the model.** The agent writes model v_k in Lean from the code. Models must be **executable** (decidable steps over finite states for small parameters) so they can be bounded-checked.
4. **Re-prove locked specs** on the new model (gate layer 1). The result tells you whether a spec change is needed at all, and which specs need attention.
5. **Draft.** Classify the PR (refactor, optimization, feature) from the ticket and diff. Apply a hazard checklist (duplication, loss, deadlock, starvation, ordering) to the new states and steps only. Reuse spec patterns from the graph. Produce 3 to 5 candidate specs, each tagged with the requirement or hazard it covers. Also produce a preservation lemma relating v_k to v_{k-1}.
6. **Sharpen with examples.** Generate small scenarios from the ticket as concrete Lean traces on the executable model: good runs must satisfy the spec, bad runs must violate it. Feed failures back to the drafter.
7. **Prove.** If a proof fails, run a bounded check (enumerate all traces of a small instance, e.g. 2 workers and 3 tasks) to look for a counterexample. A counterexample on the model is either a **code bug** (report it on the PR with the trace) or a **spec that is too strong**. The agent must never weaken a spec just to get a proof through; a weaker version goes back through the gate as a declared weakening.
8. **Gate** (below).
9. **Human review.** Only new spec statements, and declared changes to locked specs, go to a person. Show the statement, its doc comment, and the good and bad examples. Record decisions and minutes spent.
10. **Admit.** Write nodes, edges, proof history and the gate log to the database.

## The gate

Each layer is cheap, catches something different, and passes only what is left to the next. Every layer can be switched off for the ablation.

1. **Forced to change?** Re-prove every locked spec on the new model unchanged. If all prove and the PR only adds internal state, external specs must not change: any edit to one is rejected. New internal specs about new state are allowed.
2. **Spec diff type.** For every edited spec, use Lean to classify the change: add, strengthen (new implies old), weaken (cannot prove new implies old), or remove. Weaken and remove are only allowed as declared spec change requests.
3. **Intent alignment.** (a) Back-translation: a second model translates each new spec into English without seeing the ticket; compare with the ticket. (b) Requirement checklist: every ticket requirement maps to a spec clause, and every clause maps to a requirement. Flags unmet requirements and scope creep.
4. **Behavior on examples.** Good scenarios satisfy the spec, bad scenarios violate it, hypotheses are satisfiable (non-vacuous), and model mutants of the new feature are rejected.
5. **Blast radius.** Count everything that depends on a changed spec. A bigger radius raises the review bar.
6. **Route.** Combine into a risk level: add-only, aligned, small radius means a light review; a declared weakening or removal needs explicit sign-off with the ticket requirement that justifies it.

Plus soundness hygiene on every proof: `#print axioms` shows only allowed axioms, no `sorry`, no `native_decide`, no redefined notation.

## Architecture

- **Orchestration in Rust** (`tokio`, `reqwest`, `sqlx`). Call model APIs over plain HTTP with retries, rate limiting, a response cache keyed on the full request, and token and dollar accounting on every call.
- **Lean 4** for all reasoning about specs, driven through a pool of Lean REPL processes (the community `repl` project) using JSON over stdin/stdout. Start without Mathlib; add it only if a proof needs it.
- **Postgres** for the graph, runs, gate logs, reviews and costs. Lean files live in git as the source of truth; the database is an index over them.
- **HTTP API** serving the graph in the frontend's JSON format: `GET /graph?upTo=<pr>`, `GET /nodes/:id`, `GET /prs`, `GET /prs/:id`, `POST /reviews/:node` (approve or reject).
- **CLI** for `ingest`, `run-pr`, `review`, `eval`, `report`.
- Log every prompt, response, Lean call and gate decision with the run id, so any result can be traced and replayed.

## Evaluation

### Data

- **Dev set: `toolq-bench`** (provided). Read its README first. 8 PRs of a small tool-call queue, a guarantee ledger (G1 to G7), 30 mutants with the guarantee each breaks (8 harmless), one real bug pair, oracle tests, and spec mutation operators.
- **Test set: to be decided.** A real single-file history, for example `ThreadPoolExecutor` in the CPython repository. Do not look at it until the engine works on the dev set, and freeze the engine before running it.

**Hold-out rule:** the engine and baselines read only `repo/` and `tickets/`. Only the eval harness reads `ground_truth/` and `versions/`. Enforce this in code (the engine's file access is restricted to those paths), not just by convention. When running PR k, give the engine a clone that contains history only up to PR k's tag and tickets only up to PR k, so it cannot see later commits (PR 4's fix commit, for example, describes the bug).

### Conditions

- **B1, property tests:** an agent writes Hypothesis tests from the ticket and code. This is what industry does today.
- **B2, specs from scratch:** an agent writes Lean specs each PR, with no graph and no gate.
- **B3, graph without gate:** graph retrieval and reuse, but new specs are admitted without gate checks.
- **Full:** graph and gate.

All conditions get the same models, the same budget per PR, and the same inputs. Run each condition 3 times and report the mean and range.

### Metrics

1. **Bug catching.** For each harmful mutant of PR k, run the condition on PR k with the mutated code (the engine regenerates the model from that code). Caught means a locked spec fails to re-prove, a bounded check finds a counterexample, or the gate rejects the change. Report the catch rate per PR and per guarantee, whether the PR 4 bug pair's first commit is caught, and false alarms on the correct code and harmless mutants. Score B1 by running its tests against the same mutants.
2. **Silent weakening.** After each PR, a guarantee is covered if the condition catches at least one mutant that breaks it. Losing coverage of a guarantee the ledger does not allow to change is a silent weakening. Report the count per condition.
3. **Gate ablation.** Apply each operator from `spec_mutations.md` to accepted proposals, rerun the gate, and record which layer catches it. Also run with each layer switched off. For the legitimate changes (PR 6, PR 8), report how often the gate routes them to a human versus wrongly blocking or silently accepting them.
4. **Cost and reuse.** Tokens, dollars, Lean CPU-seconds, attempts, and human review lines and minutes per PR. Graph hit rate per PR (facts reused divided by facts needed).

**Human review during automated runs** uses a simulated reviewer that approves a statement if and only if it matches the ledger, standing in for a careful human; the metric is how much gets routed to review. Do one manual pass of the Full condition yourself to measure real minutes.

### Output

`report` produces one table per metric across conditions, a chart of catch rate and cost per PR across the sequence, and the gate ablation table (operator × layer).

## Milestones

Work in this order. Stop after each milestone and summarize before continuing.

- **M0. Skeleton.** Rust workspace, Lean project, REPL pool, LLM client with cache and cost accounting, Postgres schema and migrations, hold-out enforcement.
- **M1. Graph store and API.** Store nodes, edges, proof history, gate logs; serve the frontend JSON format. Seed axioms.
- **M2. One PR end to end.** Run PR 1 of toolq: model, drafts, examples, proofs, review CLI, admission. No gate yet.
- **M3. Gate layers 1 and 2.** Re-proving locked specs and spec diff classification. Run PRs 2 and 3; the refactor must leave specs unchanged.
- **M4. Remaining gate layers and routing.** Run PRs 4 to 8, including the bug in PR 4's first commit and the legitimate changes in PRs 6 and 8.
- **M5. Eval harness.** Mutant runs, baselines B1 to B3, spec mutation injection, simulated reviewer, metrics and report.
- **M6. Dev set results.** Full report on toolq. Then freeze the engine before any test set work.

## How to work

- Start by reading this brief and `toolq-bench/README.md`, then propose the repository layout, the Postgres schema and the Lean model conventions (how states, steps, traces and specs are written) before writing much code. Wait for approval if anything here looks wrong or ambiguous.
- Prefer the simplest thing that makes the next milestone measurable. Liveness properties (e.g. "eventually resolves") may start as bounded checks and be upgraded to proofs later; record which is which.
- Commit in small, logical steps on a branch per milestone. Do not push.
- Never edit anything under `toolq-bench/ground_truth/` or `toolq-bench/versions/` to make a result look better.
