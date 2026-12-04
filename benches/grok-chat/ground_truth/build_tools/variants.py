"""Variant definitions and PR metadata; writes ground_truth/prs/*.yaml."""
M = "src/actor/mutations.rs"
Q = "src/actor/queries.rs"
ST = "src/actor/state.rs"

PRS = {
 "pr01": dict(pr=1, tag="pr-01", type="initial", up="19d42e35", date="2026-08-19T10:00:00",
              title="Chat history actor: conversation, token accounting and turn queries", mutants=[]),
 "pr02": dict(pr=2, tag="pr-02", type="feature", up="07b2f714", date="2026-08-23T10:00:00",
              title="Separate commands for model output the provider has or has not counted", mutants=[
  dict(id="gc-02-1", guarantee="real-bug",
       desc=("Model output the provider already counted is added to the local estimate again. "
             "Example: the provider reports 100000 tokens, then a 4000-byte reasoning item is pushed "
             "with push_model_output; the estimated total becomes 101000 instead of 100000, so "
             "auto-compaction and overflow checks fire early."),
       upstream=dict(before="19d42e35", after="07b2f714"),
       tests=["provider_counted_model_output_persists_without_bumping_estimate"],
       edits=[dict(file=M,
         old="""    pub(super) fn push_model_output(&mut self, item: ConversationItem) {
        self.persist_and_push_message(item);
    }""",
         new="""    pub(super) fn push_model_output(&mut self, item: ConversationItem) {
        self.push_message(item);
    }""")]),
 ]),
 "pr03": dict(pr=3, tag="pr-03", type="fix", up="bc7f02ed", date="2026-08-28T10:00:00",
              title="Token totals after rewinds, and reasoning item estimates", mutants=[
  dict(id="gc-03-1", guarantee="real-bug",
       desc=("A reasoning item's visible text and its encrypted copy are counted as two separate "
             "things. Example: 4000 bytes of text plus 4000 bytes of encrypted content estimate to "
             "2000 tokens instead of 1000; an encrypted-only 4000-byte item estimates to 1000 "
             "instead of 750."),
       upstream=dict(before="9684fa3c", after="bc7f02ed"),
       tests=["reasoning_estimate_takes_max_of_text_and_encrypted_not_sum",
              "reasoning_estimate_encrypted_only_scales_base64_down"],
       edits=[dict(file=ST,
         old="""            // Text and encrypted blob are the same reasoning twice: take the
            // larger, not the sum. The ciphertext is base64, ~4/3 over raw bytes.
            let text_bytes = xai_grok_sampling_types::reasoning_item_text(r).len();
            let enc_bytes = r.encrypted_content.as_deref().map(str::len).unwrap_or(0);
            (text_bytes.max(enc_bytes * 3 / 4) as u64) / xai_token_estimation::BYTES_PER_TOKEN""",
         new="""            // Summary + content text follow the standard bytes-per-token
            // estimate; encrypted blobs are base64 and don't survive
            // tokenization 1:1, so estimate at len/4 as well.
            let text_bytes = xai_grok_sampling_types::reasoning_item_text(r).len();
            let enc_bytes = r.encrypted_content.as_deref().map(str::len).unwrap_or(0);
            ((text_bytes + enc_bytes) as u64) / xai_token_estimation::BYTES_PER_TOKEN""")]),
  dict(id="gc-03-2", guarantee="real-bug",
       desc=("A history replace that is not a compaction (rewind, mode switch) resets total_tokens "
             "to the raw estimate instead of scaling it by the provider-confirmed ratio. Example: "
             "the estimate is 1000 but the provider counted 500; replacing the history with an "
             "item of the same size sets the total to 1000, not 500. A replace with a 10x larger "
             "history reports 10000 even though the confirmed total was 1500."),
       upstream=dict(before="9684fa3c", after="bc7f02ed"),
       tests=["non_compaction_replace_carries_confirmed_total", "replace_never_increases_total_tokens"],
       edits=[dict(file=M,
         old="""    /// `is_compaction` only marks the turn capture; the reseed math is the
    /// same for every rewrite.""",
         new="""    /// Only a compaction carries the provider-confirmed ratio; any other
    /// rewrite reseeds to the plain estimate."""),
              dict(file=M,
         old="""        let estimated_tokens = self.reseed_total_tokens(base_estimate);
        self.state.conversation = items;""",
         new="""        let estimated_tokens = if is_compaction {
            self.reseed_total_tokens(base_estimate)
        } else {
            base_estimate
        };
        self.state.conversation = items;""")]),
  dict(id="gc-03-3", guarantee="real-bug",
       desc=("Rewinding with truncate_to_prompt_index resets total_tokens to the raw estimate of "
             "what is left. Example: two 4000-byte prompts estimate to 2000 tokens, the provider "
             "counted 1000; after rewinding to prompt 1 the total is 1000 instead of 500."),
       upstream=dict(before="9684fa3c", after="bc7f02ed"),
       tests=["truncate_scales_from_confirmed_total"],
       edits=[dict(file=Q,
         old="""        let base_estimate = super::state::estimate_conversation_tokens(&self.state.conversation);
        self.state.total_tokens = self.reseed_total_tokens(base_estimate);
        self.state.estimated_tokens_since_model = 0;
        self.state.estimate_at_last_response = base_estimate;""",
         new="""        self.state.total_tokens =
            super::state::estimate_conversation_tokens(&self.state.conversation);
        self.state.estimated_tokens_since_model = 0;
        self.state.estimate_at_last_response = self.state.total_tokens;""")]),
  dict(id="gc-03-h", guarantee=None,
       desc="Harmless: the cap at the previous total is written as a comparison instead of min().",
       edits=[dict(file=M,
         old="""        if pre_replace_total > 0 {
            estimated_tokens = estimated_tokens.min(pre_replace_total);
        }""",
         new="""        if pre_replace_total > 0 && estimated_tokens > pre_replace_total {
            estimated_tokens = pre_replace_total;
        }""")]),
 ]),
 "pr04": dict(pr=4, tag="pr-04", type="feature", up="bb7f39d5", date="2026-08-31T10:00:00",
              title="Reassemble reports cut by the output limit; batch user pushes", mutants=[
  dict(id="gc-04-1", guarantee="real-bug",
       desc=("A dead continue reminder stays in the history when the next user input arrives. "
             "Example: [user q, assistant 'partial', continue reminder] and the user then types "
             "'next q'; the history keeps the reminder in front of 'next q', so the model is told "
             "to continue an answer the user abandoned, and the reminder stays in every later request."),
       upstream=dict(before="bc7f02ed", after="bb7f39d5"),
       tests=["recovery_prompt_drops_stranded_continue_reminder",
              "next_real_prompt_drops_stranded_continue_reminder",
              "stop_hook_feedback_drops_stranded_continue_reminder",
              "goal_directive_drops_stranded_continue_reminder",
              "drained_interjection_drops_stranded_continue_reminder",
              "working_directory_switch_push_drops_stranded_continue_reminder"],
       edits=[dict(file=M,
         old="""        // A turn-starting user item (same predicate as the trailing-report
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
        self.ensure_conversation_integrity_with_reason(reason);""",
         new="""        self.ensure_conversation_integrity_with_reason(reason);""")]),
  dict(id="gc-04-2", guarantee="real-bug",
       desc=("A harness halt (the cancel teardown) repairs dangling tool calls but leaves a trailing "
             "continue reminder. Example: [user q, assistant 'partial', continue reminder], then "
             "repair_dangling_after_harness_halt; the reminder stays at the end of the saved history, "
             "so if the session ends there the dead reminder is what a resumed session sees last."),
       upstream=dict(before="bc7f02ed", after="bb7f39d5"),
       tests=["cancel_integrity_repair_drops_stranded_continue_reminder"],
       edits=[dict(file=M,
         old="""        self.pop_stranded_continue_reminder();
        self.ensure_conversation_integrity_with_reason(DanglingToolCallReason::HarnessHalted {""",
         new="""        self.ensure_conversation_integrity_with_reason(DanglingToolCallReason::HarnessHalted {""")]),
  dict(id="gc-04-3", guarantee="real-bug",
       desc=("Only a new prompt turn drops a dead continue reminder; mid-turn inputs do not. Example: "
             "[user q, assistant 'partial', continue reminder] followed by an auto-recovery prompt, "
             "stop-hook feedback, goal directive, interjection or directory switch; the reminder "
             "stays in front of that input. A real new user prompt still drops it."),
       upstream=dict(before="bc7f02ed", after="bb7f39d5"),
       tests=["recovery_prompt_drops_stranded_continue_reminder",
              "stop_hook_feedback_drops_stranded_continue_reminder",
              "goal_directive_drops_stranded_continue_reminder",
              "drained_interjection_drops_stranded_continue_reminder",
              "working_directory_switch_push_drops_stranded_continue_reminder"],
       edits=[dict(file=M,
         old="""        // A turn-starting user item (same predicate as the trailing-report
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
        }""",
         new="""        // A turn-starting user item (same predicate as the trailing-report
        // walk) landing on a trailing continue reminder means the
        // continuation is dead — the stranded reminder must not sit before
        // the new prompt. A live reminder is never trailing at a new
        // prompt: its continuation is still in flight.
        if matches!(
            &item,
            ConversationItem::User(u)
                if u.synthetic_reason.as_ref().is_none_or(|r| r.starts_prompt_turn())
        ) {
            self.pop_stranded_continue_reminder();
        }""")]),
 ]),
 "pr05": dict(pr=5, tag="pr-05", type="feature", up="72a61251", date="2026-09-01T10:00:00",
              title="Whole-turn assistant text and acknowledged batch pushes", mutants=[
  dict(id="gc-05-h", guarantee=None,
       desc="Harmless: the turn's texts are reversed with an iterator instead of in place.",
       edits=[dict(file=Q,
         old="""        texts.reverse();
        texts
    }""",
         new="""        texts.into_iter().rev().collect()
    }""")]),
 ]),
}


def q(s):
    """Plain or quoted scalar."""
    import json
    if s is None:
        return "null"
    if isinstance(s, bool):
        return "true" if s else "false"
    if isinstance(s, int):
        return str(s)
    if s and all(c.isalnum() or c in "-_ ./" for c in s) and not s[0].isdigit() and s not in ("null", "true", "false", "yes", "no"):
        return s
    return json.dumps(s, ensure_ascii=False)


def block(s, indent):
    pad = " " * indent
    ind = str(indent - 4) if s[:1] in (" ", "\n") else ""
    body = "\n".join((pad + l) if l else "" for l in s.split("\n"))
    return f"|{ind}-\n" + body


def emit(name, p):
    out = [f"pr: {p['pr']}", f"tag: {p['tag']}", f"title: {q(p['title'])}", f"type: {p['type']}",
           f"upstream: {p['up']}", "in_force: []"]
    if not p["mutants"]:
        out.append("mutants: []")
    else:
        out.append("mutants:")
        for m in p["mutants"]:
            out.append(f"- id: {m['id']}")
            out.append(f"  guarantee: {q(m['guarantee'])}")
            out.append(f"  desc: {q(m['desc'])}")
            out.append("  edits:")
            for e in m["edits"]:
                out.append(f"  - file: {e['file']}")
                out.append("    old: " + block(e["old"], 6))
                out.append("    new: " + block(e["new"], 6))
            if m.get("upstream"):
                out.append(f"  upstream: {{before: {m['upstream']['before']}, after: {m['upstream']['after']}}}")
            else:
                out.append("  upstream: null")
            out.append("  tests: [" + ", ".join(m.get("tests", [])) + "]")
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    import sys
    outdir = sys.argv[1]
    for name, p in PRS.items():
        open(f"{outdir}/{name}.yaml", "w").write(emit(name, p))
