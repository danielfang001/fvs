// Regression tests for pr03, copied from upstream grok-build (bc7f02ed; the three reasoning tests come from actor/state.rs and call the estimate through the crate root).
// Appended to src/actor/tests.rs by run.py; not part of any versions/ tree.

#[test]
fn reasoning_estimate_takes_max_of_text_and_encrypted_not_sum() {
    // max(4000, 4000*3/4)/4 = 1000, not the (4000+4000)/4 = 2000 double-count.
    let mut r = xai_grok_sampling_types::synthesized_reasoning_item("x".repeat(4000));
    r.encrypted_content = Some("e".repeat(4000));
    assert_eq!(crate::estimate_item_tokens(&ConversationItem::Reasoning(r)), 1000);
}

#[test]
fn reasoning_estimate_encrypted_only_scales_base64_down() {
    // No visible text: base64-corrected size, 4000*3/4/4 = 750.
    let mut r = xai_grok_sampling_types::synthesized_reasoning_item("");
    r.summary.clear();
    r.encrypted_content = Some("e".repeat(4000));
    assert_eq!(crate::estimate_item_tokens(&ConversationItem::Reasoning(r)), 750);
}

#[test]
fn reasoning_estimate_text_only_is_plain_bytes_per_token() {
    let r = xai_grok_sampling_types::synthesized_reasoning_item("x".repeat(4000));
    assert_eq!(crate::estimate_item_tokens(&ConversationItem::Reasoning(r)), 1000);
}

#[tokio::test]
async fn non_compaction_replace_carries_confirmed_total() {
    // Estimates run high vs the provider count (retained reasoning never
    // reaches the wire): a rewind/mode-switch/goal-prune replace must scale
    // from the confirmed count, not reseed to the raw estimate.
    let h = TestHarness::new();
    h.handle
        .push_user_message(ConversationItem::user("x".repeat(4000)));
    h.handle.record_token_usage(500);
    // Estimate at last response = 1_000, confirmed = 500 → ratio 0.5.

    h.handle
        .replace_conversation(vec![ConversationItem::user("q".repeat(4000))]);

    let total = h.handle.get_total_tokens().await;
    assert_eq!(
        total, 500,
        "same-size replace carries the provider-confirmed count"
    );
}

#[tokio::test]
async fn replace_never_increases_total_tokens() {
    // A growing replace (harness rebuild injecting AGENTS.md) is capped at the
    // confirmed total; the brief under-count self-heals on the next usage.
    let h = TestHarness::new();
    h.handle
        .push_user_message(ConversationItem::user("x".repeat(4000)));
    h.handle.record_token_usage(1_500);

    h.handle
        .replace_conversation(vec![ConversationItem::user("q".repeat(40_000))]);

    assert_eq!(h.handle.get_total_tokens().await, 1_500);
}

#[tokio::test]
async fn truncate_scales_from_confirmed_total() {
    // Rewind sibling path: `TruncateToPromptIndex` must use the same carry as
    // `replace_conversation`.
    let h = TestHarness::new();
    h.handle
        .push_user_message(ConversationItem::user("x".repeat(4000)));
    h.handle.increment_prompt_index();
    h.handle
        .push_user_message(ConversationItem::user("y".repeat(4000)));
    h.handle.increment_prompt_index();
    h.handle.record_token_usage(1_000);
    // Estimate at last response = 2_000, confirmed = 1_000 → ratio 0.5.

    h.handle.truncate_to_prompt_index(1).await;

    // Keeps the first user item (raw estimate 1_000) → scaled to 500.
    assert_eq!(h.handle.get_total_tokens().await, 500);
}
