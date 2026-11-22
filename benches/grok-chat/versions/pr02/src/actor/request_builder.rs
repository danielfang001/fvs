//! Request building for the ChatStateActor.
//!
//! Upstream this module turns the conversation into an API request (pruning a
//! copy, injecting reminders, image budgets). That code is not part of this
//! slice; only the shared hard-clear placeholder remains.

/// Placeholder inserted when a tool result is hard-cleared.
///
/// `pub(super)` so that `mutations.rs` can use the same string when it
/// hard-clears tool results in the retained in-memory conversation.
pub(super) const HARD_CLEAR_PLACEHOLDER: &str = "[Tool result omitted — too old]";
