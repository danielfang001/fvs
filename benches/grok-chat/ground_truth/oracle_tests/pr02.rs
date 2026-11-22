// Regression tests for pr02, copied from upstream grok-build (07b2f714, actor/tests.rs).
// Appended to src/actor/tests.rs by run.py; not part of any versions/ tree.

#[tokio::test]
async fn provider_counted_model_output_persists_without_bumping_estimate() {
    let h = TestHarness::new();
    h.handle.record_token_usage(100_000);
    h.handle.push_model_output(ConversationItem::Reasoning(
        xai_grok_sampling_types::synthesized_reasoning_item("r".repeat(4_000)),
    ));

    assert!(matches!(
        h.handle.get_conversation().await.as_slice(),
        [ConversationItem::Reasoning(_)]
    ));
    assert_eq!(h.handle.get_estimated_total_tokens().await, 100_000);
}
