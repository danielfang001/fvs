# How to write models, specs, examples and proofs

You are adding to a graph of Lean facts about a codebase, one pull request at
a time. `ref/project.yaml` says what the code is; `<Ns>` below is its
`namespace`. Read this file, `ref/Fvs/*.lean` (the library),
`ref/<Ns>/Events.lean` and `ref/<Ns>/WF.lean` (the event vocabulary and the
well-formedness rule; both are fixed and you can't change them),
`ref/assumptions.yaml` (written modeling assumptions), and `ref/Mailbox.lean`
(a small worked example of every file shape below, on a made-up system).

All Lean files you write go under `Graph/`. Check your work with the check
command given in your task. Don't stop until it reports no `FAIL`.

## Lean rules (the check rejects files that break them)

- No `sorry`, `admit`, `native_decide`, `axiom`, `opaque`, `unsafe`,
  `implemented_by`, `extern`, no new notation, macros or elaborators, no
  `#eval`, no `IO`.
- `set_option` only for `maxHeartbeats`, `maxRecDepth`, `match.ignoreUnusedAlts`.
- Imports only from `Fvs`, `<Ns>` and `Graph`.
- A `match` on event types (`<Ns>.Ext`, `<Ns>.Impl`, ...) must end with a
  `_` case; files with such matches start with
  `set_option match.ignoreUnusedAlts true`.
- `meta` is a Lean keyword: the metadata is called `modelMeta`.

## The model: `Graph/V<k>.lean`, namespace `Graph.V<k>`

A model is a closed system: the code and its callers. Every action is a
labeled step. In concurrent code (`concurrent: true` in `ref/project.yaml`),
each thread or task that can interleave (workers, callers) is part of the
state.

- `structure Config` (deriving `Repr`): the small numbers that bound a run,
  such as how many tasks callers submit, plus every constructor argument the
  code has.
- `structure State`, `inductive Step` (deriving `DecidableEq, Repr`).
- `def model : Fvs.Model <Ns>.Ext <Ns>.Impl`, with `step` returning `none`
  when a step is not enabled, `candidates` listing every step that might be
  enabled, `complete` proving that list misses nothing (below), `initObs`
  emitting `created` with every setting the version has and its effective
  value (if the vocabulary has such an event), and `obs` emitting events.
- `def modelMeta : Fvs.ModelMeta`: the files and tag it describes; for each
  step constructor, the line ranges it covers; the assumption ids it relies on.
- `def configs : List Config`: two or three small configs for bounded checks.
  For example, 2 workers and 3 tasks, or 3 calls with one failing.
- Put `-- @obs begin` before `obs` (and `initObs` if it is separate) and
  `-- @obs end` after. A person audits that part.

**Ids in steps.** A step that names a task, caller, worker or shutdown call
by number must refuse every number that doesn't name one: for task ids
(which start at 1), `step` returns `none` unless `1 ≤ t` and `t` is below the
next id. Never look an id up as `xs.getD (t - 1)` without that guard: `0 - 1`
is `0` in Lean, so `cancel 0` would act on task 1.

**`complete`: `candidates` misses no step.** The field is
`∀ c s st s', step c s st = some s' → st ∈ candidates c s`, for every state,
not only states a run can reach. The bounded checker only tries
`candidates`, but a proof must cover every step `step` accepts, so without
this a model can pass every bounded check and still make a true-looking spec
unprovable. With the id rule above the proof is usually short: split on the
step, and for a step with an id, use its guard to show the id is in the
list. `ref/Mailbox.lean` has one.

**Which code is one step** is set by `ref/assumptions.yaml`. In toolq, a
threaded Python library, it is: one step per stretch of code that holds a
lock (from acquiring it, or returning from `wait`, to the next `wait` or
release); one step per statement outside a lock that touches shared state
(`x.a += 1` is two: a read, then a write); an outside call's result is a
choice, one step for each of `ok`, `exc`, `baseExc`. In code without
threads, a public call is usually one step, split only where the code calls
out to something whose result it can't control.

**Model the code as it is, not as it should be.** If the code has a bug, the
model must have it too. Don't fix, simplify or "clean up" behavior. In
concurrent code, if two statements can be interleaved by another thread,
they must be separate steps in the model.

**Events** (see `Events.lean` for exactly which code point emits each one):
events record attempts, including calls the code rejects. Ids and attempt
numbers are the model's own counts, not the code's counters.

## Specs: `Graph/Specs/PR<k>.lean`

A spec is an `Fvs.Spec` over events, never over a model's state, so it can be
re-proved unchanged on later model versions:

- external specs use only caller-visible events: write them over
  `<Ns>.Ext` and lift with `Fvs.Spec.ofExt`;
- internal specs may also use `<Ns>.Impl` events.

Kinds: an invariant (holds at every point of a run), a trace property, or a
terminal property (`complete = true → ...`: what must hold once nothing more
can happen). Specs must be decidable; computed `Bool` checks
(`holds evs done := f evs done = true`) are the easiest.

Each spec is its own `def <name> : Fvs.Spec <Ns>.Event` in namespace
`Graph.Specs`, with a `/-- ... -/` doc comment of one plain-English sentence.
Later PRs reuse locked specs by these names, so pick clear ones. Then, in
namespace `Graph.PR<k>` (two digits, e.g. `Graph.PR01`):

```lean
def drafts : List (Fvs.Draft <Ns>.Event) := [
  { name := "<name>", level := .external, covers := ["R1"], doc := "...", spec := <name> }, ...
]
```

`covers` names the ticket requirement (`"R2"`) or the hazard
(`"hazard:duplication"`, `"hazard:loss"`, `"hazard:deadlock"`,
`"hazard:starvation"`, `"hazard:ordering"`) the spec is about.

## Examples: `Graph/Examples/PR<k>.lean`

In namespace `Graph.PR<k>`: `def examples : List (Fvs.Example Graph.V<k>.model)`. Each draft needs at
least one **good** example that is a run of the model (`.model config steps`,
the spec must hold) and at least one **bad** example (the spec must be
violated), usually a hand-written event list (`.trace events complete`)
describing a scenario the ticket rules out. Build them from the ticket.

At least one bad example per draft must be **well-formed** (`ref/<Ns>/WF.lean`):
a run that could happen, which the spec rules out. A spec that only rejects
traces no run can produce (a task resolved before it was submitted) promises
nothing.

## Proofs: `Graph/Proofs/PR<k>.lean`

In namespace `Graph.Proofs`:
`theorem <name>_V<k> : Graph.V<k>.model.Satisfies Graph.Specs.<name>` for
each spec, usually with `Fvs.Model.satisfies_of_inv`: give a predicate on
(state, events so far) that holds at the start, is kept by every step, and
implies the spec. `ref/Mailbox.lean` has a complete one.

State each theorem with the exact term in the draft's `spec` field (for
example `Graph.Specs.<name>.ofExt` when the spec is over caller-visible
events). The check compares the statement with the draft and fails a theorem
whose name matches a draft but whose statement doesn't.

**Never weaken a spec to make a proof go through.** If a spec is false on the
model, prove that instead, and keep it in the file:
`theorem <name>_V<k>_false : ¬ Graph.V<k>.model.Satisfies <the draft's spec> :=
Fvs.Witness.refutes _ _ (<config>) [<steps>] (by decide)`. The engine shows
the run to whoever wrote the model: either the model allows something the
code can't do (then the model is fixed and you try again), or it is a bug in
the code or a spec that is too strong. If you can neither prove nor refute a
spec, leave its theorem out and say so in your final message; the engine then
runs a bounded check.

## Later PRs (PR 2 on)

**The model.** Write `Graph/V<k>.lean` as a new, complete model of the code at
this PR: start from the previous one and change what the diff changes. Don't
import the previous model, and never edit earlier files under `Graph/`.

**Re-proving the locked specs** (`check reprove`). A locked spec is one a
person approved in an earlier PR. Before anything else, prove each one on the
new model in `Graph/Proofs/PR<k>.lean`:
`theorem <name>_V<k> : Graph.V<k>.model.Satisfies <its draft's spec>`, or
refute it with `<name>_V<k>_false`. `ref/locked.json` lists them, with the PR
and draft number each comes from. Put helper lemmas in namespace
`Graph.Proofs.PR<k>` so they don't clash with earlier proof files.

**Changing a locked spec.** You can't edit or redefine one. Its promise stays
in force unless the PR declares a change, justified by a ticket requirement:

- replace it: a draft with a new name and `replaces := some "<locked name>"`,
  whose `covers` names the requirement;
- remove it: an entry in `def removals : List Fvs.Removal` (namespace
  `Graph.PR<k>`), `{ spec := "<locked name>", requirement := "R2", reason := "..." }`.

For each replacement, the proofs file says whether the new spec is stronger:
`theorem <new>_strengthens : Fvs.Implies <Ns>.WF <new spec> <old spec>` (it
implies the old one on every well-formed trace), or else
`theorem <new>_weakens : ¬ Fvs.Implies <Ns>.WF <new spec> <old spec> :=
Fvs.Implies.refutes _ _ _ <events> <complete> (by decide)`. A weakening or a
removal goes to a person for sign-off.

**The kind of PR.** In namespace `Graph.PR<k>`, `def kind : Fvs.PrKind` is
`.refactor` (same behavior, new structure), `.optimization` (same behavior,
faster) or `.feature` (new behavior). A refactor or optimization must keep
every caller-visible promise. Write drafts only for behavior the PR adds; a
refactor may have none (`drafts := []`, `examples := []`). Always define
`removals` (`[]` if none).

**Facts about the model** (optional, recorded; put them in the proofs file):
- `theorem wf_V<k> : Graph.V<k>.model.Satisfies (Fvs.Spec.ofPred <Ns>.WF)`:
  every run is well-formed. A `_strengthens` proof only covers well-formed
  traces, so without this it counts for less.
- `theorem preserves_V<k> : Fvs.Model.RefinesOn Graph.V<k>.model Graph.V<k-1>.model Graph.Proofs.PR<k>.oldSetting`,
  with `def Graph.Proofs.PR<k>.oldSetting : Graph.V<k>.Config → Bool` the
  setting the previous code had (one worker; `fun _ => true` for a refactor):
  there, the new model behaves like the previous one. Prove it with
  `Fvs.Model.refinesOn_of_sim` (relate each new state to an old one, match
  each new step with old steps that emit the same events); `ref/Mailbox.lean`
  has one. Where `oldSetting` is always true, `Fvs.Model.satisfies_of_refinesOn`
  turns each earlier proof into a re-proof. `oldSetting` must hold on at least
  one of `configs`.

**Mutants** (`Graph/Mutants/PR<k>.lean`, namespace `Graph.PR<k>`): `def mutants
: List (Fvs.Mutant Graph.V<k>.model)`, 2 or 3 copies of the model with one
plausible bug each, written by a separate agent before the specs. Each changes
`step`, keeps the events well-formed, and has a one-sentence `note`. The specs
check runs every mutant against the drafts and the locked specs; a mutant no
spec rejects is a bug the specs would let through. Never edit this file from
the specs stage.

**What stops a PR** (the gate): a locked spec the new model breaks with no
declared change (a bug in the code, or a change of promise the PR didn't
declare); a refactor or optimization that changes a caller-visible spec that
still holds; a weakening or removal that names no ticket requirement; a
draft the model breaks on a kernel-checked run (a bug in the code). Other
findings (a requirement no spec covers, a doc that says something the Lean
doesn't, a mutant no spec rejects) don't stop the PR: they send it to a more
careful review.
