"""Block-level trimming helpers for the chat-state slice."""
import re

KEEP_CMDS = {
    "PushUserMessage", "PushUserMessagesBatch", "PushUserMessagesBatchAndAck",
    "PushUserMessageAndAck", "PushUserMessageWithRepairReason",
    "PushAssistantResponse", "PushToolResult", "PushModelOutput",
    "PushUnreportedModelOutput", "RecordTokenUsage", "IncrementPromptIndex",
    "UpdateSamplingConfig", "ReplaceConversation", "CachePromptText", "Flush",
    "RestoreSnapshot", "BeginTurnCapture", "RepairDanglingAfterHarnessHalt",
    "PopStrandedContinueReminder", "GetConversation", "GetPromptIndex",
    "GetTotalTokens", "GetEstimatedTotalTokens", "GetSamplingConfig", "Snapshot",
    "TruncateToPromptIndex", "CheckAutoCompactNeeded", "TakeTurnMessages",
    "GetConversationLen", "HasDanglingToolCalls", "GetLastAssistantText",
    "GetTrailingAssistantReport", "GetLastAssistantTextInTurn",
    "GetAssistantTextInTurn",
}
KEEP_FNS = {
    "new", "noop", "push_user_message", "try_push_user_messages_batch",
    "push_user_messages_batch_and_ack", "push_user_message_and_ack",
    "push_user_message_with_repair_reason", "push_assistant_response",
    "push_tool_result", "push_model_output", "push_unreported_model_output",
    "record_token_usage", "increment_prompt_index", "update_sampling_config",
    "replace_conversation", "replace_conversation_for_compaction",
    "cache_prompt_text", "flush", "restore_snapshot", "begin_turn_capture",
    "repair_dangling_after_harness_halt", "pop_stranded_continue_reminder",
    "query", "get_conversation", "get_prompt_index", "get_total_tokens",
    "get_estimated_total_tokens", "try_get_estimated_total_tokens",
    "get_sampling_config", "snapshot", "truncate_to_prompt_index",
    "take_turn_messages", "check_auto_compact_needed", "get_conversation_len",
    "has_dangling_tool_calls", "get_last_assistant_text",
    "get_trailing_assistant_report", "get_last_assistant_text_in_turn",
    "get_assistant_text_in_turn", "fmt", "send_replace",
}


def _blocks(lines, start_re, indent):
    """Split `lines` into (is_entry, name, chunk) where an entry is leading
    comment lines at `indent` + a block starting with start_re and ending when
    brace depth returns to zero on a line at `indent`."""
    out = []
    i = 0
    pending = []
    while i < len(lines):
        ln = lines[i]
        if ln.startswith(" " * indent + "//") and not ln.startswith(" " * (indent + 1)):
            pending.append(ln)
            i += 1
            continue
        m = start_re.match(ln)
        if m:
            chunk = list(pending)
            pending = []
            depth = 0
            while True:
                l2 = lines[i]
                depth += l2.count("{") - l2.count("}")
                depth += l2.count("(") - l2.count(")")
                chunk.append(l2)
                i += 1
                if depth <= 0 and (l2.rstrip().endswith(",") or l2.rstrip().endswith("}") or l2.rstrip().endswith(";")):
                    # match arm without braces ends with ','; brace arm ends with '}'
                    break
            out.append((True, m.group(1), chunk))
            continue
        if pending:
            out.append((False, None, pending))
            pending = []
        out.append((False, None, [ln]))
        i += 1
    if pending:
        out.append((False, None, pending))
    return out


def filter_blocks(text, start_re, indent, keep):
    lines = text.split("\n")
    parts = _blocks(lines, start_re, indent)
    res = []
    for is_entry, name, chunk in parts:
        if is_entry and name not in keep:
            continue
        res.extend(chunk)
    s = "\n".join(res)
    s = re.sub(r"\n{3,}", "\n\n", s)
    return s


def trim_commands_enum(text):
    head, rest = text.split("pub enum ChatStateCommand {", 1)
    body, tail = rest.split("\n}\n", 1)
    body = filter_blocks(body, re.compile(r"^    ([A-Z][A-Za-z]*)\b"), 4, KEEP_CMDS)
    return head + "pub enum ChatStateCommand {" + body + "\n}\n" + tail


def trim_match_arms(text):
    return filter_blocks(text, re.compile(r"^            ChatStateCommand::([A-Za-z]+)\b"), 12, KEEP_CMDS)


def trim_handle_fns(text):
    return filter_blocks(text, re.compile(r"^    (?:pub(?:\(crate\))? )?(?:async )?fn ([a-z_]+)"), 4, KEEP_FNS)
