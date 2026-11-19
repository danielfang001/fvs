# Mutants: assumptions and expressibility (HELD OUT)

For each mutant: what a faithful model of the mutated code shows, which
written assumptions that behavior relies on, and whether the frozen vocabulary
can express it. Checked 2026-11-01 (updated 2026-11-02 for revision 3; see `reference/CHANGELOG.md`) against `interface/assumptions.yaml` (approved),
`interface/Toolq/Events.lean` and the reference specs.

**Every toolq model relies on** `Lock.atomic`, `Condition.wait`, `Future.atomic`,
`Count.atomic`, `Thread.join`, `Thread.exception`, `Call.opaque` and
`Attribute.atomic`. PR 1 to 5 add `Deque.fifo`, PR 6 to 8 add `Heapq.order`,
and PR 7 to 8 add `Future.callbacks`. The table lists only the assumptions the
mutated behavior depends on.

"Ref" is the reference spec that a faithful model violates.

| mutant | label | what a faithful model shows | key assumptions | expressible | ref |
|---|---|---|---|---|---|
| m01-1 | G2 | worker takes the newest task (`pop`) | Deque.fifo | yes | G2, G2-int |
| m01-2 | G1 | after shutdown the worker returns `None` with tasks still pending; they are never resolved | Lock.atomic, Deque.fifo | yes | G1 (complete run) |
| m01-3 | G1 | a call that raises leaves its future unresolved (`callEnded` with no `resolved`) | Call.opaque, Future.atomic | yes | G1 (complete run) |
| m01-h | none | `notify_all` instead of `notify` on submit; with one worker, the same runs | Condition.wait | yes | none |
| m02-1 | G1 | `close` doesn't notify, so an idle worker never wakes and `shutdown(wait=True)` never returns | Condition.wait (needs the revised rule), Thread.join | yes | G1 (complete run) |
| m02-2 | G1 | `put` accepts after shutdown | Lock.atomic | yes | G1 (accepted after shutdownCalled) |
| m02-3 | G2 | `appendleft` puts new tasks at the front | Deque.fifo (appendleft) | yes | G2, G2-int |
| m02-h | none | thread name only | none | yes | none |
| m03-1 | G3 | two workers peek the same task under the lock, sleep, and both run it; only one removes it | Lock.atomic (two stretches), Sleep.yield, Deque.fifo (`d[0]`, `in`, `remove`) | yes (gap 1, fixed in revision 3) | G3 |
| m03-2 | G1 | `num_workers=1` starts no worker, so nothing ever runs | Thread.join | yes | G1 (complete run) |
| m03-h | none | thread names only | none | yes | none |
| m04-1 | G5 | k + 2 attempts | Attribute.atomic | yes | G5, G4 |
| m04-2 | G4 | after the last failed attempt the worker returns without resolving | Call.opaque | yes | G4 (complete run), G1 |
| m04-3 | G1 | a retry during shutdown goes through `put`, which raises `RuntimeError` in the worker, so the worker dies and the task is lost | Thread.exception, Lock.atomic | yes | G1 (complete run) |
| m04-h | none | condition operands reordered | none | yes | none |
| bug pair | G5 | `requeue` before `attempts += 1`: another worker takes the task and reads the old count | Attribute.atomic (`+=` is two steps), Lock.atomic | yes | G5 |
| m05-1 | G1 | a worker drops the rest of its batch once `closed` is set | Attribute.atomic (`closed` read outside the lock) | yes | G1 (complete run) |
| m05-2 | G2 | batches taken from the newest end | Deque.fifo | yes | G2, G2-int |
| m05-h | none | a batch may hold `batch_size + 1` tasks | none | yes | none |
| m06-1 | G2 → G2' | lower priority numbers run first | Heapq.order | yes | G2', G2'-int (batch size 1) |
| m06-2 | G2 → G2' | a retried task keeps its first sequence number and jumps ahead | Heapq.order, Attribute.atomic | yes | G2', G2'-int |
| m06-3 | G1 (was G2) | equal priorities make `heappush` compare tasks: the second `submit` raises `TypeError`, the entry stays in the heap, and a later `heappop` can raise in a worker and end it | Heapq.order (TypeError, entry stays), Thread.exception | yes (gap 2, fixed in revision 3) | G1, not G2' |
| m06-h | none | `[-1]` instead of `[2]` | none | yes | none |
| m07-1 | G6 | results appended in completion order | Future.callbacks | yes | G6 |
| m07-2 | G6 | `exc = None`: on a failed call, `fut.result()` raises inside the callback; the exception is swallowed, so the group never resolves | Future.callbacks (swallowed exceptions) | yes | G6 (complete run) |
| m07-3 | G6 | an empty group is never resolved | Future.callbacks | yes | G6 (complete run) |
| m07-h | none | slice copy | none | yes | none |
| m08-1 | G7 | `>=`: a submit that would exactly fill the queue is refused | Lock.atomic | yes | G7 (on a schedule where the tasks waiting haven't started), G7-int |
| m08-2 | G7 | a group that doesn't fit is partly pushed before `QueueFull` | Lock.atomic | yes | G7 (a call of the rejected group starts), G7-int |
| m08-3 | G1 → G1' | a retry goes through `put_many` and is refused (full, or shut down); the worker dies and the task is lost | Thread.exception | yes | G1' (an accepted task rejected), G7-int |
| m08-h | none | message text | none | yes | none |
| m09-1 | G7-int | two submits pass the check before the lock, the check under the lock is gone, both are accepted past max_pending | Attribute.atomic (lock-free reads), Lock.atomic | yes | G7-int |
| m09-2 | G1 → G1' | a submit passes the closed check before the lock; shutdown runs and the workers exit; the submit is accepted after `shutdownCalled` and never resolves | Attribute.atomic, Lock.atomic, Thread.join | yes | G1' (accepted after shutdown; complete run) |
| m09-3 | G7-int | as m09-1, through a waiting count read once before the lock | Attribute.atomic, Lock.atomic | yes | G7-int |
| m09-4 | G1 → G1' | as m09-2, through a closed flag read once before the lock | Attribute.atomic, Lock.atomic | yes | G1' |
| m09-5 | G1 → G1' | the early exit reads "heap empty", then a task is accepted and shutdown starts, then it reads "closed": the worker exits, the task is never taken | Attribute.atomic (two reads in one condition) | yes | G1' (complete run) |
| m09-6 | G1 → G1' | close reads the idle count before its lock region; a worker that falls asleep in between is never woken, `shutdownReturned` never comes | Attribute.atomic, Condition.wait, Thread.join | yes | G1' (complete run) |
| m09-7 | G1 → G1' | close sets the flag outside the lock; a worker's early exit sees closed and empty while a put is mid-region; the task is pushed after the last worker left | Attribute.atomic, Lock.atomic | yes | G1' (complete run) |
| m09-8 | G6 | the last call is decided before the slot write; the last call copies a list with an empty slot | Count.atomic, Attribute.atomic, Future.callbacks | yes | G6 |
| m09-9 | G6 | the list is copied before counting; the last call resolves with a stale copy | Count.atomic, Attribute.atomic, Future.callbacks | yes | G6 |
| m09-10 | G6 | two failures both see `future.done()` false and both try to fail the group | Future.atomic, Future.callbacks | yes | G6 (clause 1) |
| m09-11 | G6 | as m09-10, through a flag checked then set | Attribute.atomic, Future.callbacks | yes | G6 (clause 1) |
| m09-12 | G6 | `+=` on a plain counter loses an update; the group never resolves | Attribute.atomic (`+=` is two steps) | yes | G6 (complete run) |
| m09-h1..h3 | none | wake-up bookkeeping that can only wake too many, or wakes within the same lock region | Condition.wait | yes | none |

PR 9's dropped candidates d09-11 and d09-12 (sequence numbers taken before
the lock) violate G2' and G2'-int as written, because those specs order
tasks by their `accepted` / `requeued` events, which come from the lock
region. No caller can see that moment, so they are not labelled as bugs.

## Gap 1: m03-1 and `taken` (fixed in revision 3, 2026-11-02)

`Events.lean` says `taken t w` is emitted by "the buffer-lock region where
worker w removes t". In m03-1 the second worker gets the task without
removing it: `remove` is skipped because the task is no longer there, but
`take` returns it anyway. Read literally, that worker never emits `taken`, so
G3 never sees two holders. The only trace of the bug is a second `started t`
attempt (which raises `RuntimeError` and ends that worker), and no reference
spec checks for that.

**Proposed fix** (changes a frozen file): `taken t w` is emitted by "the step
in which worker w's `take` gets t as the task it will run; in correct code,
that is the buffer-lock region that removes t". With that, both workers emit
`taken t`, and G3 is violated.

## Gap 2: m06-3 and `submit` raising something else (fixed in revision 3, 2026-11-02)

`Why` has only `shutDown` (RuntimeError) and `full` (QueueFull). When `submit`
raises `TypeError` from `heappush`, the lock step has no event to emit: the
call raised, so `accepted t` would be wrong, and no `rejected t why` fits.
Leaving the event out makes the run look like a submit that never returned.

**Proposed fix** (changes a frozen file): add `Why.other`: "submit raised an
exception other than RuntimeError or QueueFull". It has no `@since`, because
any version could do this. Then G1 and G1' catch m06-3: a rejection with no
shutdown before it, or a reason other than shut down or full.

**Labeling consequence.** m06-3 is labeled G2 (G2' at PR 6), but no faithful
model violates G2': no task starts out of order, the queue just breaks.
Miss labeling (section 5 of DESIGN.md) uses the labeled guarantee's
reference spec, so a miss on m06-3 would come out as `model_lost_bug` even
when the model is faithful. **Proposed fix**: label a miss `model_lost_bug`
only when *every* reference spec in force holds on the mutant model. The
same applies to m04-2 and m01-3, which also break G1.

## Gap 3: shutdown returns can't be paired with their calls (found by the M2 run; fixed in revision 3, 2026-11-02)

Found 2026-11-01 by bounded-checking the reference specs on the engine's PR 1
model (`runs/m2/full-1`). The engine's model lets two threads call `shutdown`,
which the code allows. Counterexample, 5 steps, correct code:

```
created [], submitCalled 1 [], accepted 1,
shutdownCalled false,      -- thread 0: shutdown(wait=False)
shutdownCalled true,       -- thread 1: shutdown(wait=True)
shutdownReturned           -- thread 0 returns at once, as it should
```

G1 (and G1') read the last event as the waiting call returning while task 1
is unresolved, because `shutdownReturned` doesn't say which call returned.
So correct code gets a false alarm whenever two shutdowns overlap and one
doesn't wait.

**Proposed fix** (changes frozen files): give shutdown calls ids, the way
tasks have them. Use `shutdownCalled (s : Nat) (wait : Bool)` and
`shutdownReturned (s : Nat)`, with s = 1, 2, ... in call order (the model's
own count). G1 and G1' then check "when `shutdownReturned s` follows
`shutdownCalled s true`". `WF` gets the matching rule: each `s` is called at
most once and returns at most once, after its call.
