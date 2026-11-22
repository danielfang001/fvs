// Regression tests for pr04, copied from upstream grok-build (bb7f39d5, actor/tests.rs).
// Appended to src/actor/tests.rs by run.py; not part of any versions/ tree.

#[tokio::test]
async fn cancel_integrity_repair_drops_stranded_continue_reminder() {
    let h = TestHarness::new();
    h.handle.push_user_message(ConversationItem::user("q"));
    h.handle
        .push_assistant_response(ConversationItem::assistant("partial"));
    // Cancel raced between the reminder push and the continuation sample.
    h.handle
        .push_user_message(ConversationItem::length_continue_reminder("continue"));

    h.handle.repair_dangling_after_harness_halt("test-cancel");
    let conv = h.handle.get_conversation().await;
    assert!(
        !matches!(
            conv.last(),
            Some(ConversationItem::User(u))
                if u.synthetic_reason
                    == Some(xai_grok_sampling_types::SyntheticReason::LengthContinue)
        ),
        "the stranded reminder must not survive the cancel repair"
    );
    assert_eq!(
        h.handle.get_trailing_assistant_report().await.as_deref(),
        Some("partial"),
        "the committed partial stays"
    );
}

#[tokio::test]
async fn recovery_prompt_drops_stranded_continue_reminder() {
    let h = TestHarness::new();
    h.handle.push_user_message(ConversationItem::user("q"));
    h.handle
        .push_assistant_response(ConversationItem::assistant("partial"));
    h.handle
        .push_user_message(ConversationItem::length_continue_reminder("continue"));
    // The continuation died; the recovery wrapper injects its prompt.
    h.handle
        .push_user_message(ConversationItem::auto_recovery("try again"));

    let conv = h.handle.get_conversation().await;
    assert!(
        !conv.iter().any(|i| matches!(
            i,
            ConversationItem::User(u)
                if u.synthetic_reason
                    == Some(xai_grok_sampling_types::SyntheticReason::LengthContinue)
        )),
        "the dead continuation's reminder must not precede the recovery prompt"
    );
}

#[tokio::test]
async fn next_real_prompt_drops_stranded_continue_reminder() {
    let h = TestHarness::new();
    h.handle.push_user_message(ConversationItem::user("q"));
    h.handle
        .push_assistant_response(ConversationItem::assistant("partial"));
    h.handle
        .push_user_message(ConversationItem::length_continue_reminder("continue"));
    // Cancel raced the continuation; the user types a new prompt.
    h.handle.push_user_message(ConversationItem::user("next q"));

    let conv = h.handle.get_conversation().await;
    assert!(
        !conv.iter().any(|i| matches!(
            i,
            ConversationItem::User(u)
                if u.synthetic_reason
                    == Some(xai_grok_sampling_types::SyntheticReason::LengthContinue)
        )),
        "the stranded reminder must not precede the new prompt"
    );
    assert!(matches!(
        conv.last(),
        Some(ConversationItem::User(u)) if u.synthetic_reason.is_none()
    ));
}

/// No trailing `LengthContinue` item anywhere in the conversation.
async fn assert_no_continue_reminder(h: &TestHarness, context: &str) {
    let conv = h.handle.get_conversation().await;
    assert!(
        !conv.iter().any(|i| matches!(
            i,
            ConversationItem::User(u)
                if u.synthetic_reason
                    == Some(xai_grok_sampling_types::SyntheticReason::LengthContinue)
        )),
        "{context}: the dead continuation's reminder must be popped"
    );
}

/// Seed `[user, partial assistant, stranded reminder]`.
fn seed_stranded_reminder(h: &TestHarness) {
    h.handle.push_user_message(ConversationItem::user("q"));
    h.handle
        .push_assistant_response(ConversationItem::assistant("partial"));
    h.handle
        .push_user_message(ConversationItem::length_continue_reminder("continue"));
}

#[tokio::test]
async fn stop_hook_feedback_drops_stranded_continue_reminder() {
    let h = TestHarness::new();
    seed_stranded_reminder(&h);
    // The turn completed truncated; the stop gate keeps the model working.
    h.handle
        .push_user_message(ConversationItem::stop_hook_feedback("keep going"));
    assert_no_continue_reminder(&h, "stop-hook feedback").await;
}

#[tokio::test]
async fn goal_directive_drops_stranded_continue_reminder() {
    let h = TestHarness::new();
    seed_stranded_reminder(&h);
    h.handle
        .push_user_message(ConversationItem::goal_summary("next goal round"));
    assert_no_continue_reminder(&h, "goal directive").await;
}

#[tokio::test]
async fn drained_interjection_drops_stranded_continue_reminder() {
    let h = TestHarness::new();
    seed_stranded_reminder(&h);
    // The continuation failed empty; the turn drains a queued interjection.
    // Drains are deferred while a continuation is in flight, so a trailing
    // reminder at this push is always dead.
    h.handle
        .push_user_message(ConversationItem::interjection("also do this"));
    assert_no_continue_reminder(&h, "drained interjection").await;
}

#[tokio::test]
async fn working_directory_switch_push_drops_stranded_continue_reminder() {
    let h = TestHarness::new();
    seed_stranded_reminder(&h);
    h.handle
        .push_user_message(ConversationItem::working_directory_switch(
            "cd /elsewhere",
            2,
        ));
    assert_no_continue_reminder(&h, "directory-switch push").await;
}
