"""Build the trimmed chat-state slice from an upstream snapshot.

usage: make_version.py <upstream src dir> <out crate dir>
Writes src/actor/{mod,mutations,queries}.rs, src/commands.rs, src/handle.rs.
state.rs, types.rs, persistence.rs, events.rs, lib.rs are maintained by hand.
"""
import sys, re
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from trim_blocks import trim_commands_enum, trim_match_arms, trim_handle_fns

U, W = sys.argv[1].rstrip("/") + "/", sys.argv[2].rstrip("/") + "/src/"

def cut(s, start, end, repl="", must=True):
    if start not in s:
        assert not must, start
        return s
    i = s.index(start); j = s.index(end, i)
    return s[:i] + repl + s[j:]

def rep(s, a, b, must=True):
    if a not in s:
        assert not must, a
        return s
    assert s.count(a) == 1, a
    return s.replace(a, b)

# ---------------- mutations.rs
src = open(U + "actor/mutations.rs").read()
src = rep(src, """    RetainedPrune,
    /// Server-confirmed image strip: parts replaced in place
    /// (`strip_images_by_url`'s invariant), token totals untouched so the
    /// provider-reported total survives. Backup-gated, disk-acked persist.
    ImageStrip,
}""", """    RetainedPrune,
}""")
src = rep(src, """    /// reports a nonzero change count. Returns that count plus, for the
    /// strip flavor, the disk acknowledgement.
    pub(super) fn rewrite_history(
        &mut self,
        kind: HistoryRewrite,
        mutate: impl FnOnce(&mut Vec<ConversationItem>) -> usize,
    ) -> (
        usize,
        Option<tokio::sync::oneshot::Receiver<std::io::Result<()>>>,
    ) {""", """    /// reports a nonzero change count. Returns that count.
    pub(super) fn rewrite_history(
        &mut self,
        kind: HistoryRewrite,
        mutate: impl FnOnce(&mut Vec<ConversationItem>) -> usize,
    ) -> usize {""")
src = rep(src, """        let changed = mutate(&mut self.state.conversation);
        let mut disk_ack = None;
        if changed > 0 {
            match kind {
                HistoryRewrite::IntegrityRepair | HistoryRewrite::RetainedPrune => {
                    self.persistence.replace_history(&self.state.conversation);
                }
                HistoryRewrite::ImageStrip => {
                    disk_ack = Some(
                        self.persistence
                            .replace_history_for_strip_and_ack(&self.state.conversation),
                    );
                }
            }
        }
        if snapshots_capture {
            self.rebase_turn_capture_offset();
        }
        (changed, disk_ack)
    }""", """        let changed = mutate(&mut self.state.conversation);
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
    }""")
src = cut(src, "    /// Out-of-band history repair (`x.ai/session/repair`)", "    /// Push any conversation item (user, assistant, or tool result) and persist it.")
src = rep(src, "let (cleared, _) = self.rewrite_history(", "let cleared = self.rewrite_history(")
src = cut(src, "    /// Stash the per-turn `TokenUsage` from the most recent model response.", "    pub(super) fn increment_prompt_index(&mut self) {")
src = rep(src, """    pub(super) fn increment_prompt_index(&mut self) {
        self.state.prompt_usage = None;
""", """    pub(super) fn increment_prompt_index(&mut self) {
""")
src = cut(src, "    /// Atomically swap the leading `System` message", "    /// Restore all state fields from a snapshot.")
src = rep(src, """        self.state.agent_edited_paths = snap.agent_edited_paths;
        self.state.prompt_texts = snap.prompt_texts;
        self.state.stream_start_ms = snap.stream_start_ms;
        self.state.turn_start_ms = snap.turn_start_ms;
        self.state.last_compaction_prompt_index = snap.last_compaction_prompt_index;
        self.state.credentials = snap.credentials;
        // Drop abandoned prompt billing; session ledger is lifetime.
        self.state.prompt_usage = None;
""", """        self.state.prompt_texts = snap.prompt_texts;
""")
src = rep(src, """        self.snapshot_turn_slice();
        // Harness trace buffers are transient (not part of the snapshot) and
        // intentionally survive a restore — see `replace_conversation`.
        self.state.conversation = snap.conversation;""", """        self.snapshot_turn_slice();
        self.state.conversation = snap.conversation;""")
src = rep(src, """        // `harness_trace_buffer` / `harness_trace_turns` intentionally untouched:
        // the planner/verifier subagents ran, so their sealed trace turns survive
        // a conversation replace (same intent as the `TruncateToPromptIndex` arm).
""", "")
open(W + "actor/mutations.rs", "w").write(src)

# ---------------- queries.rs
src = open(U + "actor/queries.rs").read()
src = rep(src, """use super::ChatStateActor;
use crate::compaction_utils::extract_last_user_query;
use crate::events::ChatStateEvent;
use crate::types::{AutoCompactTrigger, ChatStateSnapshot, ConversationCounts, NotificationMeta};
""", """use super::ChatStateActor;
use crate::events::ChatStateEvent;
use crate::types::{AutoCompactTrigger, ChatStateSnapshot};
""")
src = cut(src, "    /// Build a notification meta from current timing state.", "    /// Take a full snapshot of the actor's state.")
src = rep(src, """            estimate_at_last_response: self.state.estimate_at_last_response,
            agent_edited_paths: self.state.agent_edited_paths.clone(),
            prompt_texts: self.state.prompt_texts.clone(),
            stream_start_ms: self.state.stream_start_ms,
            turn_start_ms: self.state.turn_start_ms,
            last_compaction_prompt_index: self.state.last_compaction_prompt_index,
            credentials: self.state.credentials.clone(),
        }""", """            estimate_at_last_response: self.state.estimate_at_last_response,
            prompt_texts: self.state.prompt_texts.clone(),
        }""")
src = cut(src, "    pub(super) fn get_last_model_metadata(", "    // ─── Narrow targeted queries")
src = cut(src, "    /// Return the text of the **first content part** of the first `User` message,", "\n}\n")
src = src.replace("        None\n    }\n\n\n}\n", "        None\n    }\n}\n")
open(W + "actor/queries.rs", "w").write(src)

# ---------------- commands.rs
c = open(U + "commands.rs").read()
c = c.split("#[cfg(test)]")[0].rstrip() + "\n"
c = trim_commands_enum(c)
c = """//! Commands sent to the ChatStateActor.

use tokio::sync::oneshot;
use xai_grok_sampling_types::{ConversationItem, DanglingToolCallReason, SamplingConfig};

use crate::types::{AutoCompactTrigger, ChatStateSnapshot, TurnCapture};

""" + c[c.index("/// Commands sent to the ChatStateActor via mpsc channel."):]
c = rep(c, "    /// Get a clone of the full conversation.\n", "    // ═══ Queries (request/response via oneshot) ═══\n    /// Get a clone of the full conversation.\n")
c = re.sub(r"\},\n\n+\}\n$", "},\n}\n", c)
open(W + "commands.rs", "w").write(c)

# ---------------- actor/mod.rs
m = trim_match_arms(open(U + "actor/mod.rs").read())
m = rep(m, "use crate::commands::{ChatStateCommand, StrictAppendAck};", "use crate::commands::ChatStateCommand;")
m = rep(m, """            }

            ChatStateCommand::GetConversation { reply } => {""", """            }

            // ═══ Queries ═══
            //
            // Read queries are pure reads — repair only at write boundaries:
            // `ChatState::new()` (startup) and `push_user_message()` (new turn).
            ChatStateCommand::GetConversation { reply } => {""")
m = rep(m, """                self.state.turn_capture = None;
                self.state.prompt_usage = None;
                // `harness_trace_buffer` / `harness_trace_turns` intentionally
                // survive a rewind: the goal planner / verifier subagents
                // genuinely ran, so their sealed trace turns stay uploadable as
                // siblings even when the live turn that triggered them is undone.
""", """                self.state.turn_capture = None;
""", must=False)
open(W + "actor/mod.rs", "w").write(m)

# ---------------- handle.rs
h = trim_handle_fns(open(U + "handle.rs").read())
a = h.index("use std::collections::BTreeSet;"); b = h.index("/// Handle to communicate with ChatStateActor.\n/// This")
h = h[:a] + """use tokio::sync::{mpsc, oneshot};
use xai_grok_sampling_types::{ConversationItem, DanglingToolCallReason, SamplingConfig};

use crate::commands::ChatStateCommand;
use crate::types::{AutoCompactTrigger, ChatStateSnapshot, TurnCapture};

""" + h[b:]
h = h.split("#[cfg(test)]")[0].rstrip() + "\n"
open(W + "handle.rs", "w").write(h)
print("ok")

# ---------------- dead-code note on the request-build integrity entry point
src = open(W + "actor/mutations.rs").read()
src = rep(src, "    pub(super) fn ensure_conversation_integrity(&mut self) {",
          "    #[allow(dead_code)] // called by request building, which is outside this slice\n    pub(super) fn ensure_conversation_integrity(&mut self) {")
open(W + "actor/mutations.rs", "w").write(src)
