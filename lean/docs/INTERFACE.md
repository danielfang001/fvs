# Writing a project's interface

Every model the engine writes says which events a run of the code produces,
and every spec is a rule about those events. The interface is the shared list
of words they use. Get it right once and the rest of the graph builds on it;
get it wrong and specs can't say what matters, or say it about runs that can't
happen.

You write four files under `interface/`:

```text
interface/project.yaml        name, namespace, language, about, source, concurrent
interface/<Ns>/Events.lean    namespace <Ns>: inductive Ext, inductive Impl, abbrev Event := Fvs.Ev Ext Impl
interface/<Ns>/WF.lean        namespace <Ns>: def WF (evs : List Event) : Prop, and a Decidable instance
interface/assumptions.yaml    the rules a model follows about which code is one step
```

and one model, `Graph/V0.lean`, of the code as it is now, following
`ref/CONVENTIONS.md`. The model is there to test the interface: the check runs
it and rejects an interface the code doesn't fit. `ref/example/` is a complete
interface for a small Python task queue (toolq). Copy its shape, not its
events.

## project.yaml

```yaml
name: toolq
namespace: Toolq          # one capitalized Lean identifier, not Fvs/Graph/Lean/Std
language: Python 3.12
about: a small library with a queue that runs tool calls on worker threads
source: [toolq/]          # the paths the models cover
concurrent: true          # threads or tasks whose interleaving changes behavior
```

`about` finishes the sentence "PR 3 of toolq, ...". Set `concurrent: false`
unless interleavings matter; it changes what every later model must include.

## Events.lean

**Pick events at the public boundary.** An `Ext` event is something a caller
can see: a call starting, a call returning and what it returned, a callback
firing. Specs over `Ext` events survive any rewrite of the internals. Keep
`Impl` for the few internal moments a safety property needs to name (toolq's
`taken t w`: which worker got which task). If a property can be stated over
`Ext`, don't add an `Impl` event for it.

**Record attempts, not successes.** Emit an event for every call that tries
to do something, including calls the code rejects. If a second `resolved t`
is emitted when the code resolves twice, a spec can catch the bug; if the
model only emits successes, the bug is invisible.

**Ids and counts are the model's own.** Number tasks, calls and requests 1,
2, 3 in the order the model creates them, never with the code's counters. A
bug in a code counter then can't hide a repeated or lost item.

**Carry the data a promise is about.** If callers are promised "the result
of the last attempt", the result event needs the attempt number. If they are
promised "settings take effect", the creation event carries every setting
with its effective value. Ask of each requirement: which event would show it
broken?

**Say exactly which code emits each event.** The module doc lists, for each
constructor, the function or region that emits it (toolq: "`accepted t`: the
lock region in `TaskBuffer.put` that adds t"). Two people modeling the same
code must put each event in the same place. Give every constructor a doc
comment or a line in that list; the check fails one that has neither.

**Small payload types.** Use `Nat` ids, small inductives for outcomes (`ok`,
`exc`), `Option` for absent values. Every type derives `DecidableEq, Repr`.
No strings for things a spec compares; no functions.

**Few events.** 8 to 15 constructors is typical. Every constructor must be
emitted by some run of `Graph/V0.lean` (the check fails one that isn't), so
don't add events for code that doesn't exist yet. Later PRs add them.

**Leave room to grow.** Later PRs add constructors. Any `match` on these types,
in WF.lean or elsewhere, ends with a `_` case, and files with such matches set
`set_option match.ignoreUnusedAlts true`.

## WF.lean

`WF` says which event lists could come from some run, whatever the code does
inside: "exactly one `created`, and it is first", "no event names a task
before it is submitted", "each call id returns at most once". The gate uses it
to compare specs (a new spec is stronger than an old one if it implies it on
every well-formed list), and bad examples must be well-formed.

**Keep it weak.** Every clause is something no spec can promise any more: if
`WF` says "each task resolves at most once", a spec that forbids double
resolution says nothing, and a code bug that resolves twice slips through the
comparison. Only put in clauses that follow from how the model assigns ids
and from the order a single caller sees, never from what correct code does.
Test each clause: could buggy code break it? If yes, it is a spec, not WF.

`WF` must be decidable: write it from `List.all`, `Nodup`, `countP`, bounded
`∀ i < evs.length`, and end the file with
`instance (evs : List Event) : Decidable (WF evs) := by unfold WF; exact inferInstance`.

## assumptions.yaml

A list of `{id, rule, doc}`: what a model may treat as one step, and what it
may assume about the platform. toolq's: "code holding a `threading.Lock` is
one step from acquire to release", "`deque.append` is atomic". For
non-concurrent code it is usually short: "each public method call is one
step", "a call to an outside service returns any of ok / error / timeout".
Models list the ids they rely on, so a changed assumption reaches every
model that used it.

## The check

Run the check command from your task until it reports no `FAIL`. It checks
that the files compile and have the shapes above, every constructor is
documented, `Graph/V0.lean` passes the model check (every bounded run is
well-formed), and every constructor is emitted by some bounded run.
