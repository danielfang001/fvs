import ChatState.Events

/-!
# Well-formed traces

Only what follows from how the model numbers calls and items, never from
what correct code does. Each clause here is something no spec can promise.
-/

set_option match.ignoreUnusedAlts true

namespace ChatState

def Event.isCreated : Event → Bool
  | .ext (.created _ _) => true
  | _ => false

/-- The call id a `called` event introduces. -/
def Event.callId? : Event → Option Nat
  | .ext (.called c _) => some c
  | _ => none

/-- Call ids an event refers to (other than the one it introduces). -/
def Event.callRefs : Event → List Nat
  | .ext (.answered c _) => [c]
  | .impl (.handled c) => [c]
  | .ext (.called _ (.restore s)) => [s]
  | _ => []

/-- Items a caller creates in a command (each gets a fresh model id). -/
def Cmd.newItems : Cmd → List Item
  | .pushUser i _ _ => [i]
  | .pushAssistant i => [i]
  | .pushToolResult i => [i]
  | .replace items _ => items
  | _ => []

/-- Item ids an event introduces: the initial conversation, and the items a
caller passes in. -/
def Event.newItemIds : Event → List Nat
  | .ext (.created _ initial) => initial.map Item.id
  | .ext (.called _ cmd) => cmd.newItems.map Item.id
  | _ => []

def calledIds (evs : List Event) : List Nat := evs.filterMap Event.callId?

/-- 1. Exactly one `created`, and it is the first event.
    2. Each call id is introduced by at most one `called`.
    3. An event refers to a call only after that call's `called`
       (`answered c`, `handled c`, and `called _ (restore s)` naming the
       snapshot call `s`).
    4. Each item id is introduced at most once (by `created` or by the
       `called` that passes the item in). -/
def WF (evs : List Event) : Prop :=
  (evs.head?.map Event.isCreated = some true ∧ evs.countP Event.isCreated = 1) ∧
  (calledIds evs).Nodup ∧
  (∀ i (h : i < evs.length), ∀ c ∈ (evs[i]).callRefs, c ∈ calledIds (evs.take i)) ∧
  (evs.flatMap Event.newItemIds).Nodup

instance (evs : List Event) : Decidable (WF evs) := by
  unfold WF; exact inferInstance

end ChatState
