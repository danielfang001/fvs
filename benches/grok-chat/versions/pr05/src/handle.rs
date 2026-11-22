//! Handle to communicate with ChatStateActor.

use tokio::sync::{mpsc, oneshot};
use xai_grok_sampling_types::{ConversationItem, DanglingToolCallReason, SamplingConfig};

use crate::commands::ChatStateCommand;
use crate::types::{AutoCompactTrigger, ChatStateSnapshot, TurnCapture};

/// Handle to communicate with ChatStateActor.
/// This is cheap to clone and can be shared across tasks.
#[derive(Clone)]
pub struct ChatStateHandle {
    cmd_tx: mpsc::UnboundedSender<ChatStateCommand>,
}

/// The chat-state actor can no longer accept commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatStateMailboxClosed;

impl std::fmt::Display for ChatStateMailboxClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("chat-state actor mailbox is closed")
    }
}

impl std::error::Error for ChatStateMailboxClosed {}

impl ChatStateHandle {
    /// Create a new handle with the given command sender.
    pub(crate) fn new(cmd_tx: mpsc::UnboundedSender<ChatStateCommand>) -> Self {
        Self { cmd_tx }
    }

    /// Create a no-op handle that discards all commands.
    /// Useful for tests and situations where chat state tracking is not needed.
    pub fn noop() -> Self {
        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        Self { cmd_tx }
    }

    // ═══ Fire-and-forget mutations ═══

    /// Push a user message into the conversation.
    pub fn push_user_message(&self, item: ConversationItem) {
        let _ = self.cmd_tx.send(ChatStateCommand::PushUserMessage { item });
    }

    /// Enqueue an ordered batch of user messages as one actor command.
    pub fn try_push_user_messages_batch(
        &self,
        items: Vec<ConversationItem>,
    ) -> Result<(), ChatStateMailboxClosed> {
        self.cmd_tx
            .send(ChatStateCommand::PushUserMessagesBatch { items })
            .map_err(|_| ChatStateMailboxClosed)
    }

    /// Enqueue an ordered batch and await acknowledgement after every item is processed.
    pub async fn push_user_messages_batch_and_ack(
        &self,
        items: Vec<ConversationItem>,
    ) -> Option<()> {
        self.query("PushUserMessagesBatchAndAck", |reply| {
            ChatStateCommand::PushUserMessagesBatchAndAck { items, reply }
        })
        .await
    }

    /// Push a user message and await acknowledgement that the chat-state actor
    /// has accepted and processed it.
    pub async fn push_user_message_and_ack(&self, item: ConversationItem) -> Option<()> {
        self.query("PushUserMessageAndAck", |reply| {
            ChatStateCommand::PushUserMessageAndAck { item, reply }
        })
        .await
    }

    /// Push a user message with an explicit dangling-repair reason.
    pub fn push_user_message_with_repair_reason(
        &self,
        item: ConversationItem,
        reason: DanglingToolCallReason,
    ) {
        let _ = self
            .cmd_tx
            .send(ChatStateCommand::PushUserMessageWithRepairReason { item, reason });
    }

    /// Record the assistant's response.
    pub fn push_assistant_response(&self, item: ConversationItem) {
        let _ = self
            .cmd_tx
            .send(ChatStateCommand::PushAssistantResponse { item });
    }

    /// Record a tool result.
    pub fn push_tool_result(&self, item: ConversationItem) {
        let _ = self.cmd_tx.send(ChatStateCommand::PushToolResult { item });
    }

    /// Persist model output already included in the provider's usage total.
    pub fn push_model_output(&self, item: ConversationItem) {
        let _ = self.cmd_tx.send(ChatStateCommand::PushModelOutput { item });
    }

    /// Persist model output whose provider response omitted usage.
    pub fn push_unreported_model_output(&self, item: ConversationItem) {
        let _ = self
            .cmd_tx
            .send(ChatStateCommand::PushUnreportedModelOutput { item });
    }

    /// Record accumulated token usage.
    pub fn record_token_usage(&self, total_tokens: u64) {
        let _ = self
            .cmd_tx
            .send(ChatStateCommand::RecordTokenUsage { total_tokens });
    }

    /// Increment prompt index (called at start of each user turn).
    pub fn increment_prompt_index(&self) {
        let _ = self.cmd_tx.send(ChatStateCommand::IncrementPromptIndex);
    }

    /// Update the sampling config (e.g., model switch).
    pub fn update_sampling_config(&self, config: SamplingConfig) {
        let _ = self
            .cmd_tx
            .send(ChatStateCommand::UpdateSamplingConfig { config });
    }

    /// Replace conversation history.
    pub fn replace_conversation(&self, items: Vec<ConversationItem>) {
        self.send_replace(items, false);
    }

    /// Replace conversation history for compaction.
    /// Sets `compaction_occurred` on the active turn capture.
    pub fn replace_conversation_for_compaction(&self, items: Vec<ConversationItem>) {
        self.send_replace(items, true);
    }

    fn send_replace(&self, items: Vec<ConversationItem>, is_compaction: bool) {
        let _ = self.cmd_tx.send(ChatStateCommand::ReplaceConversation {
            items,
            is_compaction,
        });
    }

    /// Cache prompt text for rewind preview.
    pub fn cache_prompt_text(&self, text: String) {
        let _ = self.cmd_tx.send(ChatStateCommand::CachePromptText { text });
    }

    /// Flush pending persistence writes to disk.
    pub fn flush(&self) {
        let _ = self.cmd_tx.send(ChatStateCommand::Flush);
    }

    /// Restore from a snapshot.
    pub fn restore_snapshot(&self, snapshot: ChatStateSnapshot) {
        let _ = self
            .cmd_tx
            .send(ChatStateCommand::RestoreSnapshot(Box::new(snapshot)));
    }

    /// Begin capturing turn messages. Call at the start of a real user turn
    /// (in `handle_prompt`), before `push_user_message`.
    pub fn begin_turn_capture(&self) {
        let _ = self.cmd_tx.send(ChatStateCommand::BeginTurnCapture);
    }

    /// Repair dangling tool calls after a harness-initiated halt.
    pub fn repair_dangling_after_harness_halt(&self, class: &'static str) {
        let _ = self
            .cmd_tx
            .send(ChatStateCommand::RepairDanglingAfterHarnessHalt { class });
    }

    /// Drop a trailing continue reminder whose continuation will never
    /// sample. Fire-and-forget; mailbox order puts the pop before any
    /// subsequent command's view of history.
    pub fn pop_stranded_continue_reminder(&self) {
        let _ = self
            .cmd_tx
            .send(ChatStateCommand::PopStrandedContinueReminder);
    }

    // ═══ Async queries (via oneshot) ═══

    /// Send a query to the actor and await the reply.
    ///
    /// Returns `None` when the actor is dead (channel send failure or reply
    /// dropped due to panic/cancellation). Both failure modes are logged at
    /// `error` level with `cmd_name` for post-mortem diagnostics.
    async fn query<T>(
        &self,
        cmd_name: &str,
        make_cmd: impl FnOnce(oneshot::Sender<T>) -> ChatStateCommand,
    ) -> Option<T> {
        let (tx, rx) = oneshot::channel();
        if self.cmd_tx.send(make_cmd(tx)).is_err() {
            tracing::error!(cmd_name, "ChatStateActor dead: send failed");
            return None;
        }
        match rx.await {
            Ok(v) => Some(v),
            Err(_) => {
                tracing::error!(cmd_name, "ChatStateActor dead: reply dropped");
                None
            }
        }
    }

    /// Get a clone of the full conversation.
    pub async fn get_conversation(&self) -> Vec<ConversationItem> {
        self.query("GetConversation", |reply| {
            ChatStateCommand::GetConversation { reply }
        })
        .await
        .unwrap_or_default()
    }

    /// Get current prompt index.
    pub async fn get_prompt_index(&self) -> usize {
        self.query("GetPromptIndex", |reply| ChatStateCommand::GetPromptIndex {
            reply,
        })
        .await
        .unwrap_or(0)
    }

    /// Get total accumulated tokens.
    pub async fn get_total_tokens(&self) -> u64 {
        self.query("GetTotalTokens", |reply| ChatStateCommand::GetTotalTokens {
            reply,
        })
        .await
        .unwrap_or(0)
    }

    /// `total_tokens` plus bytes/4 estimate of tool results pushed since the
    /// last model response. Used by `check_preflight_overflow`.
    pub async fn get_estimated_total_tokens(&self) -> u64 {
        self.try_get_estimated_total_tokens().await.unwrap_or(0)
    }

    /// The same count, distinguishing "nothing yet" from "the actor did not
    /// answer": a caller that reports occupancy cannot treat an unreadable
    /// actor as an empty context.
    pub async fn try_get_estimated_total_tokens(&self) -> Option<u64> {
        self.query("GetEstimatedTotalTokens", |reply| {
            ChatStateCommand::GetEstimatedTotalTokens { reply }
        })
        .await
    }

    /// Get sampling config.
    pub async fn get_sampling_config(&self) -> Option<SamplingConfig> {
        self.query("GetSamplingConfig", |reply| {
            ChatStateCommand::GetSamplingConfig { reply }
        })
        .await
    }

    /// Snapshot state for forking or rewind.
    pub async fn snapshot(&self) -> Option<ChatStateSnapshot> {
        self.query("Snapshot", |reply| ChatStateCommand::Snapshot { reply })
            .await
    }

    /// Truncate conversation to a target prompt index (for rewind).
    pub async fn truncate_to_prompt_index(&self, target: usize) {
        self.query("TruncateToPromptIndex", |reply| {
            ChatStateCommand::TruncateToPromptIndex {
                target_prompt_index: target,
                reply,
            }
        })
        .await;
    }

    /// Take the accumulated turn messages and end the capture.
    /// Returns `None` if no capture was active.
    pub async fn take_turn_messages(&self) -> Option<TurnCapture> {
        self.query("TakeTurnMessages", |reply| {
            ChatStateCommand::TakeTurnMessages { reply }
        })
        .await
        .flatten()
    }

    /// Check if auto-compact is needed.
    pub async fn check_auto_compact_needed(
        &self,
        threshold_percent: u8,
    ) -> Option<AutoCompactTrigger> {
        self.query("CheckAutoCompactNeeded", |reply| {
            ChatStateCommand::CheckAutoCompactNeeded {
                threshold_percent,
                reply,
            }
        })
        .await
        .flatten()
    }

    // ═══ Narrow targeted queries ═══

    /// Get the number of items in the conversation.
    ///
    /// Cheaper than [`get_conversation`] when only the length is needed —
    /// the actor returns a single `usize` without cloning any items.
    pub async fn get_conversation_len(&self) -> usize {
        self.query("GetConversationLen", |reply| {
            ChatStateCommand::GetConversationLen { reply }
        })
        .await
        .unwrap_or(0)
    }

    /// Whether any assistant tool call lacks a matching `ToolResult` (the
    /// dangling-tool-call repair would fire on the next request build).
    ///
    /// Returns `false` if the actor is dead. Cheaper than [`get_conversation`]
    /// — the actor scans in place and returns a single `bool`.
    pub async fn has_dangling_tool_calls(&self) -> bool {
        self.query("HasDanglingToolCalls", |reply| {
            ChatStateCommand::HasDanglingToolCalls { reply }
        })
        .await
        .unwrap_or(false)
    }

    /// Get the text content of the last assistant message with non-empty text.
    ///
    /// Returns `None` if no such message exists or the actor is dead.
    /// Cheaper than [`get_conversation`] when only the final assistant
    /// response text is needed.
    pub async fn get_last_assistant_text(&self) -> Option<String> {
        self.query("GetLastAssistantText", |reply| {
            ChatStateCommand::GetLastAssistantText { reply }
        })
        .await
        .flatten()
    }

    /// Joins trailing assistant segments: the seek for the last assistant
    /// text walks past mid-turn synthetics (old-query semantics); the join
    /// then crosses only `SyntheticReason::LengthContinue` user items and
    /// `Reasoning` — anything else bounds it. `None` when no trailing text
    /// or the actor is dead; equals [`Self::get_last_assistant_text`] for a
    /// normal turn.
    pub async fn get_trailing_assistant_report(&self) -> Option<String> {
        self.query("GetTrailingAssistantReport", |reply| {
            ChatStateCommand::GetTrailingAssistantReport { reply }
        })
        .await
        .flatten()
    }

    /// Get the current turn's last assistant message text, or `None` when the
    /// turn produced none (or the actor is dead). Turn-scoped, unlike
    /// [`get_last_assistant_text`], and cheaper than [`get_conversation`].
    ///
    /// [`get_conversation`]: Self::get_conversation
    /// [`get_last_assistant_text`]: Self::get_last_assistant_text
    pub async fn get_last_assistant_text_in_turn(&self) -> Option<String> {
        self.query("GetLastAssistantTextInTurn", |reply| {
            ChatStateCommand::GetLastAssistantTextInTurn { reply }
        })
        .await
        .flatten()
    }

    /// Concatenate every non-empty assistant message in the current turn
    /// (`"\n"`-joined), or `None` when the turn produced none (or the actor is
    /// dead). Same turn boundary as [`get_last_assistant_text_in_turn`].
    ///
    /// [`get_last_assistant_text_in_turn`]: Self::get_last_assistant_text_in_turn
    pub async fn get_assistant_text_in_turn(&self) -> Option<String> {
        self.query("GetAssistantTextInTurn", |reply| {
            ChatStateCommand::GetAssistantTextInTurn { reply }
        })
        .await
        .flatten()
    }

}
