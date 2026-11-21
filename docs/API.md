# Graph API and live view

`fvs serve --eval E --run R` serves the Spec Graph Explorer at `/` and the API
under `/api` (JSON, camelCase). The graph (`engine/crates/fvs-store/src/export.rs`) holds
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

## Live view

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
