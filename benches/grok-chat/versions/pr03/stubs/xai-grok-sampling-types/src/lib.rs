//! Minimal stand-in for grok-build's `xai-grok-sampling-types` crate.
//!
//! Holds only the conversation types and helpers the chat-state actor uses.
//! Type shapes, constructors, `SyntheticReason::starts_prompt_turn`,
//! `reasoning_item_text`, and the dangling-tool-call / duplicate-result
//! repairs are copied from upstream (commit bb7f39d5). Fields the actor never
//! reads (serde attributes, model fingerprints, image lists, backend tool
//! payloads) are dropped.

use std::num::NonZeroU64;
use std::sync::Arc;

/// Responses-API reasoning item types (upstream re-exports these from
/// `async-openai`).
pub mod rs {
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SummaryTextContent {
        pub text: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum SummaryPart {
        SummaryText(SummaryTextContent),
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ReasoningTextContent {
        pub text: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ReasoningItem {
        pub id: String,
        pub summary: Vec<SummaryPart>,
        pub content: Option<Vec<ReasoningTextContent>>,
        pub encrypted_content: Option<String>,
        pub status: Option<String>,
    }
}

/// Model sampling settings. Upstream carries many transport fields; the actor
/// reads only `model` and `context_window`.
#[derive(Debug, Clone)]
pub struct SamplingConfig {
    pub model: String,
    pub context_window: NonZeroU64,
}

/// A single item in a conversation.
#[derive(Debug, Clone)]
pub enum ConversationItem {
    /// System instructions/prompt
    System(SystemItem),
    /// User input message
    User(UserItem),
    /// Assistant response
    Assistant(AssistantItem),
    /// Tool/function result
    ToolResult(ToolResultItem),
    /// A tool call executed server-side by the backend (web search etc.).
    BackendToolCall(BackendToolCallItem),
    /// A reasoning item, stored as a sibling of the assistant message.
    Reasoning(rs::ReasoningItem),
}

/// System message content
#[derive(Debug, Clone)]
pub struct SystemItem {
    pub content: Arc<str>,
}

/// Reason why a `UserItem` was synthesized by the runtime rather than typed by a real user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyntheticReason {
    /// Metadata injected by the compaction pipeline (e.g., re-read file contents).
    CompactionMeta,
    /// Runtime-injected `<system-reminder>` message.
    SystemReminder,
    /// Continue reminder after a salvaged Length truncation.
    /// Distinct from [`Self::SystemReminder`] so report assembly joins segments around exactly this reminder and no other.
    LengthContinue,
    /// Project-level instruction message (AGENTS.md / CLAUDE.md) injected at session spawn.
    ProjectInstructions,
    /// Injected by the auto-continue logic after compaction so the agent keeps working.
    AutoContinue,
    /// Injected by the auto-recovery logic after a transient tool failure to retry the operation.
    AutoRecovery,
    /// User-initiated mid-turn interjection sent while the model was actively running.
    Interjection,
    /// Model-authored input sent by another agent.
    AgentMessage,
    /// Auto-wake synthetic prompt injected when a background bash task completed.
    TaskCompleted,
    /// Auto-wake synthetic prompt injected when a background subagent completed.
    SubagentCompleted,
    /// Idle-gated notification drain.
    NotificationDrain,
    /// Goal orchestrator summary turn / in-turn goal directive.
    GoalSummary,
    /// Goal-achievement classifier nudge.
    GoalClassifierNudge,
    /// Scheduled task (`/loop`) prompt fired by the scheduler.
    SchedulerFired,
    /// Feedback from a `Stop` hook that blocked the agent from stopping.
    /// Injected in-turn so the model keeps working within the same turn.
    StopHookFeedback,
    /// Working-directory switch context appended after a session relocation.
    WorkingDirectorySwitch,
    /// Catch-all for unknown/future variants.
    Unknown,
}

impl SyntheticReason {
    /// Whether a user item with this reason **starts a prompt turn** (it was
    /// pushed while consuming a `prompt_index` slot), as opposed to a mid-turn
    /// injection. `GoalSummary` is deliberately `false`. Unknown reasons fail
    /// safe as boundaries.
    pub fn starts_prompt_turn(&self) -> bool {
        match self {
            Self::AgentMessage
            | Self::Unknown
            | Self::TaskCompleted
            | Self::SubagentCompleted
            | Self::NotificationDrain
            | Self::GoalClassifierNudge
            | Self::SchedulerFired => true,
            Self::CompactionMeta
            | Self::SystemReminder
            | Self::LengthContinue
            | Self::ProjectInstructions
            | Self::AutoContinue
            | Self::AutoRecovery
            | Self::Interjection
            | Self::GoalSummary
            | Self::StopHookFeedback
            | Self::WorkingDirectorySwitch => false,
        }
    }
}

/// User message with text and optional images
#[derive(Debug, Clone, Default)]
pub struct UserItem {
    pub content: Vec<ContentPart>,
    /// Set when this item was synthesized by the runtime. `None` for genuine user messages.
    pub synthetic_reason: Option<SyntheticReason>,
    /// Relocation generation for a working-directory switch reminder.
    pub cwd_generation: Option<u64>,
    /// Prompt-turn index this user item started, recorded at push time.
    /// `None` for items that do not start a turn.
    pub prompt_index: Option<usize>,
}

/// Assistant response with tool calls.
#[derive(Debug, Clone)]
pub struct AssistantItem {
    /// Text content of the response
    pub content: Arc<str>,
    /// Tool calls made by the assistant (client must execute these locally)
    pub tool_calls: Vec<ToolCall>,
    /// The model that generated this response
    pub model_id: Option<String>,
}

/// Tool result message
#[derive(Debug, Clone)]
pub struct ToolResultItem {
    /// ID of the tool call this is responding to
    pub tool_call_id: String,
    /// The result content
    pub content: Arc<str>,
}

/// A server-side tool call. Upstream wraps typed Responses-API payloads; the
/// stand-in keeps only the text summary used for estimation.
#[derive(Debug, Clone)]
pub struct BackendToolCallItem {
    pub summary: String,
}

impl BackendToolCallItem {
    /// Human-readable summary for token estimation and text extraction.
    pub fn text_summary(&self) -> String {
        self.summary.clone()
    }
}

/// A part of message content: text, image, etc.
#[derive(Debug, Clone)]
pub enum ContentPart {
    /// Plain text content
    Text { text: Arc<str> },
    /// Image content (URL or base64 data URI)
    Image { url: Arc<str> },
}

/// A tool call requested by the model.
#[derive(Debug, Clone)]
pub struct ToolCall {
    /// Unique identifier for this tool call
    pub id: Arc<str>,
    /// Name of the function to call
    pub name: String,
    /// JSON-encoded arguments
    pub arguments: Arc<str>,
}

fn user_with_reason(content: impl Into<String>, reason: Option<SyntheticReason>) -> ConversationItem {
    ConversationItem::User(UserItem {
        content: vec![ContentPart::Text {
            text: Arc::<str>::from(content.into()),
        }],
        synthetic_reason: reason,
        cwd_generation: None,
        prompt_index: None,
    })
}

impl ConversationItem {
    /// Create a system message
    pub fn system(content: impl Into<String>) -> Self {
        Self::System(SystemItem {
            content: Arc::<str>::from(content.into()),
        })
    }

    /// Create a user message with text content (real user input).
    pub fn user(content: impl Into<String>) -> Self {
        user_with_reason(content, None)
    }

    /// Create a user message with multiple content parts (real user input).
    pub fn user_with_parts(parts: Vec<ContentPart>) -> Self {
        Self::User(UserItem {
            content: parts,
            ..Default::default()
        })
    }

    /// Synthetic user message for a runtime system reminder.
    pub fn system_reminder(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::SystemReminder))
    }

    /// The synthetic continue reminder, tagged [`SyntheticReason::LengthContinue`].
    pub fn length_continue_reminder(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::LengthContinue))
    }

    /// Working-directory switch reminder with a structural generation marker.
    pub fn working_directory_switch(content: impl Into<String>, cwd_generation: u64) -> Self {
        let mut item = user_with_reason(content, Some(SyntheticReason::WorkingDirectorySwitch));
        if let Self::User(u) = &mut item {
            u.cwd_generation = Some(cwd_generation);
        }
        item
    }

    /// Model-authored message received from another agent (starts a turn).
    pub fn agent_message(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::AgentMessage))
    }

    /// Synthetic auto-continue prompt.
    pub fn auto_continue(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::AutoContinue))
    }

    /// Synthetic auto-recovery retry prompt.
    pub fn auto_recovery(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::AutoRecovery))
    }

    /// Synthetic mid-turn interjection.
    pub fn interjection(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::Interjection))
    }

    /// Auto-wake synthetic prompt for a completed background bash task.
    pub fn task_completed(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::TaskCompleted))
    }

    /// Goal directive / summary.
    pub fn goal_summary(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::GoalSummary))
    }

    /// Stop-hook feedback.
    pub fn stop_hook_feedback(content: impl Into<String>) -> Self {
        user_with_reason(content, Some(SyntheticReason::StopHookFeedback))
    }

    /// Create an assistant message
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::Assistant(AssistantItem {
            content: Arc::<str>::from(content.into()),
            tool_calls: Vec::new(),
            model_id: None,
        })
    }

    /// Create an assistant message with tool calls and no text.
    pub fn assistant_tool_calls(tool_calls: Vec<ToolCall>) -> Self {
        Self::Assistant(AssistantItem {
            content: Arc::<str>::from(""),
            tool_calls,
            model_id: None,
        })
    }

    /// Create a tool result message
    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self::ToolResult(ToolResultItem {
            tool_call_id: tool_call_id.into(),
            content: Arc::<str>::from(content.into()),
        })
    }

    /// Concatenated text parts of a user, system, assistant or tool-result item.
    pub fn text_content(&self) -> String {
        match self {
            Self::System(s) => s.content.to_string(),
            Self::User(u) => u
                .content
                .iter()
                .filter_map(|p| match p {
                    ContentPart::Text { text } => Some(text.as_ref()),
                    ContentPart::Image { .. } => None,
                })
                .collect::<Vec<_>>()
                .join(""),
            Self::Assistant(a) => a.content.to_string(),
            Self::ToolResult(t) => t.content.to_string(),
            Self::BackendToolCall(b) => b.text_summary(),
            Self::Reasoning(r) => reasoning_item_text(r),
        }
    }

    /// Record the prompt-turn index this user item starts. No-op for non-`User`.
    pub fn set_prompt_index(&mut self, prompt_index: usize) {
        if let Self::User(u) = self {
            u.prompt_index = Some(prompt_index);
        }
    }
}

impl ToolCall {
    /// Convenience constructor.
    pub fn new(id: &str, name: &str, arguments: &str) -> Self {
        Self {
            id: Arc::<str>::from(id),
            name: name.to_string(),
            arguments: Arc::<str>::from(arguments),
        }
    }
}

/// Extract human-readable text from a reasoning item by joining its `summary`
/// parts (in order) followed by its `content` blocks. Encrypted-only items
/// return an empty string.
pub fn reasoning_item_text(r: &rs::ReasoningItem) -> String {
    let mut parts: Vec<String> = Vec::new();
    for sp in &r.summary {
        match sp {
            rs::SummaryPart::SummaryText(t) => parts.push(t.text.clone()),
        }
    }
    if let Some(ref content) = r.content {
        for c in content {
            parts.push(c.text.clone());
        }
    }
    parts.join("\n")
}

/// Construct a reasoning item carrying a single `SummaryText` part and no
/// encrypted content.
pub fn synthesized_reasoning_item(text: impl Into<String>) -> rs::ReasoningItem {
    rs::ReasoningItem {
        id: String::new(),
        summary: vec![rs::SummaryPart::SummaryText(rs::SummaryTextContent {
            text: text.into(),
        })],
        content: None,
        encrypted_content: None,
        status: None,
    }
}

/// Why a tool call ended up dangling; controls the synthetic-result wording.
#[derive(Debug, Clone, Copy)]
pub enum DanglingToolCallReason {
    /// User pressed Ctrl+C / aborted, or the cause cannot be determined.
    UserCancelled,
    /// Harness halted the turn (internal error, policy guard, etc.).
    HarnessHalted { class: &'static str },
}

/// Insert synthetic `ToolResult` items for any tool calls that lack a result
/// in the run of `ToolResult` items immediately following their assistant
/// message. Returns the number of synthetic tool results inserted.
pub fn repair_dangling_tool_calls(
    conversation: &mut Vec<ConversationItem>,
    reason: DanglingToolCallReason,
) -> usize {
    let mut repairs: Vec<(usize, Vec<ConversationItem>)> = Vec::new();
    let mut i = 0;

    while i < conversation.len() {
        if let ConversationItem::Assistant(a) = &conversation[i]
            && !a.tool_calls.is_empty()
        {
            let tool_calls: Vec<(Arc<str>, String)> = a
                .tool_calls
                .iter()
                .map(|tc| (tc.id.clone(), tc.name.clone()))
                .collect();

            let mut answered = std::collections::HashSet::new();
            let mut j = i + 1;
            while j < conversation.len() {
                if let ConversationItem::ToolResult(tr) = &conversation[j] {
                    answered.insert(tr.tool_call_id.clone());
                    j += 1;
                } else {
                    break;
                }
            }

            let synthetic: Vec<ConversationItem> = tool_calls
                .iter()
                .filter(|(id, _)| !answered.contains(id.as_ref()))
                .map(|(id, name)| {
                    ConversationItem::tool_result(
                        id.as_ref(),
                        synthetic_dangling_result_text(name, reason),
                    )
                })
                .collect();

            if !synthetic.is_empty() {
                repairs.push((j, synthetic));
            }

            i = j;
            continue;
        }
        i += 1;
    }

    let total: usize = repairs.iter().map(|(_, s)| s.len()).sum();
    for (insert_at, synthetic) in repairs.into_iter().rev() {
        conversation.splice(insert_at..insert_at, synthetic);
    }
    total
}

/// Read-only counterpart to [`repair_dangling_tool_calls`].
pub fn has_dangling_tool_calls(conversation: &[ConversationItem]) -> bool {
    let mut i = 0;
    while i < conversation.len() {
        if let ConversationItem::Assistant(a) = &conversation[i]
            && !a.tool_calls.is_empty()
        {
            let mut answered = std::collections::HashSet::new();
            let mut j = i + 1;
            while j < conversation.len() {
                if let ConversationItem::ToolResult(tr) = &conversation[j] {
                    answered.insert(tr.tool_call_id.clone());
                    j += 1;
                } else {
                    break;
                }
            }
            if a.tool_calls
                .iter()
                .any(|tc| !answered.contains(tc.id.as_ref()))
            {
                return true;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    false
}

fn synthetic_dangling_result_text(name: &str, reason: DanglingToolCallReason) -> String {
    match reason {
        DanglingToolCallReason::UserCancelled => {
            format!("Tool execution was cancelled by the user (tool `{name}` was not executed).")
        }
        DanglingToolCallReason::HarnessHalted { class } => format!(
            "Tool execution was halted by the harness ({class}); the tool `{name}` was not executed.",
        ),
    }
}

/// Remove duplicate `ToolResult` entries for the same `tool_call_id` within
/// the run following each assistant message, keeping the last occurrence.
/// Returns the number of duplicate entries removed.
pub fn dedup_duplicate_tool_results(conversation: &mut Vec<ConversationItem>) -> usize {
    let mut total_removed = 0;
    let mut i = 0;

    while i < conversation.len() {
        if let ConversationItem::Assistant(a) = &conversation[i]
            && !a.tool_calls.is_empty()
        {
            let start = i + 1;
            let mut end = start;
            while end < conversation.len() {
                if matches!(&conversation[end], ConversationItem::ToolResult(_)) {
                    end += 1;
                } else {
                    break;
                }
            }

            if end > start {
                let mut seen = std::collections::HashMap::<String, usize>::new();
                let mut to_remove = Vec::<usize>::new();

                for (idx, item) in conversation.iter().enumerate().take(end).skip(start) {
                    if let ConversationItem::ToolResult(tr) = item
                        && let Some(prev) = seen.insert(tr.tool_call_id.clone(), idx)
                    {
                        to_remove.push(prev);
                    }
                }

                if !to_remove.is_empty() {
                    to_remove.sort_unstable();
                    to_remove.reverse();
                    for idx in &to_remove {
                        conversation.remove(*idx);
                    }
                    total_removed += to_remove.len();
                    continue;
                }
            }

            i = end;
            continue;
        }
        i += 1;
    }
    total_removed
}
