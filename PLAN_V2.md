# fvs v2: a promise keeper you drive from the command line

## 1. What this is, from zero

AI writes more and more code. Each change arrives as a pull request (PR): a
diff plus a ticket saying what it should do. Someone has to decide "merge" or
"stop", and nobody wants to read AI code line by line.

`fvs` keeps a list of **promises** the code makes, such as "a task is never
run twice", written in Lean so a computer can check them. For every PR it
answers one question: does the new code still keep every promise, and do the
new promises say what the ticket asks?

The research question: **does remembering old promises catch bugs that an AI
reviewer, reading one PR at a time, misses?**

## 2. The product is a CLI with memory

`fvs` is a command-line tool that keeps state between calls: the promises,
the model of the code, the proofs, and the history of every PR. Whoever does
the work (a coding agent with a shell, or a person) calls `fvs` commands.
`fvs` does the bookkeeping, the checking and the decision, and tells the
caller what to do next.

The split of work:

| the agent does | `fvs` does |
|---|---|
| writes and edits the Lean model of the code | compiles it, checks it is well-formed |
| writes new promises with a good and a bad example | checks the examples, refuses empty promises |
| fixes the proofs `fvs` reports as broken | carries every other proof over for free |
| quotes the ticket when a promise must change | asks a separate judge, records the change |
| | decides merge or stop, and keeps the evidence |

The agent never decides the verdict and can't quietly edit an old promise:
`fvs` remembers each promise's exact statement and refuses a verdict if one
changed without `fvs change`.

Because `fvs` tells the caller the next step, the agent's prompt is short:
"You are checking PR 7. Run `fvs status` and do what it says." The same
commands work for a person at a terminal.

## 3. Why proofs must be reused, not redone

In v1, every PR paid an AI to re-prove every earlier promise. Cost per PR in
the toolq run went from about $6 (PR 1) to $19 (PR 7), and 78% of all spend
was writing proofs.

We measured how much of that was needed: take PR k's proofs, point them at
PR k+1's model, compile, no AI.

| proofs of | on model | lemmas that still compile | promises fully proved |
|---|---|---|---|
| PR 1 | V2 | 56 / 56 | 5 / 5 |
| PR 3 | V4 | 144 / 147 | 0 / 8 |
| PR 4 | V5 | 190 / 196 | 0 / 7 |
| PR 5 | V6 | 292 / 296 | 0 / 11 |

Almost every lemma survives. The few that break are all one shape: a single
lemma that covers every step of the model at once ("whatever step happens,
the invariant still holds", with a case for `submit`, `take`, `cancel` ...
inside). Change one step and that lemma fails, and every promise built on it
fails too.

So v2 is built on two rules:
1. **Old proofs first.** Every PR starts by compiling all existing proofs on
   the new model. Only what fails goes to the agent, with Lean's error.
2. **One lemma per step.** Each invariant gets one lemma per step of the
   model (`Inv_take`, `Inv_cancel`, ...). `fvs` writes the lemma that combines
   them, so the agent never writes the big case split. A PR that changes
   `take` breaks only the `take` lemmas.

And the model is **one file edited in place**, not a new `V7.lean` per PR, so
names stay stable and proofs keep pointing at the right things. Old versions
live in git.

The cost of a PR should then follow the size of the change, not the length of
the history. That's the number the eval tracks.

| the PR changes | what happens | AI cost |
|---|---|---|
| nothing the model covers (docs, tests, other files) | model and proofs kept | none |
| a config value or a flag | one constant edited, everything recompiled | only failing proofs |
| one step's logic | that step rewritten, its lemmas redone | that step's lemmas |
| a new feature | new steps, new invariants, new promises | the new parts |

## 4. What `fvs` keeps on disk

One folder per project, `.fvs/` by default:

```
.fvs/
  project.yaml            name, language, Lean namespace, which code is modeled
  lean/                   a git repo; one commit per PR, tagged pr-<n>
    <Ns>/Events.lean      the event vocabulary (from `fvs init`)
    <Ns>/WF.lean          which event lists are well-formed
    Model.lean            the model, edited in place
    Inv/<name>.lean       one invariant and its per-step lemmas
    Promises/<name>.lean  one promise: statement, doc, good and bad example
    Proofs/<name>.lean    the proof of one promise, from invariants
  fvs.db                  history: PRs, verdicts, which promise held on which
                          model, changes and their ticket quotes, costs
```

The graph is read from Lean, not from what the agent says: after a build,
`fvs` lists the constants each proof uses. That gives real edges: promise to
invariants, invariant to per-step lemmas, lemma to model steps. When a PR
changes step `take`, `fvs` shows which lemmas and promises rest on it.

## 5. One PR, as the commands an agent runs

Built as `fvs2` (renamed `fvs` once v1 is retired). State lives in `.fvs/` the
way git keeps `.git/`: `.fvs/PR` is the open PR, `.fvs/lean/` is a git repo
with one commit per verdict, tagged `pr-<n>` (merged) or `stop/pr-<n>`.

```
fvs2 init --interface <dir>     make .fvs from project.yaml and the event vocabulary
fvs2 pr open <n> --ticket <file> [--changed a,b]
fvs2 status                     what changed, what broke, what to do next
fvs2 check                      compile, reuse old proofs, check every promise
fvs2 show <name>                a declaration, its last error, what imports it
fvs2 change <promise> --quote "<ticket sentence>"
fvs2 verdict                    merge or stop, recorded, committed and tagged
fvs2 log | promises | graph | guide
```

`fvs2 status` is the state machine. Real output from the toy project
(`examples/counter`), after a PR changed `reset()`:

```
Promises: 2 (0 proved, 2 checked on small cases only)
  NeverAbove [old] proof waits on Graph.Inv.Count; no breaking run in small cases
Broken declarations (1): the rest compiled as they were.
  Graph.Inv.Count.reset (Graph/Inv/Count.lean:63): Dependent elimination failed
Next: repair Graph.Inv.Count.reset: `fvs show Graph.Inv.Count.reset`, edit, then `fvs check`.
```

## 6. The rules `fvs check` applies

1. **Old promises still hold.** Each earlier promise is proved on the new
   model, or, if its proof can't be repaired within the budget, checked on
   every run of a small case (for example 2 workers, 3 tasks). A run that
   breaks it stops the PR, unless an accepted `fvs change` covers it.
2. **New promises mean something.** Each comes with a run it allows and a run
   it forbids, both checked by Lean. A promise that forbids nothing is
   refused.
3. **Warning only:** a second agent restates each new promise in English
   without the ticket; a mismatch with the ticket is shown, never blocks.

**Changing a promise.** `fvs change` needs a quoted ticket sentence. A
separate agent sees only that sentence, the old promise and the new one, and
answers yes or no. No means the PR stops. (Open question 1.)

## 7. The eval is a separate tool

The product is `fvs`. The eval is `fvs-bench`, which never ships with it and
is the only code that reads a bench's answer key. Per bench it replays the
PRs in order and, per PR, runs three contenders on the same code and ticket:

| contender | gets |
|---|---|
| AI reviewer | the tickets so far, the code, the diff; may run the code |
| AI agent with Lean | the same, plus Lean; writes whatever it wants |
| agent + `fvs` | the same, but its only tool for checking is the `fvs` CLI |

Scored per PR: stopped the buggy version? stopped a correct one (false
alarm)? cost and time. Per `fvs` run also: cost per PR across the history
(flat or climbing), lemmas reused vs redone, and for each catch, whether an
old promise (rule 1), a new one, or the warning caught it.

Benches:
- **toolq** (8 PRs, ours): only for the cost curve against v1 ($6 to $19).
- **treg** (real repo, superdesigndev/treg): real merged PRs that introduced
  a bug, each paired with the later fix PR that names it. The buggy version is
  the real merged code, the ticket is the real PR description, and the 3 to 5
  earlier PRs on the same files give `fvs` promises to remember. Being built
  now; the AI reviewer and the AI agent with Lean run on it first.

## 8. What carries over from v1

Kept: the Lean library (`Fvs.Model`, bounded check, witnesses), `fvs init`
and its interface checks, project settings, the agent runner with its cache
and cost accounting, hygiene checks (no `sorry`, allowed axioms only), the
bench format.

Dropped: the six-layer gate (kept: rules 1 and 2, the warning), one model file
per PR, the AI re-proof and proof stages, human review and the simulated
reviewer, review routing, ablation, forks and checkpoints. v1 is tagged `v1`
in git before anything is removed.

## 9. Build order

Each step ends with a check that must pass before the next.

1. **Toy project, no AI.** Done (`examples/counter/run.sh`). A small hand-written project (a bounded counter
   with a reset, 3 PRs) with a model, two invariants, per-step lemmas and two
   promises, all written by hand. Commands: `pr open`, `status`, `model
   check`, `reuse`, `check`, `verdict`.
   Check: a PR that only changes a constant reuses every proof; a PR that
   changes one step reports exactly that step's lemmas broken; a PR that
   breaks a promise is stopped with a run that shows it.
2. **The per-step template.** Done: `Fvs.Inv`, `fvs_steps`, `fvs2 graph`. A Lean tactic in `Fvs` that writes the
   combining proof from per-step lemmas by name; `fvs graph` from Lean's
   constant lists.
   Check: on the toy project, editing one step marks exactly its lemmas.
3. **An agent drives it.** `fvs2-bench` starts a coding agent whose shell can
   run only `fvs` and whose edits are confined to `.fvs/lean/`.
   Check: toolq PRs 1 to 3 finish with verdicts.
4. **toolq cost curve.** All 8 PRs; plot cost per PR next to v1's.
   Check: flat or close to it, or we learn why not.
5. **treg.** All three contenders on every case.
6. **Write-up.** One table per contender, and for every bug one side caught
   and the other missed, why.

## 10. Open questions

1. Is a separate yes/no agent the right judge for "the ticket allows this
   promise to change"? The alternative, always stopping, wrongly stops PRs
   that change behavior on purpose.
2. When the agent can't repair a proof and the small-case check passes, does
   the PR merge with that promise marked "checked on small cases only"? (v2
   default: yes, and the history shows it.)
3. When `fvs` itself can't finish (model won't compile within budget), is
   that a stop or a third verdict, "unsure"? Scoring has to say which.
4. Is "the model matches the code" checked at all? v1 relied on examples and
   mutants of the model; v2 keeps examples from tickets but has no answer
   beyond that yet.
