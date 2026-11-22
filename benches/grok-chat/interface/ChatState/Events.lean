import Fvs.Model

/-!
# grok-chat event vocabulary

Every model of the chat-state actor emits these events, and every spec is
written over them.

## The system

Callers hold a `ChatStateHandle`. Each handle method sends one
`ChatStateCommand` on an unbounded channel; the actor task takes commands off
the channel one at a time, in send order, and handles each to completion.
Fire-and-forget methods return as soon as the command is sent. Query methods
(and `push_user_message_and_ack`, `truncate_to_prompt_index`) wait on a
oneshot reply; they get `None` when the actor is gone (send failed, or the
reply sender was dropped). The actor calls its `ChatPersistence` and sends
`ChatStateEvent`s to the session while it handles a command. It stops when
the cancellation token fires; commands still queued are dropped.

## Ids are the model's own

- **Call ids** `c = 1, 2, 3, ...`: in the order the model's callers call
  handle methods (one per call, whether or not the actor ever handles it).
- **Item ids** `1, 2, 3, ...`: one per conversation item the model creates:
  first the items of the initial conversation in order, then each item a
  caller passes in (pushes, the items of a `replace`), when the call is made,
  and each synthetic tool result the dangling-call repair inserts, when the
  repair runs (several from one repair are numbered in conversation order).
  A hard-cleared tool result keeps its id. An item is never
  identified by its content, so a copy is a different item.
- **Prompt texts** cached by `cache_prompt_text` are named by the id of that
  call.
- **Snapshots**: `restore s` restores the snapshot that query call `s`
  (a `snapshot()` call) returned.

Tool-call ids inside items (`Kind.assistant calls`, `Kind.toolResult call`)
are data the caller chose, not model ids; the code compares them.

## Which code emits each event

One step of the actor handles one command; a step emits its events in code
order.

- `created settings initial`: `ChatStateActor::spawn` / `spawn_with_pruning`,
  as the model's `initObs`. `initial` is the conversation as passed in, before
  `ChatState::new` dedups and repairs it (that repair persists nothing and
  emits nothing).
- `called c cmd`: the handle method sending its command
  (`self.cmd_tx.send(...)` in `handle.rs`), whether or not the send succeeds.
- `handled c`: `ChatStateActor::run` receiving command c from `cmd_rx`, just
  before `handle_command`.
- `answered c r`: the caller of query c getting its result:
  - `some r`: the `reply.send(...)` in `handle_command`;
  - `none`: the send in `ChatStateHandle::query` failing (actor already
    exited), emitted right after `called`; or the actor exiting with c still
    queued (its reply sender dropped), emitted by the `stopped` step.
- `messagePersisted item`: a call of `ChatPersistence::persist_message`
  (`push_message`, `push_user_message_with_repair_reason`).
- `historyReplaced items`: a call of `ChatPersistence::replace_history`
  (`rewrite_history` when a repair or prune changed something,
  `replace_conversation`, `truncate_to_prompt_index`).
- `flushed`: a call of `ChatPersistence::flush` (the `Flush` command).
- `promptIndexChanged i`: `send_event(PromptIndexChanged)` in
  `increment_prompt_index`.
- `tokensUpdated n`: `send_event(TokensUpdated)` in `record_token_usage` and
  `replace_conversation`.
- `conversationReset len`: `send_event(ConversationReset)` in
  `replace_conversation` and `truncate_to_prompt_index`.
- `stopped`: the `cancellation_token.cancelled()` branch of `run`'s `select!`
  breaking the loop. The same step drops every queued command, emitting
  `answered c none` for each queued query, in queue order.
-/

namespace ChatState

/-- What kind of conversation item, with what the code looks at. -/
inductive Kind where
  | system
  /-- A `User` item. `startsTurn`: it has a `prompt_index`, or no synthetic
  reason, or a reason whose `starts_prompt_turn()` is true (where
  `get_last_assistant_text_in_turn` stops). -/
  | user (startsTurn : Bool)
  /-- An `Assistant` item. `hasText`: its content is non-empty after trimming.
  `calls`: the ids of its tool calls, in order. -/
  | assistant (hasText : Bool) (calls : List Nat)
  /-- A `ToolResult` for tool call `call`. `cleared`: its content is the
  hard-clear placeholder. -/
  | toolResult (call : Nat) (cleared : Bool)
  /-- `BackendToolCall` or `Reasoning`. -/
  | other
  deriving DecidableEq, Repr

/-- A conversation item: its model id, kind, and `estimate_item_tokens`. -/
structure Item where
  id : Nat
  kind : Kind
  tokens : Nat
  deriving DecidableEq, Repr

/-- A `SamplingConfig`: `model` names the model (a number, not its string);
`window` is `context_window`. -/
structure Sampling where
  model : Nat
  window : Nat
  deriving DecidableEq, Repr

/-- Constructor arguments of the actor, with effective values, defaults
included. -/
inductive Setting where
  /-- The initial `SamplingConfig`: model and `context_window`. -/
  | sampling (model : Nat) (window : Nat)
  /-- `PruningConfig.enabled` and `PruningConfig.hard_clear_age_turns` (the
  other pruning fields are not read by this code). -/
  | pruning (enabled : Bool) (hardClearAgeTurns : Nat)
  deriving DecidableEq, Repr

/-- The `DanglingToolCallReason` a repair uses. -/
inductive Reason where
  | userCancelled
  | harnessHalted
  deriving DecidableEq, Repr

/-- A `ChatStateSnapshot`. `promptTexts` names cached prompt texts by the
ids of their `cachePromptText` calls. -/
structure Snapshot where
  conversation : List Item
  sampling : Sampling
  promptIndex : Nat
  totalTokens : Nat
  estimateAtLastResponse : Nat
  promptTexts : List Nat
  deriving DecidableEq, Repr

/-- The command a handle method sends, with its arguments. -/
inductive Cmd where
  /-- `push_user_message` (`userCancelled`, `ack = false`),
  `push_user_message_and_ack` (`userCancelled`, `ack = true`),
  `push_user_message_with_repair_reason` (its reason, `ack = false`). -/
  | pushUser (item : Item) (reason : Reason) (ack : Bool)
  /-- `push_assistant_response`. -/
  | pushAssistant (item : Item)
  /-- `push_tool_result`. -/
  | pushToolResult (item : Item)
  /-- `record_token_usage`: the provider's total. -/
  | recordUsage (total : Nat)
  /-- `increment_prompt_index`. -/
  | incrementPromptIndex
  /-- `update_sampling_config`. -/
  | updateSampling (s : Sampling)
  /-- `replace_conversation` (`compaction = false`) and
  `replace_conversation_for_compaction` (`true`). -/
  | replace (items : List Item) (compaction : Bool)
  /-- `cache_prompt_text`; the text is named by this call's id. -/
  | cachePromptText
  /-- `flush`. -/
  | flush
  /-- `restore_snapshot` of the snapshot returned by call `s`. -/
  | restore (s : Nat)
  /-- `begin_turn_capture`. -/
  | beginTurnCapture
  /-- `repair_dangling_after_harness_halt`. -/
  | repairAfterHalt
  /-- `get_conversation`. -/
  | getConversation
  /-- `get_prompt_index`. -/
  | getPromptIndex
  /-- `get_total_tokens`. -/
  | getTotalTokens
  /-- `get_estimated_total_tokens` / `try_get_estimated_total_tokens`. -/
  | getEstimatedTotalTokens
  /-- `get_sampling_config`. -/
  | getSamplingConfig
  /-- `snapshot`. -/
  | snapshot
  /-- `truncate_to_prompt_index`. -/
  | truncate (target : Nat)
  /-- `check_auto_compact_needed`. -/
  | checkAutoCompact (thresholdPercent : Nat)
  /-- `take_turn_messages`. -/
  | takeTurnMessages
  /-- `get_conversation_len`. -/
  | getConversationLen
  /-- `has_dangling_tool_calls`. -/
  | hasDanglingToolCalls
  /-- `get_last_assistant_text`. -/
  | getLastAssistantText
  /-- `get_last_assistant_text_in_turn`. -/
  | getLastAssistantTextInTurn
  deriving DecidableEq, Repr

/-- What the actor sent back on a query's oneshot. -/
inductive Reply where
  /-- `()`: `PushUserMessageAndAck`, `TruncateToPromptIndex`. -/
  | unit
  | conversation (items : List Item)
  | promptIndex (i : Nat)
  /-- `GetTotalTokens` and `GetEstimatedTotalTokens`. -/
  | tokens (n : Nat)
  | sampling (s : Sampling)
  | snapshot (s : Snapshot)
  /-- `CheckAutoCompactNeeded`: `some (total_tokens, context_window,
  utilization_percent)` when the threshold is reached. -/
  | autoCompact (r : Option (Nat × Nat × Nat))
  /-- `TakeTurnMessages`: `some (messages, compaction_occurred)` when a
  capture was active. -/
  | turn (r : Option (List Item × Bool))
  | length (n : Nat)
  | dangling (b : Bool)
  /-- `GetLastAssistantText(InTurn)`: the id of the assistant item whose
  text is returned. -/
  | text (item : Option Nat)
  deriving DecidableEq, Repr

/-- Caller-visible events. -/
inductive Ext where
  /-- The actor spawned with these settings and initial conversation. -/
  | created (settings : List Setting) (initial : List Item)
  /-- Call `c` of a handle method sending `cmd`. -/
  | called (c : Nat) (cmd : Cmd)
  /-- Query call `c` got `r` (`none`: the actor was gone). -/
  | answered (c : Nat) (r : Option Reply)
  /-- `ChatPersistence::persist_message(item)`. -/
  | messagePersisted (item : Item)
  /-- `ChatPersistence::replace_history(items)`. -/
  | historyReplaced (items : List Item)
  /-- `ChatPersistence::flush()`. -/
  | flushed
  /-- `ChatStateEvent::PromptIndexChanged`. -/
  | promptIndexChanged (i : Nat)
  /-- `ChatStateEvent::TokensUpdated`. -/
  | tokensUpdated (total : Nat)
  /-- `ChatStateEvent::ConversationReset`. -/
  | conversationReset (len : Nat)
  /-- The actor loop exited on cancellation. -/
  | stopped
  deriving DecidableEq, Repr

/-- Implementation events, for internal specs. -/
inductive Impl where
  /-- The actor took command `c` off the channel and handles it now. -/
  | handled (c : Nat)
  deriving DecidableEq, Repr

abbrev Event := Fvs.Ev Ext Impl

end ChatState
