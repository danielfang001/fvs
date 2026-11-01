import Fvs.Model

/-!
# toolq event vocabulary (trusted, human-audited)

STATUS: draft by Claude for audit. Not yet approved.

Every model of toolq emits these events, and every spec (the engine's and the
held-out reference specs) is written over them.

**Revealed per PR.** A line ending in `-- @since N` is removed from the copy
the engine sees for PRs before N, so it doesn't learn about features before
the PR that adds them. The eval compiles the engine's models against
the complete file. Rule that follows from this: a `match` on these types must end
with a `_` case, or it stops compiling once later constructors appear. Files
with such matches set `match.ignoreUnusedAlts`, since in early PRs the `_`
case may match nothing.

Task ids are assigned by the model: 1, 2, 3, ... in the order `submit` is
called. Attempts are numbered from 1. A task "starts" at its first
`callStarted t 1`; it is "waiting" while accepted but not yet `taken`.
-/

namespace Toolq

/-- Constructor arguments of `ToolQueue`. A setting left at its default
(or `max_pending=None`) is absent from the list. -/
inductive Setting where
  | workers (n : Nat)                 -- @since 3
  | batchSize (b : Nat)               -- @since 5
  | maxPending (n : Nat)              -- @since 8
  deriving DecidableEq, Repr

/-- Keyword arguments of `submit`. -/
inductive Opt where
  | retries (k : Nat)                 -- @since 4
  | priority (p : Int)                -- @since 6
  deriving DecidableEq, Repr

/-- Why `submit` raised. -/
inductive Why where
  | shutDown
  | full                              -- @since 8
  deriving DecidableEq, Repr

/-- What the caller's function did on one attempt. -/
inductive Ret where
  | ok
  | exc        -- raised an `Exception`
  | baseExc    -- raised a `BaseException` that is not an `Exception`
  deriving DecidableEq, Repr

/-- What a future ended with: the value or error of a given attempt. -/
inductive Outcome where
  | value (attempt : Nat)
  | error (attempt : Nat)
  deriving DecidableEq, Repr

/-- Caller-visible events. -/
inductive Ext where
  | created (settings : List Setting)  -- the queue was constructed; first event of every run
  | submitCalled (t : Nat) (opts : List Opt)
  | accepted (t : Nat)                 -- submit returned a future
  | rejected (t : Nat) (why : Why)     -- submit raised
  | started (t : Nat)                  -- the future became running
  | callStarted (t : Nat) (attempt : Nat)
  | callEnded (t : Nat) (attempt : Nat) (r : Ret)
  | resolved (t : Nat) (o : Outcome)   -- the future got a result or exception
  | cancelCalled (t : Nat) (succeeded : Bool)
  | shutdownCalled (wait : Bool)
  | shutdownReturned
  | groupSubmitCalled (g : Nat) (calls : List Nat) (opts : List Opt)  -- @since 7
  | groupAccepted (g : Nat)                                           -- @since 7
  | groupRejected (g : Nat) (why : Why)                               -- @since 7
  | groupResolved (g : Nat) (o : Option Nat)                          -- @since 7
  deriving DecidableEq, Repr
-- groupResolved g none: resolved with every call's result, in call order.  -- @since 7
-- groupResolved g (some t): failed with the error of call t.                -- @since 7

/-- Implementation events, for internal specs. -/
inductive Impl where
  | taken (t : Nat) (worker : Nat)     -- a worker removed t from the buffer
  | released (t : Nat) (worker : Nat)  -- the worker is done with t (resolved or put back)
  | requeued (t : Nat)                 -- @since 4
  deriving DecidableEq, Repr

abbrev Event := Fvs.Ev Ext Impl

end Toolq
