# fvs: a growing graph of locked Lean specs for checking PRs

## 1. What this is

AI agents can now write Lean proofs that a machine checks. That moves the hard
question from "is the proof valid?" to "is the spec right?". When code changes
through pull requests, an agent that updates the specs can make a proof go
through by quietly weakening the spec. Example: a spec says tasks start in the
order they were submitted, a PR breaks that order, the agent rewrites the spec
to "every task starts eventually", and the proof passes.

fvs keeps a graph of Lean facts about one codebase and grows it one PR at a
time. A person reviews each new spec once, and then it is locked. Every later
PR must re-prove every locked spec on a new Lean model of the code, or declare
a change that a person approves by naming the ticket requirement that
justifies it. A gate with six layers decides whether a PR gets in and how
closely a person has to look.

**Research question** (`ENGINE_BRIEF.md`): when code evolves through PRs, does
growing specs from an audited, locked graph, behind a gate that requires old
guarantees to be preserved, catch more bugs and silently weaken fewer
guarantees than writing specs from scratch or writing property tests, at an
acceptable cost?

**Short answer from the dev set.** The full engine stopped all 23 harmful
changes. So did one AI agent given the tickets, the code and the diff, for $3
against $335. The engine's measurable advantages were fewer false stops from
its own checks, and evidence a person can check (a Lean counterexample, a
locked spec that fails). Sections 7 and 8 give the numbers and explain why
this benchmark can't show more.

**Departures from the brief.** SQLite in WAL mode instead of Postgres (one
laptop; `fvs serve` reads while a run writes). Agents (`claude -p`, Opus 5.5)
in confined folders instead of HTTP model calls, so they can edit files and
run the check tool. Specs are written over events, never over a model's
state, so a locked spec can be re-proved unchanged on every later model. No
Lean `axiom` declarations: assumptions are graph nodes, and proofs may use
only `propext`, `Classical.choice` and `Quot.sound`. Lean 4.34.1, no Mathlib.

## 2. How it works

### One PR through the engine

`fvs run-pr --eval E --run R --pr N`:

1. **Snapshot.** A fresh git repo with only the tags up to PR N, the tickets up
   to PR N, and the event vocabulary as revealed at PR N.
2. **Ingest.** Split the ticket into numbered requirements; add the written
   assumptions this PR may see.
3. **Agent stages**, each in its own folder. An agent may run exactly one
   command, `engine/bin/fvs-check <stage>`. After each stage the engine runs
   the check itself and sends failures back, up to `--rounds` times.
   *model* writes `Graph/V<k>.lean` from the code; *re-prove* (layer 1, from
   PR 2 on) proves or refutes every locked spec on it; *mutants* (a separate
   agent) writes 2 or 3 plausible bugs in the model before any spec exists;
   *specs* writes 3 to 5 drafts tagged with the requirement or hazard they
   cover, with good and bad examples; *proofs* proves them. A spec proved
   false goes back to the model agent once, with the run.
4. **Admission.** Copy the files into the run's graph repo (its own git repo)
   and run every check again; only these results count. Bounded-check
   unproved drafts (depth 14, at most 300,000 run prefixes per config) and
   replay any counterexample in the Lean kernel. Run layer 3, decide all six
   layers, write nodes, edges, proof history and gate log, commit, tag
   `pr-NN`. A blocked PR admits nothing, gets findings, and the graph repo
   is reset.

A draft the model breaks on a kernel-checked run is a bug in the code: the
gate records `bug_found` with the run and doesn't admit the PR. That is how
PR 4's buggy first commit is caught.

Agents learn the rules from `ref/CONVENTIONS.md` and `ref/Mailbox.lean`, a
worked example on a made-up system, so no toolq answer is given away. The
searching checks are compiled to native code and check every spec in one
search; on PR 4 this took the specs check from 335 s to 13 s.

### The gate

| layer | checks | effect |
|---|---|---|
| 1. Forced to change? | every locked spec on the new model | rejects a locked spec the new model breaks (a proof of `<name>_V<k>_false`, or a kernel-checked counterexample) unless a declared change covers it; rejects a refactor or optimization that changes an external locked spec; a lost proof needs sign-off |
| 2. Spec diff | each declared change, in Lean | add and strengthen (a proof of `Fvs.Implies WF new old`) pass; weaken (a refuting trace, or no strengthening proof) and remove need sign-off, and are rejected if they name no ticket requirement |
| 3. Intent | back-translation and requirement checklist | flags only |
| 4. Behavior on examples | examples and model mutants | a mutant no spec rejects needs sign-off; a draft the model breaks is `bug_found` |
| 5. Blast radius | nodes depending on a changed locked spec | any dependent is a flag; 3 or more need sign-off (almost always empty in toolq) |
| 6. Route | layers 1 to 5 | review level `light`, `standard` or `sign-off` |

Before the gate, every proposal must pass its own checks (it builds, passes
the soundness checks, every example behaves as written). These can't be
switched off.

**Lost proofs.** A locked spec proved on the previous model must be proved,
refuted, or broken on a bounded run, or the proofs file must say why not
(`-- left out: <name>: <why>`). The engine first retries the old proof with
the model renamed; if that works, the check fails.

**Layer 3** makes two agent calls, each in its own folder, with no check tool.
The *back-translation* agent sees the spec files of every PR with all
comments, docs, requirement strings and `covers` tags removed, and writes in
plain English what each new spec requires. It never sees the ticket. The
*checklist* agent sees the ticket, each new draft with its back-translation,
and the locked specs with their results; it writes per spec whether the doc
matches the Lean and whether it promises more than the ticket asks, and per
requirement whether it is covered (`yes`, `partly`, `no`, `n/a`). Any
mismatch, gap, extra promise, or unfinished call is a flag. Layer 3 never
blocks, because its findings are a model's judgment.

**Layer 4** also requires, per draft, a good example that is a run of the
model and a bad example that is a well-formed trace: a spec that only rejects
impossible traces promises nothing. Model mutants (`Fvs.Mutant`: the model
with a different `step`) run against the drafts, then the locked specs; a
surviving mutant goes back to the specs agent like a failure.

**Routing.** `sign-off` for the cases the table names (the reviewer approves
a weakening by typing the requirement that justifies it); `standard` for
anything else layers 1 to 5 flagged, including a strengthening on a model
with no proof that its runs are well-formed; `light` otherwise.
`--gate-off 3,4` switches layers off for the ablation: they are still
computed and logged, but never block or raise the level.

### Review and locking

`fvs review` shows each waiting node with its statement, doc and checks, and
records approve or reject and the minutes spent. A replacement is shown next
to the spec it replaces, marked as strengthening or weakening. Approving locks
a node; approving a replacement or removal retires the old spec. Rejecting
blocks a node, and is refused when admitted nodes depend on it. Each model's
`obs` function (which events a step emits) is reviewed too, as an
`observation` node, because a wrong `obs` can make any spec hold.

A locked spec can't be edited: every check states it as
`(Graph.PR<pr>.drafts[index]'(by decide)).spec`, so an agent can't restate it.
A PR declares a change with a draft that has `replaces := some "<name>"`, or
by listing the spec in `Graph.PR<k>.removals`, and states its kind (refactor,
optimization, feature) in `Graph.PR<k>.kind`.

**Agent cache and forks.** Every agent call is cached on its full request, including the folder's files.
`fvs checkpoint` saves a run's database after each reviewed PR; `fvs fork`
copies one into its own eval folder (database trimmed to PR k, graph repo at
tag `pr-k`, its own agent folders). A fork replays the original's agent calls
from the cache when inputs match (`AgentReq::key_alias` hashes its files as if
its folder were the original's). A mutant run of PR k forks after PR k - 1 and
runs PR k on the mutated code.

### Design rules

- **Hold-out: the engine never sees the answer key.** The snapshot has only
  the tags up to the PR, so later commits aren't in its object store. A
  mutant's edits are amended into the PR's commit and the reflog expired; the
  marker file names the PR, never the variant. Engine code opens files only
  through the `Visible` path type, which refuses any root inside
  `toolq-bench/`. Agents get file tools confined to their folder, and `Bash`
  only for the listed check command and read-only commands; no network. In
  runs `full-0` and `full-2`, `git log` from a folder inside the fvs checkout
  printed its commit subjects, so now work folders live in `~/.fvs-work`,
  `GIT_CEILING_DIRECTORIES` is set, and every git command is denied. The
  runner fails a call whose session reports an unlisted tool, and audits
  every transcript.
- **Soundness checks on agent-written Lean** (`fvs-lean/src/hygiene.rs`).
  With comments and strings removed, a file is rejected for `sorry`, `admit`,
  `sorryAx`, `native_decide`, an `axiom`, `opaque`, `unsafe`,
  `implemented_by`, `extern`, new notation, macros or elaborators, `#eval`,
  `IO`, a `set_option` other than `maxHeartbeats`, `maxRecDepth` and
  `match.ignoreUnusedAlts`, or an import off the allow-list. Then
  `#print axioms` runs on every theorem.
- **Memory caps.** Every Lean and cargo job runs under `tools/memcap.py`,
  which kills it and its children at the cap (the naive Lean agent: 4 GB).
  Parallel lanes' caps must sum below the laptop's 24 GB.
- **Timing.** Every PR run, agent call and Lean check records its times;
  durations count only time the machine was awake.

## 3. The Lean side

`lean/docs/CONVENTIONS.md` has the full rules; the library is `lean/Fvs`.

**Models.** A model (`Fvs.Model X I`) is a closed system: the callers are part
of it. It has a config, a state, labeled steps, `step` (`none` when a step is
not enabled), `candidates` (steps to try when enumerating) and `obs`. Python
maps to steps like this:
- one step per region that holds a lock;
- one step per statement outside a lock that touches shared state (in PR 4's
  buggy commit, `requeue(task)` and `task.attempts += 1` run outside the
  lock, so they are two steps, and the bug lives between them);
- a tool call's result is a nondeterministic choice (`finish ok`, `finish exc`);
- callers' actions (submit, cancel, shutdown) are steps limited by the config,
  so every config has finitely many states.

A model's doc comment names the files, commit, lines per step, and
assumptions it relies on. Nothing proves the model matches the code.

**`complete`.** Each model proves that `candidates` lists every step `step`
accepts. The bounded checker only tries `candidates`, while a proof covers
every step. In run `full-3`, `cancel 0` acted on task 1 (`0 - 1 = 0` in
Lean), `candidates` offered only `cancel 1` and `cancel 2`, and bounded checks
passed two false specs. Steps that take an id must refuse ids that name
nothing.

**Events, in two tiers.** Tier 1 (`ext`) is what a caller sees; external
specs use only these. Every run starts with `created settings` (constructor
arguments, defaults included), so a spec can say "with one worker". Tier 2
(`impl`) is implementation events (`taken`, `released`, `requeued`) for
internal specs. The vocabulary (`toolq-bench/interface/Toolq/Events.lean`)
and the predicate `WF` are written by a person and fixed for the benchmark,
so the engine's models and the held-out reference specs share types. A line
ending in `-- @since N` is hidden from the engine before PR N. Events record
attempts, including calls Python rejects (a second `set_result`). `WF`: one
`created`, first; each task submitted at most once; no event about a task
before its submit.

**Specs.** `Fvs.Spec E` is a decidable predicate on (event list, run is
complete).

| kind | written as | example |
|---|---|---|
| invariant | ignores "complete" | a task is held by at most one worker |
| trace | property of the event list | resolved at most once; started in submission order |
| terminal | `complete = true → ...` | once nothing more can happen, every accepted task is resolved |

`M.Satisfies S` (every run of every valid config satisfies `S`) is proved
with `Model.satisfies_of_inv` from an invariant on (state, events so far).
`Fvs.Implies WF new old` compares specs on well-formed traces; a model may
prove `wf_V<k>` so that comparison applies to it. `M.bounded S config depth`
enumerates every run up to `depth`; finding nothing is "bounded ok", never a
proof, and a counterexample is confirmed by the kernel through
`Witness.refutes ... (by decide)`.

**"V5 behaves like V4".** A model may prove `preserves_V<k>`: where an old
setting holds (for example one worker), every run of the new model is a run
of the old one with the same events. Through `satisfies_of_refinesOn` this
one proof carries every earlier proof across. It becomes a `preservation`
lemma. No model managed to prove it in the dev-set run (section 10).

## 4. Database

SQLite, one file per eval run (`runs/<eval>/fvs.db`), schema in
`engine/crates/fvs-store/migrations/`. sqlx checksums migration files, so they
are never edited once run; changes go in a new migration.

| table | one row per |
|---|---|
| `runs`, `pr_runs` | engine run (condition, engine commit, config); PR in a run (variant, times, review level `risk`) |
| `requirements` | ticket requirement |
| `nodes` | `axiom` (written assumption), `model`, `observation`, `lemma`, `spec` |
| `model_sources` | file a model describes, with commit and step-to-lines map |
| `edges` | "`dst` depends on `src`": `proves`, `assumes`, `observes` |
| `proof_history` | locked spec re-proved or bounded-checked on a later model |
| `spec_changes` | add, strengthen, weaken, remove or unchanged; declared or not; justifying requirement |
| `gate_attempts`, `gate_log` | gate attempt per PR; each layer's verdict |
| `reviews`, `findings`, `examples`, `pr_reuse` | review decisions; bugs and blocks; example results; nodes a PR reused |
| `llm_calls`, `lean_calls` | every agent call and Lean job, with cost, time and log path |
| `events` | live view event log |
| `answer_key_checks`, `mutant_results`, `naive_results`, `test_results`, `ablation_results` | eval side (section 6) |

Blast radius follows all three edge kinds, so a changed assumption reaches
every model that relies on it and every spec proved on those models.

Code: `engine/crates/` holds `fvs-core` (`Visible`), `fvs-store`, `fvs-lean`
(REPL pool, soundness checks), `fvs-llm` (agent runner, cache, audit),
`fvs-eval` (the only crate that reads `ground_truth/`), `fvs-pipeline`,
`fvs-api` and `fvs-cli`. Each run in `runs/` (not in git) has `snapshot/`,
`graph/` (one commit per PR) and `logs/`.

## 5. Graph API and live view

`fvs serve --eval E --run R` serves the Spec Graph Explorer at `/` and the API
under `/api` (JSON, camelCase). The graph (`fvs-store/src/export.rs`) holds
correct-code PR runs only, so mutant runs never show.

- `GET /graph?upTo=<pr>` → `{ graph: { nodes, edges, prs, proofHistory }, meta }`
- `GET /nodes/{id}` → the node, its dependencies, dependents and proof records
- `GET /prs`, `GET /prs/{n}`
- `POST /reviews/{id}`: approve locks, reject blocks; 409 if admitted nodes
  depend on the node.

`tools/validate_graph.ts` runs the frontend's `validate()` on an export
(`fvs export --out graph.json`); inserting an edge checks the same rules.

**Nodes.**

| field | meaning |
|---|---|
| `id` | the Lean name, stable across PRs |
| `kind` | `axiom`, `model`, `observation`, `lemma`, `spec` |
| `status` | axiom → `assumed`; proved model or lemma → `proven`; locked spec → `audited`; waiting for review → `pending_audit`; rejected → `blocked` with `blockedReason`. Drafts aren't exported. A replaced spec stays `audited`, with a `superseded` result |
| `preservation` | lemmas relating model v_k to v_(k-1) |
| `doc`, `docProvenance` | doc comment and who wrote it |
| `lean` | Lean text without its leading `/-- ... -/` comment (already in `doc`) |
| `codeRef` | from `model_sources` |
| `checks` | check sentences in the engine's wording (kept until the explorer stops reading them) |
| `results` | the same checks as data (below) |

Seed assumptions (`toolq-bench/interface/assumptions.yaml`) each have a
`since` PR and are hidden before it. PR `type` includes `refactor`.

**Edges.** Stored edges (`proves`, `assumes`, `observes`) are served as "used
to prove". Three more link PRs; they are built at export, not stored, and are
not dependencies: `next_version` (model v(n-1) to vn); `replaces` (a locked
spec to the spec a later PR replaced it with, with `change` and `pr`);
`reproves` (a later model to an earlier PR's locked spec, from
`proof_history`, with `result` and `pr`; one per model and spec).

**Check results.** `results` are parsed from the stored check sentences
(`fvs-store/src/results.rs`), so old runs get them without a rerun. Each has a
`check` name and fields:

| `check` | fields | from the sentence |
|---|---|---|
| `examples` | `passed`, `failed` (always 0: a failing example stops admission), `examples` (left out when unreadable) | "4 examples behave as expected." |
| `bounded` | `model` (of the PR that added the spec), `depth` (14), `limit` (300,000 per config), `configs` | "Bounded check only, not proved: ..." |
| `proof` | `axioms`; `theorem` when named | "'Graph.Proofs.x_V1' depends on axioms: [...]"; "Proved; depends only on Lean's standard axioms." gives the three standard axioms, no theorem |
| `covers` | `requirements` (`R2`), `hazards` (`loss`) | "Covers R2, hazard:loss." |
| `well_formed` | `proved`, `theorem` or null, `configs` (left out when none) | "Every run is well-formed (...)", "Well-formed on small runs only; ...", "WF holds on bounded runs: ..."; one per model |
| `type_checks` | none | "type-checks" |
| `describes` | `files`, `commit` | "Describes a.py at pr01. Not proven to match the code." |
| `intent` | `ok`, `reason` ("" when ok) | "Intent check: ..." per problem; "Intent check: nothing found." |
| `back_translation` | `text` | "Back-translation (...): ..." |
| `counterexample` | `kernelChecked`, `theorem` or null, `configs` | a rejected spec's "kernel-checked ..." or "NOT kernel-confirmed ..." |
| `superseded` | `by` (node id) | added at export for a replaced spec |
| `other` | `kind`, `text` | any other sentence, so nothing is lost |

"Waiting for a person's audit." and "Written modeling assumption. Not
proven." give no result; status and kind already say it.

*Intent:* layer 3 runs on every new spec of a PR that passes layers 1 and 2,
even when switched off. A spec gets `{ ok: false, reason }` per problem the
checklist names, else `{ ok: true, reason: "" }`. No `intent` result when the
PR has no layer 3 row (runs `full-0` to `full-3`; PRs 1 to 3 and 8 of
`full-4`) or one of the two agents didn't finish.

*Configs:* `{ inputs, counterexample, states, complete }`. `inputs` is the
model's `Config` by field name, in declared order (names differ per version).
Nat, Bool and lists become JSON numbers, bools and arrays; `none` is null,
`some 2` is 2; anything else stays a string. `counterexample` is a list of
model steps (`"Graph.V5.Step.take 1"`) or null. `states` is how many run
prefixes the search tried; `complete: false` means it hit the limit first.
`proofHistory` entries keep `bound` and add `configs`, read the same way.

*Examples:* each item is `{ good, note, passed, run }`. `good`: the spec must
hold on the run (false: must reject it). `note`: from
`Graph/Examples/PR<k>.lean`. `passed`: it did. `run`: a model run
`{ model, config, steps }`, or an event list `{ events, complete }` with
events written without the `ext`/`impl` wrapper or namespaces
(`callEnded 1 1 .ok`, `resolved 2 (.value 1)`). `taken`, `released` and
`requeued` are internal; the rest are caller-visible. The first event,
`created [...]` (often `C` in examples files), stays because some specs read
limits from it. The list comes from a small Lean program
(`fvs-pipeline/src/examples.rs`) that evaluates `Graph.PR<k>.examples`, since
examples are built with helper functions. Admission stores it; for older
runs, export runs it once on a rebuilt copy of the graph repo.

### Live view

The engine appends one row per event to `events`; `fvs serve` reads them
while `run-pr` writes. The browser polls about once a second for events after
its last id, and on `graph_changed` fetches `/api/graph` again (it never
builds the graph from events). Events never go into an agent's folder and
never include answer-key results.

- `GET /events?after=<id>&limit=<n>` → `{ run, events, lastId }`, oldest
  first; `after` defaults to 0, `limit` to 500 (at most 2000). `lastId` is the
  engine's newest id for the run (larger than the last returned when `limit`
  cut the batch). `run` lets a client notice `serve` restarted on another run.
- `GET /status` → `{ run, active, prs, lastEventId }`. `active` is
  `{ pr, stage, round, since }` from `run_started` to `run_finished`, else
  null; between stages it keeps the last stage, `stage` is null before the
  first, `since` is when this round started. `prs` is
  `[{ pr, status, startedAt, finishedAt, wallSeconds, usd }]`, status
  `running`, `admitted`, `failed` or `error`.

An event is `{ id, pr, at, kind, data }`: `at` an ISO time, `pr` null only for
events not about one PR.

| kind | data |
|---|---|
| `run_started` | `{ variant, model }` |
| `stage_started` | `{ stage, round }`; stage `model`, `specs`, `proofs` or `admission`; again each feedback round |
| `agent_text` | `{ stage, round, text }`, at most 1000 characters |
| `agent_tool` | `{ stage, round, tool, target }`, e.g. `Edit` and a path, `Bash` and the command |
| `agent_tool_result` | `{ stage, round, tool, ok, preview }`, preview at most 600 characters |
| `agent_call_finished` | `{ stage, round, seconds, usd, cacheHit }`; a cached call sends only this |
| `check_finished` | `{ stage, round, check, seconds, ok, failCount, fails }`; check `model`, `reprove`, `specs` or `proofs`; `fails` the first 20 FAIL lines |
| `drafts_updated` | `{ stage, round, check, drafts }`. After specs: `{ name, level, covers, doc, bounded }`, bounded `ok`, `cex` or `unchecked`. After proofs: `{ name, proof }`, proof `proved`, `refuted` or `none`. Merge by name; drafts before admission |
| `model_refuted` | `{ drafts }` proved false, sent back to the model agent |
| `gate_layer` | `{ stage, layer, name, on, verdict, reason }`, six per admission in order, before admission's `stage_finished`. `on` false for a switched-off layer. Verdict `pass`, `flag`, `reject`; layer 6: `light`, `standard`, `sign-off`. Layer 2 adds `changes: [{ old, new, change, verdict, reason }]`, its verdict the worst of them, no reason. Layer 6 adds `questions: [{ kind, subject }]`, kind `lost_proof` or `surviving_mutants`. `skipped`: all six when the proposal failed its own checks (with a reason), layers 3 to 6 when layer 1 or 2 blocked |
| `stage_finished` | `{ stage, ok }` |
| `graph_changed` | `{ reason }`, `admitted` or `reviewed` |
| `run_finished` | `{ status, seconds, usd, error? }`, status `admitted`, `failed` or `error` |

## 6. Evaluation method

**The benchmark.** `toolq-bench` (see its README) is a made-up Python library,
a queue that runs an AI agent's tool calls on worker threads, with 8 PRs plus
PR 9. It has a guarantee ledger (G1 to G7, plus the allowed replacements G1'
and G2' and internal forms of G2, G2' and G7: 12 entries), mutants with the
guarantee each breaks, one harmless mutant per PR, PR 4's real bug pair, and
oracle tests. Code, tickets, mutants and answer key were all written with the
same model the agents run on.

**The answer key** is the 12 entries as Lean reference specs in
`toolq-bench/ground_truth/reference/`, frozen by tag (now
`reference-frozen-v3`). Before any result for a PR is scored, `fvs
answer-key-check` bounded-checks every reference spec in force on the
engine's model of the correct code; a violation means the model or the key
is wrong, and the scorer refuses until it is fixed. A missed harmful mutant
is labeled `model_lost_bug` (the engine's model doesn't show the bug),
`spec_too_weak` (it does, no spec rejects it) or `gate_let_through` (a
declared weakening was signed off).

**Conditions.** Opus 5.5 everywhere, one repeat each.

| condition | what it gets |
|---|---|
| full engine | graph and gate |
| graph without gate | graph; every layer computed, none blocks |
| specs from scratch | an empty graph each PR; no gate |
| specs from scratch with gate | the same, gate on (only layers 3, 4 and 6 have anything to check) |
| property tests | an agent writes Hypothesis tests from ticket and code, adding to the last suite; run on each variant |
| AI reviewer | one agent with the tickets of PRs 1 to k, the variant's code and the diff; may run anything except git ($5 budget); answers stop or merge |
| AI agent with Lean | the same plus our Lean library, vocabulary, conventions, an empty graph and `engine/bin/fvs-lean` ($15, 1 hour); free to use them or not |

The two AI agents run under `sandbox-exec`, unable to read the fvs checkout or
other agents' folders; their folder name doesn't name the variant. A missing
verdict counts as merge.

**Scoring, the same for all.** *Stopped*: the PR did not get in (blocked, bug
found, rejected at review, or the agent said stop). *Alarm*: stopped, or some
layer would reject it (computed even when off). A stop on a harmful variant
is a catch; on correct or harmless code it is a false stop.

**Simulated reviewer.** An agent that sees the ledger, the ticket, the
waiting items and the flags of the switched-on layers, and approves an item
only if it matches the ledger. It stands in for a careful person. One sample
per item.

**Gate ablation** (`fvs ablate --pr k --operator weaken --gate-off 3`).
Replay PR k from the cache; before admission an eval-side agent rewrites the
accepted proposal with one operator from `spec_mutations.md`, fixing examples
and proof references so it still passes its own checks. The same rewrite is
reused for every layer switched off, and a review rejection counts only if it
rejects the targeted spec. Earlier batches let each fork make its own rewrite
and let rewrites fail their own checks, so switching a layer off showed
nothing.

## 7. Results

### Dev set (PRs 1 to 8)

39 versions: 8 correct PRs, 8 harmless mutants, 23 harmful variants (22
mutants and PR 4's buggy first commit). Source: `runs/m2/report.md`, section 0.

| condition | harmful stopped | harmful with an alarm | correct or harmless stopped | agent cost |
|---|---|---|---|---|
| full engine | 23 / 23 | 23 / 23 | 5 / 16 | $335, plus $99 for the chain of correct PRs |
| graph without gate | 5 / 23 | 23 / 23 | 0 / 16 | $85 (replay) |
| specs from scratch | 0 / 23 | 20 / 23 | 0 / 16 | $595 |
| specs from scratch with gate | 9 / 9 run (about 20 / 23 from the logged layers) | 9 / 9 run | 2 / 7 run | $137, stopped early |
| property tests | 22 / 23 (missed PR 4's buggy commit) | | 1 / 16 | $3 |
| AI reviewer | 23 / 23 | | 6 / 16 | $3 |
| AI agent with Lean | 21 / 23 | | 3 / 16 | $20; 5 runs hit the 1-hour limit and scored merge (21 / 22 of finished harmful runs) |

- The gate turns alarms into stops: without it, 18 of 23 harmful variants got
  in with an alarm in their log.
- The graph adds catches in later PRs: specs from scratch missed `m07-1`,
  `m07-2` and `m08-2`, which locked specs from earlier PRs catch.
- No condition silently weakened a guarantee.

**Where the false stops come from.** The engine's own checks stopped all 23
harmful variants (11 `bug_found` at layer 4, 2 blocked at layer 1, 10 failing
their own checks) and 1 of the 16 correct or harmless versions: `m05-h`, where
`take_batch` takes k + 1 tasks while the ticket says "up to b". Every
condition stopped `m05-h`, so it may be mislabeled harmless. The other 4 false
stops (correct PRs 5, 6 and 7, and `m07-h`) came from the simulated reviewer.
The AI reviewer's 6 false stops were correct PRs 5, 7 and 8 and their
harmless mutants; its reasons, and the Lean agent's, argue that these PRs
break earlier tickets' promises. Some may be real (section 9, PR 8).

**Gate ablation.** One case per operator and PR:

| case | all layers on | switching off this layer loses the catch |
|---|---|---|
| drop a re-proof, PR 4 | blocked by its own checks | none |
| drop a re-proof, PR 5 | rejected at review (lost-proof question) | 1 |
| vacuous spec, PR 4 | rejected at review after layer 3's flag | 3 |
| scope creep, PR 4 | `bug_found`, layer 4 | 4 |
| edit an external spec in a refactor, PR 5 | blocked, layer 1 | none (review still rejects) |
| weaken, PR 3 | blocked, layer 1 | 1 |
| weaken, PR 6 | missed | (caught only in the run with layer 2 off) |

Switching off layer 1, 3 or 4 each lost a catch no other layer made;
switching off layer 2 or 6 lost none. The PR 6 miss changes `<` to `≤`,
dropping first-in-first-out among equal priorities. Layer 3 flagged it
correctly in all 5 runs; the simulated reviewer approved 4 times and rejected
once on the same flag. One reviewer sample per case can't measure this.

**Cheating audit.** All 39 AI reviewer runs were read: no reads outside its
folder, no hint words in what it saw, and it ran the code every time (for PR
4's buggy commit it wrote a two-thread race script).

### PR 9: hidden concurrency bugs

The dev set's bugs show in the diff and fail when the code runs. PR 9 tests
bugs that don't. It is an optimization (wake fewer workers, take locks less
often) with no change a caller can see. The model wrote 12 harmful variants;
each is proven real by a forcing test that drives its bad interleaving and
by a seeded interleaving explorer, under which the correct PR 9 survives 3000
seeds. No plain 10-second stress run at Python's default thread switch
interval catches any. Two (`m09-10`, `m09-11`) are not scored: they only log
an `InvalidStateError`, and G6 still holds as written.

Both AI agents ran first, as a filter: a bug they missed would go to the
engine. They stopped all 9 scored bugs they reached, by reading the diff
(typical reason: "reads `waiting = len(self._heap)` before taking the lock,
then reuses that stale value"), so no bug survived for the engine. Both
merged the correct PR 9; the AI reviewer merged the harmless `m09-h1` to
`m09-h3`. `m09-12` and the Lean agent's harmless runs are pending.

<!-- PR9-FINAL -->

## 8. What the results mean

On code this size, written by the same model, a strong AI agent with the code
and the diff catches what the engine catches, for about 1% of the cost:
- `toolq` is 217 lines of library code at PR 8; an agent can read all of it.
- The bugs are small local edits. They show in the diff, and most fail when
  the code runs. Even PR 9's bugs are visible to a reader who asks what
  happens between two lines.
- The code, tickets, mutants and answer key were written by the same model
  the agents run on, so its idea of a bug is theirs.

What the engine measurably adds:
- **Precision.** Its own checks stopped 1 of 16 correct or harmless versions
  (and that one may be mislabeled), against 6 for the AI reviewer.
- **Checkable evidence.** A stop comes with a kernel-checked run of the model
  or a locked spec that fails, not a paragraph a person must trust.
- **A lasting record** of which guarantees hold at each PR, which changed, and
  who approved each change.

The dev set can't show whether the graph catches what an agent misses: bugs
that appear only in rare interleavings and aren't obvious from the diff,
promises from early PRs that a later ticket doesn't restate, and proofs kept
across many PRs. That needs the test set.

## 9. Lessons from building it

- **The agent cache key covers the engine's check files** (`.fvs/` in each
  folder), so replays across engine versions miss the cache. `nogate-1` and
  `scratch-gate-0` spent $167 that way before being stopped.
- **A check that runs Lean on a file must build its imports first.** A cached
  agent answer doesn't build them (fixed in `Pkg::eval`).
- **Specs from scratch cost more than the full engine**, about $15 against $8
  per variant, because every PR rebuilds the model, specs and proofs.
- **Tickets hold intent, not detail.** PR 3 was first blocked because the
  ledger's G2 says "with one worker" and no ticket did; the tickets for PRs 3
  and 6 were fixed and PR 3 rerun. Locked specs carry the detail a ticket
  leaves out.
- **The engine found a behavior change the bench's author missed.** In PR 8,
  `submit_group([])` after shutdown raises although the empty group's future
  was already set. The locked spec `submitAndGroupAnswered` says a raise means
  a rejection, so the gate blocked PR 8 in run `full-4`. The ticket says
  submits may now fail but doesn't declare this case.
- **Memory.** One run froze the laptop at 80 GB. Every Lean and cargo job now
  has a cap, and parallel lanes' caps must sum below the laptop's 24 GB.

## 10. Next

### The test set

The engine has to beat the two AI agents on bugs people wrote and reviewers
missed. **A case** is a real change to a concurrent library where a bug went
in and was fixed later: the code before and after, the change's description
as written, and the later fix. A person, not the model, reads the fix and
writes one sentence saying what broke; that is the answer key, and agents
never see it.

**Selection rules.**
1. Concurrency (threads, locks, futures, queues, async), with a bug that shows
   only in some interleavings or under load.
2. Missed in review: it passed the project's tests and review.
3. Not in the model's memory: prefer fixes after the training cutoff (June
   2026) or from less-known projects. Check: give the AI reviewer only the
   issue title; drop the case if it can name the fix.
4. A history of several changes to the same module, so earlier locked specs
   matter.
5. A few hundred lines, small enough to model.

Where to look: CPython's `concurrent.futures`, `queue` and `asyncio` (fixes
after the cutoff only), Celery, RQ, Dramatiq, Huey, `trio`, `anyio`, and the
connection pools in `httpx` and `aiohttp`, via closed issues labeled race,
deadlock, hang or thread safety. For each case also run the code before the
bug and a harmless nearby change, to measure false stops. Start with 10 cases
from 2 or 3 projects: at dev-set prices ($8 to $15 per case for the full
engine, $0.10 for the AI reviewer, about $1 for the AI agent with Lean) that
is roughly $300 to $400 for all conditions.

### Open items

- **Re-prove only what a change breaks.** Re-proving is about $8 of a $13 to
  $20 PR run. Retry each old proof mechanically first and call the agent only
  for the ones that break; find out why `preserves_V<k>` never succeeded.
  Details in `TODO.md`.
- **Settle layer 3 findings with agents before sign-off.** Send a "doc and
  Lean disagree" finding back to the specs agent and re-check; have a second
  agent retry a lost proof once before asking a person.
- **Sample the simulated reviewer** several times per case and report a rate.
- **G7's reference spec counts a retried task as not yet started.** PR 8's
  code counts it as waiting, so correct PR 8 or PR 9 code can raise
  `QueueFull` with fewer than `max_pending` unstarted tasks waiting
  (`max_pending=1`, a retry waiting, then a submit), which the reference spec
  reads as a violation. The ledger ("accepted tasks not yet started") and
  ticket 8 ("calls already waiting") disagree here. Settling it needs
  approval and a refreeze.
- **The answer-key check must finish its configs.** It tries only the configs
  the engine's agent wrote and gives up on large ones after 300,000 runs; on
  PR 1 of `full-2`, the config behind a false alarm was unfinished. Every
  model should include one smallest config, and "passed but unfinished"
  should not count as clean.
- **`Events.lean` names a held-out file** in a comment the engine can read.
  Removing it needs a refreeze.
