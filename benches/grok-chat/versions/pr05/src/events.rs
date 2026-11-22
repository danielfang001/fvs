//! Events emitted by the ChatStateActor.

/// Events emitted by the ChatStateActor to the session main loop.
///
/// Persistence is handled internally by the actor — these events are for
/// session-level coordination only.
#[derive(Debug, Clone)]
pub enum ChatStateEvent {
    /// Prompt index changed (session uses this to update hunk tracker attribution).
    PromptIndexChanged { new_index: usize },

    /// Token count updated (session uses this for notification meta,
    /// auto-compact threshold checks).
    TokensUpdated { total_tokens: u64 },

    /// Conversation was replaced (compaction/rewind) — session may need to
    /// reset idle-flush counters, memory injection flags, etc.
    ConversationReset { new_len: usize },
}
