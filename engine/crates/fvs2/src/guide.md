# How to work with fvs

fvs keeps a list of promises about a codebase, written in Lean, and checks each
pull request (PR) against them. You keep the Lean files in step with the code;
fvs compiles them, reuses every proof that still compiles, checks every
promise, and decides merge or stop.

The loop:

1. `fvs2 status`: what changed and what to do next.
2. Edit files under `.fvs/lean/Graph/`.
3. `fvs2 check`: compile, reuse old proofs, check promises. Read what broke.
   It can take several minutes: wait for it, never run it in the background.
4. Repeat until status says "Verdict if run now", then stop.

Other commands: `fvs2 show <name>` (a declaration, its last error, what
imports it), `fvs2 promises`, `fvs2 graph` (what each promise rests on),
`fvs2 log`, `fvs2 change <promise> --quote "<ticket sentence>"`.

The project's event vocabulary is in `.fvs/lean/<Ns>/Events.lean` and the
well-formedness rule in `.fvs/lean/<Ns>/WF.lean` (`<Ns>` is the namespace in
`.fvs/lean/project.yaml`). You may add events (each with a doc comment naming
the code that emits it) but never change or remove what is there.

## The event vocabulary (first PR only, if it isn't there yet)

Every promise is a rule about events, so the events are the words promises
can use. Write them once, in `.fvs/lean/<Ns>/Events.lean`:

```lean
import Fvs.Model

/-! # <Ns> events
- `called r`: `handle()` is entered for request r
- `answered r code`: `handle()` returns status `code` for request r
-/

namespace <Ns>

inductive Ext where
  /-- A caller's request r arrives (`handle` entry). -/
  | called (r : Nat) (method : Method) (cred : Cred)
  /-- The reply to request r (`handle` return). -/
  | answered (r : Nat) (status : Nat)
  deriving DecidableEq, Repr

inductive Impl where
  | none
  deriving DecidableEq, Repr

abbrev Event := Fvs.Ev Ext Impl
end <Ns>
```

and in `.fvs/lean/<Ns>/WF.lean` a decidable `def WF (evs : List Event) : Prop`
saying which event lists a run could produce (every answer follows its call,
ids count up from 1), plus `instance : DecidablePred WF`.

- Pick events at the public boundary: what a caller sends and gets back.
  Promises over those survive rewrites of the internals.
- Record attempts, not only successes: an event for every call, including
  ones the code rejects.
- Carry the data a promise is about (the method, whether a credential was
  sent, the status returned). Small types: `Nat` ids, small inductives with
  `deriving DecidableEq, Repr`; no strings a promise compares.
- 5 to 15 constructors. Later PRs may add constructors and cases, never change
  or remove them, and `def WF` never changes after this PR: put its logic in a
  helper function that later PRs can extend with new cases.
- Every `match` on these types ends with a `_` case.

## The files

```
Graph/Model.lean            the model, edited in place every PR
Graph/Inv/<Name>.lean       an invariant, with one lemma per step
Graph/Promises/<Name>.lean  one promise: spec, doc, a run it forbids
Graph/Examples/<Name>.lean  a run of the model the promise allows
Graph/Proofs/<Name>.lean    theorem holds : model.Satisfies spec
```

### The model: `Graph/Model.lean`, namespace `Graph.Model`

A model is a closed system: the code and its callers. Every action is a step.

```lean
import Fvs
import <Ns>.Events

namespace Graph.Model
open Fvs <Ns>

structure Config where      -- small numbers bounding a run, plus the code's settings
  limit : Nat
  deriving DecidableEq, Repr

structure State where
  count : Nat := 0
  deriving DecidableEq, Repr

inductive Step where
  /-- `inc()`: counter.py 8-11 -/
  | inc
  /-- `reset()`: counter.py 13-14 -/
  | reset
  deriving DecidableEq, Repr

def step (c : Config) (s : State) : Step → Option State   -- `none`: not enabled
  | .inc => if s.count < c.limit then some { s with count := s.count + 1 } else none
  | .reset => some { s with count := 0 }

def obs (_ : Config) (s : State) : Step → List Event       -- events a step emits
  | .inc => [.ext (.incremented (s.count + 1))]
  | .reset => [.ext .reset]

def model : Fvs.Model Ext Impl where
  Config := Config
  State := State
  Step := Step
  valid c := c.limit ≤ 10
  init _ := {}
  initObs c := [.ext (.created c.limit)]
  step := step
  candidates _ _ := [.inc, .reset]
  complete := by intro c s st s' _; cases st <;> simp
  obs := obs

/-- Small cases for bounded checks: (config, depth). -/
def checks : List (Config × Nat) := [(⟨2⟩, 6), (⟨3⟩, 8)]
```

fvs needs exactly these names: `Graph.Model.Config`, `Step`, `model`, `checks`.

- **Model the code as it is, not as it should be.** If the code has a bug, the
  model has it too. Never make the model differ from the code to keep a
  promise; a stop is the right outcome when the code is wrong.
- **Edit in place and keep names stable.** Change only what the PR's diff
  changes. Proofs refer to names; renaming a step or a field breaks them.
  Prefer `{ s with field := ... }` over constructing a whole `State`, so adding
  a field doesn't touch other steps.
- **Which code is one step.** Without threads, a public call is usually one
  step, split only where the code calls something whose result it can't
  control (then one step per outcome). With threads (`concurrent: true` in
  project.yaml), each thread that can interleave is part of the state, and
  there is one step per stretch of code that holds a lock, one per statement
  outside a lock that touches shared state (`x.a += 1` is a read, then a
  write), and one per outcome of an outside call.
- **Ids.** A step that names a task, caller or worker by number must refuse a
  number that names none: for ids starting at 1, `step` returns `none` unless
  `1 ≤ t` and `t` is below the next id. `0 - 1 = 0` in Lean, so without the
  guard `cancel 0` acts on task 1.
- **`complete`** says `candidates` misses no step `step` accepts, in every
  state. With the id rule it is usually a split on the step plus the guard.
- **`checks`**: two or three configs small enough to search every run to the
  given depth (2 workers and 3 tasks, depth 10 or so).
  The search tries every step in `candidates` from every state and stops
  after 5 minutes. If `candidates` lists thousands of steps (every header
  combination times every flag), it finishes nothing: keep it to a few dozen
  per state, with configs that pick a few values rather than all of them.

### Promises: `Graph/Promises/<Name>.lean`, namespace `Graph.Promises.<Name>`

```lean
import Fvs.Spec
import <Ns>.WF

namespace Graph.Promises.NeverAbove
open <Ns>

def within (L : Nat) : List Event → Bool
  | [] => true
  | .ext (.incremented n) :: r => decide (n ≤ L) && within L r
  | _ :: r => within L r

/-- The counter never reports a value above the limit it was created with. -/
def spec : Fvs.Spec Event where
  holds evs _ := (match evs with
    | .ext (.created L) :: r => within L r
    | _ => true) = true
  dec _ _ := inferInstance

/-- Forbidden: made with limit 1, then reports 2. -/
def bad : List Event × Bool :=
  ([.ext (.created 1), .ext (.incremented 1), .ext (.incremented 2)], false)
```

- A promise talks only about events, never about the model's state, so it
  stays meaningful when the model changes. Don't import the model.
- `spec`'s doc comment is one plain sentence a person can check against the
  ticket. Write one promise per thing the ticket asks, plus the hazards that
  apply (a task run twice, a task lost, a deadlock, the wrong order).
- `bad` is a well-formed event list (per `WF`) the promise forbids; the
  second part says whether the run is complete. If you can't write one, the
  promise forbids nothing.
- Computed `Bool` checks (`holds evs _ := f evs = true`) are the easiest to
  decide and prove.
- A promise about what callers see uses only `.ext` events
  (`Fvs.Spec.ofExt` lifts a spec over `Ext`).

**Locked promises.** A promise from an earlier PR is locked: its file must not
change. If this PR's ticket really changes what it promises, run
`fvs2 change <Name> --quote "<the ticket sentence that says so>"` first, then
edit or delete its file. Never change a locked promise to make a check pass.

### Examples: `Graph/Examples/<Name>.lean`

```lean
import Graph.Model
namespace Graph.Examples.NeverAbove
open Graph.Model
/-- Limit 2: up to the limit, reset, up again. -/
def good : Config × List Step := (⟨2⟩, [.inc, .inc, .reset, .inc])
```

A run of the model the promise allows, from the ticket's own examples where it
has them. Needed for each new promise.

### Invariants: `Graph/Inv/<Name>.lean`, namespace `Graph.Inv.<Name>`

An invariant is a predicate `P c s evs` on (config, state, events so far) that
holds at the start and is kept by every step. **One lemma per step,** named
exactly like the step's constructor, so a PR that changes one step breaks only
that step's lemma:

```lean
import Fvs.Steps
import Graph.Model
import Graph.Promises.NeverAbove

namespace Graph.Inv.Count
open Fvs <Ns> Graph.Model Graph.Promises

def P (c : Config) (s : State) (evs : List Event) : Prop :=
  ∃ r, evs = .ext (.created c.limit) :: r ∧ s.count ≤ c.limit ∧ NeverAbove.within c.limit r = true

theorem initial : Starts model P := by ...
theorem inc : Keeps model P Step.inc := by
  rintro c s evs s' _ ⟨r, rfl, hle, hw⟩ hs
  simp only [model, step] at hs
  split at hs
  · cases hs; exact ⟨r ++ [.ext (.incremented (s.count + 1))], by simp [model, obs], ...⟩
  · cases hs
theorem reset : Keeps model P Step.reset := by ...
-- a step with arguments: theorem take (w : Nat) : Keeps model P (Step.take w) := ...

def inv : Invariant model where
  P := P
  init := initial
  step := by fvs_steps Graph.Inv.Count
```

`fvs_steps Graph.Inv.Count` combines `Graph.Inv.Count.<constructor>` for every
step; a new step without its lemma fails with "missing step lemma ...". Helper
lemmas about lists go in the same file under other names (not a step's name,
and not `initial`).

When an invariant is only kept where another holds, build it on top:
`def inv : Invariant model := Other.inv.and P initial (by fvs_steps Graph.Inv.Mine)`,
with lemmas stated as `KeepsUnder model Other.inv.P P (Step.x)`. Add a new
invariant for new state rather than widening an old one: widening `P` breaks
every lemma about it.

### Proofs: `Graph/Proofs/<Name>.lean`

```lean
import Graph.Inv.Count
namespace Graph.Proofs.NeverAbove
open Fvs Graph.Model Graph.Promises

theorem holds : model.Satisfies NeverAbove.spec :=
  Model.satisfies_of_invariant model _ Graph.Inv.Count.inv fun c s evs _ h => by
    obtain ⟨r, rfl, _, hw⟩ := h
    exact hw
```

The statement must be exactly `Graph.Model.model.Satisfies Graph.Promises.<Name>.spec`.

## Rules the check enforces

- No `sorry`, `admit`, `native_decide`, `axiom`, `unsafe`, `implemented_by`,
  `extern`. Proofs may use only the standard axioms.
- Don't edit `lakefile.lean`, `lean-toolchain`, `locks.json` or `records/`.
- The interface may only grow, and `def WF` never changes.
- A `match` on event types ends with a `_` case.

## When a promise breaks

`fvs2 check` prints a run that breaks it. Decide which is true:
- the model allows something the code can't do: fix the model to match the
  code and check again;
- the code really does this: it is a bug. Leave the model faithful; the
  verdict will be stop, with the run as evidence;
- the ticket changes this promise on purpose: `fvs2 change`, as above.

## When a proof breaks

Most proofs still compile after a PR; `fvs2 check` lists only the declarations
that failed. Repair those (`fvs2 show <name>` prints the error); don't rewrite
proofs that still compile. If you can't repair an old proof, a promise with no
breaking run in the small cases can still merge, marked "checked on small
cases only".

Every new promise needs a proof. If you can't prove a new promise, check first
whether it is false (`fvs2 check` searches for a breaking run); if it is true
but too hard, say so in your final reply, and the verdict will be unsure.
