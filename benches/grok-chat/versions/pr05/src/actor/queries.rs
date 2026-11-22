//! Query handlers for the ChatStateActor.

use super::ChatStateActor;
use crate::events::ChatStateEvent;
use crate::types::{AutoCompactTrigger, ChatStateSnapshot};

impl ChatStateActor {
    /// Take a full snapshot of the actor's state.
    pub(super) fn snapshot(&self) -> ChatStateSnapshot {
        ChatStateSnapshot {
            conversation: self.state.conversation.clone(),
            sampling_config: self.state.sampling_config.clone(),
            prompt_index: self.state.prompt_index,
            total_tokens: self.state.total_tokens,
            estimate_at_last_response: self.state.estimate_at_last_response,
            prompt_texts: self.state.prompt_texts.clone(),
        }
    }

    /// Truncate conversation to a target prompt index (rewind).
    ///
    /// Walks the conversation to find the Nth `User` item (where N =
    /// `target_prompt_index`), truncates everything from that point onward,
    /// truncates `prompt_texts` to match, persists, and emits `ConversationReset`.
    ///
    /// Prompt index semantics:
    /// - 0 = no user turns have started (only system message, if any)
    /// - 1 = one user turn completed
    /// - N = N user turns completed
    ///
    /// Truncating to `target_prompt_index = 1` keeps only items up to (but not
    /// including) the 2nd `User` message.
    pub(super) fn truncate_to_prompt_index(&mut self, target_prompt_index: usize) {
        if target_prompt_index >= self.state.prompt_index {
            // Nothing to truncate — already at or before the target.
            return;
        }

        // Find the conversation position of the Nth User item.
        // Items before that position are kept; from that position onward removed.
        let mut user_count = 0;
        let mut truncate_at = self.state.conversation.len();

        for (i, item) in self.state.conversation.iter().enumerate() {
            if matches!(item, xai_grok_sampling_types::ConversationItem::User(_)) {
                if user_count == target_prompt_index {
                    truncate_at = i;
                    break;
                }
                user_count += 1;
            }
        }

        self.state.conversation.truncate(truncate_at);
        self.state.prompt_texts.truncate(target_prompt_index);
        self.state.prompt_index = target_prompt_index;
        let base_estimate = super::state::estimate_conversation_tokens(&self.state.conversation);
        self.state.total_tokens = self.reseed_total_tokens(base_estimate);
        self.state.estimated_tokens_since_model = 0;
        self.state.estimate_at_last_response = base_estimate;

        self.persistence.replace_history(&self.state.conversation);

        self.send_event(ChatStateEvent::ConversationReset {
            new_len: self.state.conversation.len(),
        });
    }

    /// Check if auto-compact is needed based on token utilization.
    ///
    /// Returns `Some(AutoCompactTrigger)` if `total_tokens` exceeds
    /// `context_window * threshold_percent / 100`, otherwise `None`.
    pub(super) fn check_auto_compact_needed(
        &self,
        threshold_percent: u8,
    ) -> Option<AutoCompactTrigger> {
        let context_window = self.state.sampling_config.context_window;
        let cw = context_window.get();

        if xai_token_estimation::exceeds_threshold(self.state.total_tokens, cw, threshold_percent) {
            let utilization_percent =
                xai_token_estimation::usage_percentage_truncated_u8(self.state.total_tokens, cw);
            Some(AutoCompactTrigger {
                total_tokens: self.state.total_tokens,
                context_window,
                utilization_percent,
            })
        } else {
            None
        }
    }

    // ─── Narrow targeted queries ─────────────────────────────────────────────

    /// Return the number of items in the conversation.
    pub(super) fn get_conversation_len(&self) -> usize {
        self.state.conversation.len()
    }

    /// Whether the conversation has any assistant tool call without a matching
    /// `ToolResult` (the dangling-tool-call repair would fire on the next build).
    pub(super) fn has_dangling_tool_calls(&self) -> bool {
        xai_grok_sampling_types::has_dangling_tool_calls(&self.state.conversation)
    }

    /// Return the text content of the last assistant message with non-empty text.
    ///
    /// Walks the conversation backwards and returns the first `Assistant` item
    /// whose `content` field is non-empty after trimming. Returns `None` when
    /// no such item exists.
    pub(super) fn get_last_assistant_text(&self) -> Option<String> {
        self.state.conversation.iter().rev().find_map(|item| {
            if let xai_grok_sampling_types::ConversationItem::Assistant(a) = item
                && !a.content.trim().is_empty()
            {
                return Some(a.content.as_ref().to_owned());
            }
            None
        })
    }

    /// Reassemble a Length-salvaged report: the turn's last assistant text
    /// (same seek as [`Self::get_last_assistant_text_in_turn`], walking past
    /// mid-turn synthetics and tool items), then earlier segments joined
    /// backwards across `Reasoning` and `LengthContinue` user items only.
    /// Joined forward with no separator — Length cuts mid-token and
    /// continuations carry their own whitespace.
    pub(super) fn get_trailing_assistant_report(&self) -> Option<String> {
        let mut items = self.state.conversation.iter().rev();
        let mut segments: Vec<&str> = Vec::new();
        // Seek the last assistant text of this turn, old-query semantics.
        // A tool-call-carrying item is still a joinable segment: a
        // continuation may finish the cut sentence and then call a tool.
        for item in items.by_ref() {
            match item {
                xai_grok_sampling_types::ConversationItem::Assistant(a)
                    if !a.content.trim().is_empty() =>
                {
                    segments.push(a.content.as_ref());
                    break;
                }
                xai_grok_sampling_types::ConversationItem::User(u)
                    if u.prompt_index.is_some()
                        || u.synthetic_reason
                            .as_ref()
                            .is_none_or(|r| r.starts_prompt_turn()) =>
                {
                    return None;
                }
                _ => {}
            }
        }
        // Join earlier salvage segments. The reminder is injected only on
        // the first continue, so later segments sit adjacent (with at most
        // `Reasoning` siblings between) — bare-`Reasoning` adjacency must
        // join or a multi-continue report loses every middle segment.
        for item in items {
            match item {
                xai_grok_sampling_types::ConversationItem::Assistant(a) => {
                    // An earlier tool-call step is a real boundary.
                    if !a.tool_calls.is_empty() {
                        break;
                    }
                    if !a.content.trim().is_empty() {
                        segments.push(a.content.as_ref());
                    }
                }
                // Committed between salvage segments on reasoning models;
                // not report content, not a boundary.
                xai_grok_sampling_types::ConversationItem::Reasoning(_) => {}
                // Join only across the salvage reminder; any other reminder
                // separates distinct answers.
                xai_grok_sampling_types::ConversationItem::User(u)
                    if u.synthetic_reason
                        == Some(xai_grok_sampling_types::SyntheticReason::LengthContinue) => {}
                // Boundary — deliberately including `BackendToolCall`: a
                // hosted-tool step between segments is a real step boundary.
                _ => break,
            }
        }
        if segments.is_empty() {
            return None;
        }
        Some(segments.iter().rev().copied().collect())
    }

    /// Non-empty assistant texts in the current turn, chronological.
    ///
    /// The backwards walk stops at the turn boundary (a user item with
    /// `prompt_index` set, a genuine user message, or a synthetic reason with
    /// [`SyntheticReason::starts_prompt_turn`]); mid-turn synthetic injections
    /// are walked past. Whitespace-only assistant items are skipped.
    ///
    /// [`SyntheticReason::starts_prompt_turn`]: xai_grok_sampling_types::SyntheticReason::starts_prompt_turn
    fn assistant_texts_in_turn(&self) -> Vec<String> {
        let mut texts = Vec::new();
        for item in self.state.conversation.iter().rev() {
            match item {
                xai_grok_sampling_types::ConversationItem::Assistant(a)
                    if !a.content.trim().is_empty() =>
                {
                    texts.push(a.content.as_ref().to_owned());
                }
                xai_grok_sampling_types::ConversationItem::User(u)
                    if u.prompt_index.is_some()
                        || u.synthetic_reason
                            .as_ref()
                            .is_none_or(|r| r.starts_prompt_turn()) =>
                {
                    break;
                }
                _ => {}
            }
        }
        texts.reverse();
        texts
    }

    /// Return the current turn's last assistant message with non-empty text, or
    /// `None` when the turn produced none.
    ///
    /// Like [`Self::get_last_assistant_text`], but bounded to the current prompt
    /// turn; see [`Self::assistant_texts_in_turn`].
    pub(super) fn get_last_assistant_text_in_turn(&self) -> Option<String> {
        self.assistant_texts_in_turn().pop()
    }

    /// Concatenate every non-empty assistant message in the current turn
    /// (chronological, `"\n"`-joined), or `None` when the turn produced none.
    ///
    /// Same turn-boundary rules as [`Self::get_last_assistant_text_in_turn`].
    /// Use this for turn-scoped export that must keep earlier bubbles of a
    /// multi-round tool turn, not only the last.
    pub(super) fn get_assistant_text_in_turn(&self) -> Option<String> {
        let texts = self.assistant_texts_in_turn();
        if texts.is_empty() {
            None
        } else {
            Some(texts.join("\n"))
        }
    }


}
