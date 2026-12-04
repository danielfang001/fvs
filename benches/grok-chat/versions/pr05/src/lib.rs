//! xai-chat-state — Actor-based chat state management for xAI agents.
//!
//! A slice of grok-build's `xai-chat-state` crate: the actor that owns the
//! conversation history and its token accounting. The session talks to it
//! through a cloneable [`ChatStateHandle`]; every command is processed in
//! order by one tokio task, so the state needs no locks.
//!
//! ```text
//! ┌────────────────┐                  ┌──────────────────────────────────────┐
//! │ SessionActor   │ ─── Command ───▶ │        ChatStateActor                │
//! │  (push_user,   │                  │  (runs in dedicated tokio task)      │
//! │   record_usage)│                  │                                      │
//! └────────────────┘                  │  State (no locks needed):            │
//!                                     │  - conversation: Vec<ConversationItem>│
//! ┌────────────────┐                  │  - sampling_config: SamplingConfig   │
//! │   Query (e.g.  │ ── Cmd+Oneshot ─▶│  - prompt_index: usize              │
//! │  get_conv)     │ ◀── Response ────│  - total_tokens: u64                │
//! └────────────────┘                  │                                      │
//!                                     │         │ ChatStateEvent             │
//!                                     │         ▼                            │
//!                                     │  ┌──────────────────┐               │
//!                                     │  │ event_tx         │───▶ Session   │
//!                                     │  └──────────────────┘               │
//!                                     └──────────────────────────────────────┘
//! ```

pub mod actor;
pub mod commands;
pub mod events;
pub mod handle;
pub mod persistence;
pub mod types;

// Re-export main types for convenience
pub use actor::ChatStateActor;
pub use actor::state::{estimate_conversation_tokens, estimate_item_tokens, estimate_messages_tokens};
pub use events::ChatStateEvent;
pub use handle::{ChatStateHandle, ChatStateMailboxClosed};
pub use persistence::{
    ChatPersistence, MockChatPersistence, MockPersistenceReceiver, NullChatPersistence,
    PersistenceRecord,
};
pub use types::*;
