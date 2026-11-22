"""Filter upstream actor tests down to the ones the slice supports.

usage: make_tests.py <upstream tests.rs> <out tests.rs> [extra names to drop...]
"""
import sys, re
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from split_tests import split_items, join
from trim_blocks import KEEP_FNS

# Regression tests that came with the upstream fixes: kept out of every
# version, stored in ground_truth/oracle_tests instead.
ORACLE = {
    "provider_counted_model_output_persists_without_bumping_estimate",
    "non_compaction_replace_does_not_carry_overhead",
    "non_compaction_replace_carries_confirmed_total",
    "replace_never_increases_total_tokens",
    "truncate_scales_from_confirmed_total",
    "cancel_integrity_repair_drops_stranded_continue_reminder",
    "recovery_prompt_drops_stranded_continue_reminder",
    "next_real_prompt_drops_stranded_continue_reminder",
    "assert_no_continue_reminder",
    "seed_stranded_reminder",
    "stop_hook_feedback_drops_stranded_continue_reminder",
    "goal_directive_drops_stranded_continue_reminder",
    "drained_interjection_drops_stranded_continue_reminder",
    "working_directory_switch_push_drops_stranded_continue_reminder",
    "working_directory_switch_append_drops_stranded_continue_reminder",
}
BANNED = [r"StripOutcome", r"AcknowledgedMessage", r"Credentials", r"last_turn_usage", r"model_call_usage", r"prompt_usage", r"session_usage", r"subagent_usage", r"usage_incomplete", r"TokenUsage", r"UsageLedger", r"UsageTotals",
          r"build_request", r"ImageBudget", r"harness_trace", r"system_head", r"repair_history",
          r"strip_conversation_images", r"working_directory_switch_and_ack", r"manual_persistence_ack",
          r"failing_strip", r"agent_edited", r"notification_meta", r"model_metadata", r"credentials",
          r"record_compaction_at", r"last_compaction", r"stream_start", r"turn_start\(",
          r"ToolDefinition", r"memory_reminder", r"conversation_counts", r"first_user_text",
          r"item_at", r"last_user_query", r"system_message", r"estimated_messages_tokens",
          r"PruningConfig", r"spawn_with_pruning", r"compaction_utils", r"ReplaceHistoryForStrip"]

src, out = sys.argv[1], sys.argv[2]
drop = set(sys.argv[3:]) | ORACLE
items = split_items(open(src).read())
kept = []
for name, block in items:
    if name is None:
        kept.append((name, block)); continue
    body = "\n".join(block)
    if name in drop:
        continue
    if name not in ("TestHarness",) and any(re.search(b, body) for b in BANNED):
        continue
    calls = set(re.findall(r"\.handle\s*\.\s*([a-z_]+)\(", body)) | set(re.findall(r"handle\.([a-z_]+)\(", body))
    if calls - KEEP_FNS:
        continue
    kept.append((name, block))
# drop helper fns nothing references any more
while True:
    alltext = "\n".join("\n".join(b) for _, b in kept)
    unused = [n for n, b in kept if n and n != "TestHarness" and not any(l.startswith("#[") and "test" in l for l in b)
              and len(re.findall(r"\b" + n + r"\b", alltext)) == 1]
    if not unused:
        break
    kept = [(n, b) for n, b in kept if n not in unused]
text = join(kept)
def rep(a, b):
    global text
    if a in text:
        text = text.replace(a, b)
rep("use crate::StrictAppendAck;\n", "")
rep("""        base_url: "https://api.example.com".to_string(),
        model: "test-model".to_string(),
        max_completion_tokens: None,
        temperature: None,
        top_p: None,
        api_backend: Default::default(),
        extra_headers: Default::default(),
        query_params: Default::default(),
        env_http_headers: Default::default(),
        context_window: NonZeroU64::new(context_window)
            .expect("test context_window must be non-zero"),
        reasoning_effort: None,
        stream_tool_calls: None,
""", """        model: "test-model".to_string(),
        context_window: NonZeroU64::new(context_window)
            .expect("test context_window must be non-zero"),
""")
rep("""    fn with_manual_persistence_ack(items: Vec<ConversationItem>) -> Self {
        let (mock, persistence_rx) = MockChatPersistence::new_with_manual_persistence_ack();
        Self::with_persistence(items, test_config(), mock, persistence_rx)
    }

""", "")
open(out, "w").write(text)
