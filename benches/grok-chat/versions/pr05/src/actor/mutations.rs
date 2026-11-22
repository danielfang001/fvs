//! Mutation handlers for the ChatStateActor.

use xai_grok_sampling_types::{
    ContentPart, ConversationItem, DanglingToolCallReason, dedup_duplicate_tool_results,
    repair_dangling_tool_calls,
};

use super::ChatStateActor;
use super::request_builder::HARD_CLEAR_PLACEHOLDER;
use crate::events::ChatStateEvent;
use crate::types::ChatStateSnapshot;

/// Static string label for tracing on `ConversationItem` (avoids pulling
/// the `Role` enum into the format string).
fn item_kind_str(item: &ConversationItem) -> &'static str {
    match item {
        ConversationItem::System(_) => "system",
        ConversationItem::User(_) => "user",
        ConversationItem::Assistant(_) => "assistant",
        ConversationItem::ToolResult(_) => "tool_result",
        ConversationItem::BackendToolCall(_) => "backend_tool_call",
        ConversationItem::Reasoning(_) => "reasoning",
    }
}

/// The derived-state matrix for in-place history rewrites: each kind picks
/// its turn-capture handling and persistence flavor here instead of
/// hand-rolling the sequence. Item-count-CHANGING rewrites (compaction,
/// rewind, …) use [`ChatStateActor::replace_conversation`] instead, which
/// also reseeds token totals.
#[derive(Clone, Copy, Debug)]
pub(super) enum HistoryRewrite {
    /// Dedup / dangling-tool-call repair: may add or remove items ahead of
    /// an active capture's boundary → snapshot + rebase. Token totals
    /// untouched.
    IntegrityRepair,
    /// Old tool-result hard-clear: content shrinks, item count and ordering
    /// unchanged → capture offsets stay valid. Token totals untouched.
    RetainedPrune,
}

impl ChatStateActor {
    /// Apply `mutate` to the conversation and drive the derived-state matrix
    /// for `kind` (see [`HistoryRewrite`]). Persists only when `mutate`
    /// reports a nonzero change count. Returns that count.
    pub(super) fn rewrite_history(
        &mut self,
        kind: HistoryRewrite,
        mutate: impl FnOnce(&mut Vec<ConversationItem>) -> usize,
    ) -> usize {
        let snapshots_capture = matches!(kind, HistoryRewrite::IntegrityRepair);
        if snapshots_capture {
            self.snapshot_turn_slice();
        }
        let changed = mutate(&mut self.state.conversation);
        if changed > 0 {
            match kind {
                HistoryRewrite::IntegrityRepair | HistoryRewrite::RetainedPrune => {
                    self.persistence.replace_history(&self.state.conversation);
                }
            }
        }
        if snapshots_capture {
            self.rebase_turn_capture_offset();
        }
        changed
    }

    /// Repair any dangling tool calls in the conversation and persist the fix.
    ///
    /// A "dangling" tool call is an assistant message with tool call IDs that
    /// lack matching `ToolResult` entries. This can happen when:
    /// - The user cancels (Ctrl+C) mid-tool-execution in a live session
    /// - The process crashes between pushing the assistant and tool results
    /// - The tokio task is aborted at an `.await` point
    ///
    /// This method repairs the state in-place and persists the fix to disk.
    /// It is idempotent — calling it on a clean conversation is a cheap no-op
    /// (single forward scan, no allocations).
    ///
    /// Only call at write boundaries where the previous turn is definitively
    /// over (`ChatState::new()`, `push_user_message()`, `BuildConversationRequest`).
    /// Do NOT call from read handlers — background tasks run concurrently with
    /// tool execution and would misidentify in-flight calls as dangling.
    #[allow(dead_code)] // called by request building, which is outside this slice
    pub(super) fn ensure_conversation_integrity(&mut self) {
        self.ensure_conversation_integrity_with_reason(DanglingToolCallReason::UserCancelled);
    }

    /// Like [`Self::ensure_conversation_integrity`] but takes an explicit reason.
    pub(super) fn ensure_conversation_integrity_with_reason(
        &mut self,
        reason: DanglingToolCallReason,
    ) {
        self.rewrite_history(HistoryRewrite::IntegrityRepair, |conversation| {
            let deduped = dedup_duplicate_tool_results(conversation);
            if deduped > 0 {
                tracing::info!(
                    deduped_count = deduped,
                    "Removed duplicate tool results in conversation"
                );
            }
            let repaired = repair_dangling_tool_calls(conversation, reason);
            if repaired > 0 || deduped > 0 {
                tracing::info!(
                    repaired_count = repaired,
                    "Repaired dangling tool calls in conversation"
                );
            }
            repaired + deduped
        });
    }

    /// Repair dangling tool calls after a harness-initiated halt: the
    /// shell's cancel teardown calls this eagerly so the on-disk tail is
    /// clean even if the session ends there; the next push (see
    /// [`Self::push_user_message_with_repair_reason`]) repairs the same way
    /// lazily as a backstop.
    pub(super) fn repair_dangling_after_harness_halt(&mut self, class: &'static str) {
        self.pop_stranded_continue_reminder();
        self.ensure_conversation_integrity_with_reason(DanglingToolCallReason::HarnessHalted {
            class,
        });
    }

    /// Drop a trailing continue reminder whose continuation will never
    /// sample. Only called where the turn is known dead (harness halt, or a
    /// new real user prompt arriving) — a live reminder awaiting its
    /// continuation must survive the per-build integrity repair.
    /// `IntegrityRepair` leaves token totals untouched, so the reminder's
    /// push-time estimate lingers until the next provider usage reseeds it —
    /// a small, safe-direction overcount.
    pub(super) fn pop_stranded_continue_reminder(&mut self) {
        if !matches!(
            self.state.conversation.last(),
            Some(xai_grok_sampling_types::ConversationItem::User(u))
                if u.synthetic_reason
                    == Some(xai_grok_sampling_types::SyntheticReason::LengthContinue)
        ) {
            return;
        }
        self.rewrite_history(HistoryRewrite::IntegrityRepair, |conversation| {
            let mut stranded = 0;
            while matches!(
                conversation.last(),
                Some(xai_grok_sampling_types::ConversationItem::User(u))
                    if u.synthetic_reason
                        == Some(xai_grok_sampling_types::SyntheticReason::LengthContinue)
            ) {
                conversation.pop();
                stranded += 1;
            }
            tracing::info!(stranded, "Dropped stranded length-continue reminder");
            stranded
        });
    }

    /// Push any conversation item (user, assistant, or tool result) and persist it.
    pub(super) fn push_message(&mut self, item: ConversationItem) {
        let count_in_delta = !matches!(item, ConversationItem::Assistant(_));
        if count_in_delta {
            let estimated_tokens = super::state::estimate_item_tokens(&item);
            self.state.estimated_tokens_since_model += estimated_tokens;
            tracing::debug!(
                item_kind = item_kind_str(&item),
                estimated_tokens_delta = estimated_tokens,
                estimated_total = self.state.total_tokens + self.state.estimated_tokens_since_model,
                model_reported_total = self.state.total_tokens,
                "ChatState: push_message updated estimated_tokens_since_model"
            );
        }
        self.persist_and_push_message(item);
    }

    /// Persist model output already included in the provider's usage total.
    pub(super) fn push_model_output(&mut self, item: ConversationItem) {
        self.persist_and_push_message(item);
    }

    /// Persist model output whose provider response omitted usage.
    pub(super) fn push_unreported_model_output(&mut self, item: ConversationItem) {
        self.state.estimated_tokens_since_model += super::state::estimate_item_tokens(&item);
        self.persist_and_push_message(item);
    }

    fn persist_and_push_message(&mut self, item: ConversationItem) {
        self.persistence.persist_message(&item);
        self.state.conversation.push(item);
    }

    /// Push a user message, ensuring conversation integrity first.
    ///
    /// When the user cancels a turn while the model was executing parallel
    /// tool calls, the conversation may have dangling tool call IDs. This
    /// method repairs them before appending the new message so the on-disk
    /// and in-memory state stay consistent.
    ///
    /// Also runs [`prune_retained_conversation`] to eagerly hard-clear very
    /// old tool results from the in-memory state, bounding long-session
    /// retained memory without waiting for the context-window threshold.
    pub(super) fn push_user_message(&mut self, item: ConversationItem) {
        self.push_user_message_with_repair_reason(item, DanglingToolCallReason::UserCancelled);
    }

    /// Like [`Self::push_user_message`] but takes an explicit repair reason.
    pub(super) fn push_user_message_with_repair_reason(
        &mut self,
        item: ConversationItem,
        reason: DanglingToolCallReason,
    ) {
        // A turn-starting user item (same predicate as the trailing-report
        // walk) or a mid-turn user input (recovery prompt, stop-hook
        // feedback, goal directive, directory switch, drained interjection)
        // landing on a trailing continue reminder means the continuation is
        // dead — the stranded reminder must not sit before the new
        // instruction, or be buried by it. A live reminder is never trailing
        // at these pushes: its continuation is still in flight (interjection
        // drains are deferred while one is).
        {
            use xai_grok_sampling_types::SyntheticReason as R;
            if matches!(
                &item,
                ConversationItem::User(u)
                    if u.synthetic_reason.as_ref().is_none_or(|r| r.starts_prompt_turn())
                        || matches!(
                            u.synthetic_reason,
                            Some(
                                R::AutoRecovery
                                    | R::StopHookFeedback
                                    | R::GoalSummary
                                    | R::WorkingDirectorySwitch
                                    | R::Interjection
                            )
                        )
            ) {
                self.pop_stranded_continue_reminder();
            }
        }
        self.ensure_conversation_integrity_with_reason(reason);
        let estimated_tokens = super::state::estimate_item_tokens(&item);
        self.state.estimated_tokens_since_model += estimated_tokens;
        tracing::debug!(
            item_kind = item_kind_str(&item),
            estimated_tokens_delta = estimated_tokens,
            estimated_total = self.state.total_tokens + self.state.estimated_tokens_since_model,
            model_reported_total = self.state.total_tokens,
            "ChatState: push_user_message updated estimated_tokens_since_model"
        );
        self.persistence.persist_message(&item);
        self.state.conversation.push(item);
        self.prune_retained_conversation();
    }

    /// Eagerly hard-clear tool results from very old turns in the retained
    /// in-memory conversation, freeing the actual string bytes.
    ///
    /// Unlike the API-copy pruning in `build_conversation_request` (which runs
    /// on a *clone* only when context > 50% full), this operates on
    /// `self.state.conversation` directly and runs after every user turn.
    ///
    /// # What this does
    ///
    /// Only **hard-clears** are applied (no soft-trim).  Soft-trimming is a
    /// context-management operation that changes what the model sees;
    /// hard-clearing is a memory-management operation that replaces content
    /// that is so old the model should not need it again.  The threshold is
    /// controlled by `PruningConfig::hard_clear_age_turns`.
    ///
    /// # Retained-memory measurement
    ///
    /// When any clearing occurs, a `tracing::debug!` event reports:
    /// - `hard_cleared` — number of tool results cleared
    /// - `bytes_freed` — approximate bytes recovered (sum of content lengths)
    /// - `conversation_len` — total item count after the pass
    ///
    /// # Synthetic User items and turn-age accuracy
    ///
    /// The shell can inject synthetic `User` items mid-turn (e.g. system
    /// corrective warnings) without calling `increment_prompt_index`.  These
    /// do not represent real user turns.  The backward scan here counts every
    /// `User` item as a turn boundary, so synthetic items would normally cause
    /// old tool results to appear older than they really are.
    ///
    /// This is compensated by raising the effective clearing threshold by the
    /// number of synthetic User items (`total_user_items - prompt_index`).
    /// The result: a tool result is never cleared before `hard_clear_age_turns`
    /// REAL turns have elapsed, even in sessions with many synthetic messages.
    ///
    /// # Replay / rewind correctness
    ///
    /// `updates.jsonl` is **never touched**, so cross-compaction
    /// `replay_to_prompt` is unaffected.  The pruned `chat_history.jsonl`
    /// on disk mirrors the in-memory state — both lose old bulk content but
    /// `updates.jsonl` retains the original data for replay.
    pub(super) fn prune_retained_conversation(&mut self) -> usize {
        if !self.pruning_config.enabled {
            return 0;
        }
        // Fast exit: not enough turns have elapsed for any hard-clear to apply.
        if self.state.prompt_index < self.pruning_config.hard_clear_age_turns {
            return 0;
        }

        // Compute how many synthetic User items exist (system reminders, etc.).
        // Synthetic User items are NOT real user turns — they are injected by the
        // shell mid-turn and do not increment `prompt_index`.  The naive backward
        // scan counts every User item as a turn boundary, so synthetic items make
        // old tool results appear older than they really are and can cause
        // premature hard-clears.
        //
        // Fix: raise the effective clearing threshold by the number of synthetic
        // User items.  This guarantees a tool result is never cleared before
        // `hard_clear_age_turns` REAL turns have elapsed, regardless of how many
        // synthetic messages the session contains.
        let total_user_items = self
            .state
            .conversation
            .iter()
            .filter(|i| matches!(i, ConversationItem::User(_)))
            .count();
        let synthetic_count = total_user_items.saturating_sub(self.state.prompt_index);
        let effective_threshold = self
            .pruning_config
            .hard_clear_age_turns
            .saturating_add(synthetic_count);

        let before_bytes = self.conversation_content_bytes();
        let cleared = self.rewrite_history(HistoryRewrite::RetainedPrune, |conversation| {
            let mut cleared = 0usize;
            let mut turn_from_end: usize = 0;
            let mut seen_first_user = false;

            for i in (0..conversation.len()).rev() {
                if matches!(&conversation[i], ConversationItem::User(_)) {
                    if seen_first_user {
                        turn_from_end += 1;
                    }
                    seen_first_user = true;
                    continue;
                }

                let ConversationItem::ToolResult(tr) = &mut conversation[i] else {
                    continue;
                };

                if turn_from_end < effective_threshold {
                    continue;
                }

                if tr.content.as_ref() != HARD_CLEAR_PLACEHOLDER {
                    tr.content = std::sync::Arc::<str>::from(HARD_CLEAR_PLACEHOLDER);
                    cleared += 1;
                }
            }
            cleared
        });

        if cleared > 0 {
            let after_bytes = self.conversation_content_bytes();
            tracing::debug!(
                hard_cleared = cleared,
                bytes_freed = before_bytes.saturating_sub(after_bytes),
                conversation_len = self.state.conversation.len(),
                "ChatState: in-memory tool-result prune"
            );
        }

        cleared
    }

    /// Approximate byte footprint of all string content in the conversation.
    ///
    /// Used for before/after measurement logging when pruning runs.
    /// Sums the byte lengths of all string fields; does not allocate.
    fn conversation_content_bytes(&self) -> usize {
        self.state
            .conversation
            .iter()
            .map(|item| match item {
                ConversationItem::System(s) => s.content.len(),
                ConversationItem::User(u) => u
                    .content
                    .iter()
                    .map(|p| match p {
                        ContentPart::Text { text } => text.len(),
                        ContentPart::Image { url } => url.len(),
                    })
                    .sum::<usize>(),
                ConversationItem::Assistant(a) => a.content.len(),
                ConversationItem::ToolResult(tr) => tr.content.len(),
                ConversationItem::BackendToolCall(b) => b.text_summary().len(),
                ConversationItem::Reasoning(r) => {
                    xai_grok_sampling_types::reasoning_item_text(r).len()
                        + r.encrypted_content.as_deref().map(str::len).unwrap_or(0)
                }
            })
            .sum()
    }

    /// Record accumulated token usage and emit an event.
    pub(super) fn record_token_usage(&mut self, total_tokens: u64) {
        self.state.estimated_tokens_since_model = 0;
        self.state.estimate_at_last_response =
            super::state::estimate_conversation_tokens(&self.state.conversation);
        self.state.total_tokens = total_tokens;
        self.send_event(ChatStateEvent::TokensUpdated { total_tokens });
    }

    pub(super) fn increment_prompt_index(&mut self) {
        self.state.prompt_index += 1;
        self.send_event(ChatStateEvent::PromptIndexChanged {
            new_index: self.state.prompt_index,
        });
    }

    /// Reseed for `total_tokens` after a conversation rewrite (compaction,
    /// rewind, mode switch, goal-directive prune): the raw `base_estimate`
    /// scaled by the provider-confirmed ratio (`total_tokens ÷
    /// estimate_at_last_response`), capped at the pre-rewrite total (see
    /// `COMPACTION.md`).
    pub(super) fn reseed_total_tokens(&self, base_estimate: u64) -> u64 {
        let pre_replace_total = self.state.total_tokens;
        let mut estimated_tokens =
            if pre_replace_total > 0 && self.state.estimate_at_last_response > 0 {
                let ratio = pre_replace_total as f64 / self.state.estimate_at_last_response as f64;
                (base_estimate as f64 * ratio).round() as u64
            } else {
                base_estimate
            };
        // Over-counting fires premature compaction; an under-count self-heals
        // on the next model response.
        if pre_replace_total > 0 {
            estimated_tokens = estimated_tokens.min(pre_replace_total);
        }
        estimated_tokens
    }

    /// Replace the entire conversation, persist, re-estimate `total_tokens`
    /// via [`Self::reseed_total_tokens`], and emit reset + token-update events.
    /// `is_compaction` only marks the turn capture; the reseed math is the
    /// same for every rewrite.
    pub(super) fn replace_conversation(
        &mut self,
        items: Vec<ConversationItem>,
        is_compaction: bool,
    ) {
        self.snapshot_turn_slice();
        if is_compaction && let Some(cap) = &mut self.state.turn_capture {
            cap.compaction_occurred = true;
        }
        self.persistence.replace_history(&items);
        let base_estimate = super::state::estimate_conversation_tokens(&items);
        let estimated_tokens = self.reseed_total_tokens(base_estimate);
        self.state.conversation = items;
        self.state.estimated_tokens_since_model = 0;
        self.state.total_tokens = estimated_tokens;
        self.state.estimate_at_last_response = base_estimate;
        self.rebase_turn_capture_offset();
        self.send_event(ChatStateEvent::ConversationReset {
            new_len: self.state.conversation.len(),
        });
        self.send_event(ChatStateEvent::TokensUpdated {
            total_tokens: estimated_tokens,
        });
    }

    /// Restore all state fields from a snapshot.
    pub(super) fn restore_snapshot(&mut self, snap: ChatStateSnapshot) {
        self.snapshot_turn_slice();
        self.state.conversation = snap.conversation;
        self.rebase_turn_capture_offset();
        self.state.sampling_config = snap.sampling_config;
        self.state.prompt_index = snap.prompt_index;
        self.state.total_tokens = snap.total_tokens;
        self.state.estimated_tokens_since_model = 0;
        self.state.estimate_at_last_response = if snap.estimate_at_last_response > 0 {
            snap.estimate_at_last_response
        } else {
            super::state::estimate_conversation_tokens(&self.state.conversation)
        };
        self.state.prompt_texts = snap.prompt_texts;
    }

    /// If turn capture is active, append the current turn's tail items into
    /// `pre_replacement_messages` before an in-place mutation shifts or drops them.
    pub(super) fn snapshot_turn_slice(&mut self) {
        if let Some(cap) = &mut self.state.turn_capture {
            cap.pre_replacement_messages
                .extend_from_slice(Self::turn_tail(
                    &self.state.conversation,
                    cap.turn_start_offset,
                ));
        }
    }

    /// Re-base an active turn capture's start offset to the current conversation
    /// length after an in-place mutation, keeping the tail slice valid.
    pub(super) fn rebase_turn_capture_offset(&mut self) {
        if let Some(cap) = &mut self.state.turn_capture {
            cap.turn_start_offset = self.state.conversation.len();
        }
    }

    /// Fail-safe `conversation[offset..]` for turn capture: a capture accounting
    /// slip must never abort the user's session (a raw index here SIGABRT-crashed
    /// a live CLI), so an out-of-range offset yields an empty slice — loud in dev
    /// via `debug_assert!`, with a prod breadcrumb via `error!`.
    pub(super) fn turn_tail(
        conversation: &[ConversationItem],
        offset: usize,
    ) -> &[ConversationItem] {
        debug_assert!(
            offset <= conversation.len(),
            "turn_start_offset {offset} > len {}",
            conversation.len()
        );
        conversation.get(offset..).unwrap_or_else(|| {
            tracing::error!(
                offset,
                len = conversation.len(),
                "turn-capture offset past conversation end; trace tail dropped"
            );
            &[]
        })
    }
}
