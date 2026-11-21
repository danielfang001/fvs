import Fvs.Model

/-!
# toolq event vocabulary (trusted, human-audited)

STATUS: revision 3, approved and frozen 2026-11-02. (Revision 3: `taken` is
tied to the task a worker will run, `Why.other`, shutdown call ids. See
`ground_truth/reference/CHANGELOG.md` in the bench.)

Every model of toolq emits these events, and every spec (the engine's and the
held-out reference specs) is written over them.

**Revealed per PR.** A line ending in `-- @since N` is removed from the copy
the engine sees for PRs before N, so it doesn't learn about features before
the PR that adds them. The eval compiles the engine's models against
the complete file. Rule that follows from this: a `match` on these types must end
with a `_` case, or it stops compiling once later constructors appear. Files
with such matches set `match.ignoreUnusedAlts`, since in early PRs the `_`
case may match nothing.

## What an event means

**Events record attempts, not successes.** A model emits an event for every
call that tries to start or resolve a future, including calls Python rejects:
- `set_running_or_notify_cancel` on a cancelled future returns `False`;
- `set_result` on a future that is already done raises `InvalidStateError`;
- `set_running_or_notify_cancel` on a running or done future raises `RuntimeError`;
- `cancel` on a running or done future returns `False`.

**An exception escaping a worker's loop ends that worker.** The model takes no
further steps for it. (For example, a second `set_result` raises
`InvalidStateError`; if nothing catches it, that worker is gone, and the tasks
it would have run stay unresolved.)

Whether Python accepted an attempt follows from the earlier events, so a spec
can tell. For example, a second `resolved t` is a rejected attempt. A bug that
resolves a future twice therefore shows up in the trace, even though Python
would raise on the second call.

**Ids and counts are the model's own, never the code's.** Task ids are
1, 2, 3, ... in the order the model's callers create tasks.
Group ids work the same way.  -- @since 7
Shutdown calls get ids too: s = 1, 2, 3, ... in the order the model's threads
call `shutdown`.
The attempt number `n` in `callStarted t n` means "the n-th time the
caller's function was called for t", counted by the model. It is not any
counter in the code, so a bug in such a counter can't hide extra attempts.

**Terms:**
- A task *starts* at its first `callStarted t 1`.
- A task is *waiting* while it is accepted but not yet `taken`.
- A task's future is *resolved* by its first `resolved t _`, or by a
  successful `cancelCalled t true`.
- A task is *accepted* when `accepted t` is emitted.
- This also holds for the calls of `submit_group`.  -- @since 7

## Which step emits each event

A step is one atomic piece of the model (see DESIGN.md: one step per region
that holds a lock, and one per statement outside a lock that touches shared
state). When one step covers several of the code points below, it emits their
events in code order. "PR k on" means from PR k until a later line says otherwise.

- `created ss`: `ToolQueue.__init__`, as the model's `initObs` (before any step).
- `submitCalled t opts`: `submit` creating its `Task` (the id is assigned here).
  - Calls of `submit_group` never emit `submitCalled`, even in PR 7 where `submit_group` calls `submit` internally. They are submitted only by `groupSubmitCalled`.  -- @since 7
- `accepted t` / `rejected t why`: the buffer-lock region that adds or refuses t.
  - PR 1: `submit`'s `with self._cond`.
  - PR 2 on: `TaskBuffer.put`.
  - PR 8 on: `TaskBuffer.put_many`.  -- @since 8
  - PR 9 on: `put_many` may also refuse before taking the lock; then the read that decides the refusal emits `rejected`.  -- @since 9
  - PR 10 on: `Dispatcher.put_many`, with the same early refusal.  -- @since 10
  - One event per task, so a group of k calls emits k of them.  -- @since 7
  - `rejected t other` when `submit` raises an exception that no other `Why` names
    (for example a `TypeError`), in the region where it raises.
- `groupSubmitCalled g calls opts`: `submit_group` starting: it creates the `Group`, and the model assigns ids to every call.  -- @since 7
- `groupAccepted g` / `groupRejected g why`: `submit_group` returning / raising.  -- @since 7
  - PR 7: `submit_group` calls `submit` once per call and raises at the first refusal, so earlier calls stay accepted.  -- @since 7
  - PR 8 on: `put_many` accepts all of the calls or none.  -- @since 8
- `taken t w`: the step in which worker w's take gets t as the task it will run.
  In correct code that is the buffer-lock region that removes t. If a bug lets two
  workers get the same task, both emit `taken`, even if only one removes it.
  - PR 1: `_next`.
  - PR 2 on: `TaskBuffer.take`.
  - PR 5 on: `TaskBuffer.take_batch`, one event per task, in batch order.  -- @since 5
  - PR 10 on: the dispatcher thread's lock region in `Dispatcher._run` that takes a batch for worker w's inbox, one event per task, in batch order.  -- @since 10
- `started t`: the call to `set_running_or_notify_cancel` on t's future.
  - PR 1: `_execute`.
  - PR 4 on: `_run_attempt`.  -- @since 4
- `callStarted t n`: the call to `task.fn`.
- `callEnded t n r`: `task.fn` returning or raising.
- `requeued t`: `TaskBuffer.requeue`'s lock region.  -- @since 4
  - PR 10 on: `Dispatcher.requeue`'s lock region.  -- @since 10
- `resolved t o`: the call to `set_result` or `set_exception` on t's future.
- `released t w`: the end of worker w's hold on t, which is one of:
  - the `resolved` step;
  - the `started` step, when `set_running_or_notify_cancel` returned `False`;
  - the `requeued` step.  -- @since 4
- `cancelCalled t ok`: the caller's `future.cancel()`; `ok` is its return value.
- `groupResolved g results`: the call to `set_result` on the group future.  -- @since 7
  - This happens in `Group.on_call_done` after its lock is released, or in `Group.__init__` for an empty group.  -- @since 7
- `groupFailed g t`: the call to `set_exception` on the group future, with call t's error.  -- @since 7
  - A cancelled call counts, with its `CancelledError`.  -- @since 7
  - `Group.__init__` also starts the group future, which always succeeds on a new future. That start has no event.  -- @since 7
- `shutdownCalled s wait`: the buffer-lock region that closes the buffer, for shutdown call s.
  - PR 1: `shutdown`'s `with self._cond`.
  - PR 2 on: `TaskBuffer.close`.
  - PR 10 on: `Dispatcher.close`.  -- @since 10
- `shutdownReturned s`: shutdown call s returning (after joining the workers when `wait`).
-/

namespace Toolq

/-- `ToolQueue` constructor arguments. A model emits every setting its
version has, with its effective value, defaults included. A setting is
absent only when that version doesn't have it. -/
inductive Setting where
  | workers (n : Nat)                 -- @since 3
  | batchSize (b : Nat)               -- @since 5
  | maxPending (n : Option Nat)       -- @since 8
  deriving DecidableEq, Repr

/-- Keyword arguments of `submit`, with effective values, defaults included. -/
inductive Opt where
  | retries (k : Nat)                 -- @since 4
  | priority (p : Int)                -- @since 6
  deriving DecidableEq, Repr

/-- Why `submit` refused a task. -/
inductive Why where
  | shutDown                          -- RuntimeError
  | full                              -- QueueFull  -- @since 8
  /-- Any exception from `submit` that no other case names, such as a
  `TypeError`. No `@since`: any version could do this. -/
  | other
  deriving DecidableEq, Repr

/-- What the caller's function did on one attempt. -/
inductive Ret where
  | ok
  | exc        -- raised an `Exception`
  | baseExc    -- raised a `BaseException` that is not an `Exception`
  deriving DecidableEq, Repr

/-- What `resolved` tried to put in the future: the value or the error of
attempt n. -/
inductive Outcome where
  | value (attempt : Nat)
  | error (attempt : Nat)
  deriving DecidableEq, Repr

/-- Caller-visible events. -/
inductive Ext where
  | created (settings : List Setting)
  | submitCalled (t : Nat) (opts : List Opt)
  | accepted (t : Nat)
  | rejected (t : Nat) (why : Why)
  | started (t : Nat)
  | callStarted (t : Nat) (attempt : Nat)
  | callEnded (t : Nat) (attempt : Nat) (r : Ret)
  | resolved (t : Nat) (o : Outcome)
  /-- A successful cancel (`ok = true`) resolves the future as cancelled. It
  counts as the task's resolution for "resolved exactly once". -/
  | cancelCalled (t : Nat) (ok : Bool)
  | shutdownCalled (s : Nat) (wait : Bool)
  | shutdownReturned (s : Nat)
  | groupSubmitCalled (g : Nat) (calls : List Nat) (opts : List Opt)  -- @since 7
  | groupAccepted (g : Nat)                                           -- @since 7
  | groupRejected (g : Nat) (why : Why)                               -- @since 7
  /-- Success: position i holds (task, attempt) whose value is result i. -/  -- @since 7
  | groupResolved (g : Nat) (results : List (Nat × Nat))              -- @since 7
  | groupFailed (g : Nat) (t : Nat)                                   -- @since 7
  deriving DecidableEq, Repr

/-- Implementation events, for internal specs. -/
inductive Impl where
  | taken (t : Nat) (worker : Nat)
  | released (t : Nat) (worker : Nat)
  | requeued (t : Nat)                -- @since 4
  deriving DecidableEq, Repr

abbrev Event := Fvs.Ev Ext Impl

end Toolq
