use serde::{Deserialize, Serialize};

/// Hard safety and cost-circuit-breaker limits for orchestration and multi-bot channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlPlaneLimits {
    /// Maximum nested control-plane dispatch depth (Orchestrator -> Worker -> ...).
    pub max_dispatch_depth: u32,
    /// Maximum Bot-to-Bot `@mention` handoff hops per human message in a channel.
    pub max_mention_hops: u32,
    /// Maximum total automated Bot turns per human trigger in a channel.
    pub max_channel_turns: u32,
    /// Consecutive continuation turns with zero effective tool calls before stalling out.
    pub max_stall_turns: u32,
    /// Consecutive identical tool errors before tripping the loop guard.
    pub max_repeated_tool_errors: u32,
}

impl Default for ControlPlaneLimits {
    fn default() -> Self {
        Self {
            max_dispatch_depth: 3,
            max_mention_hops: 2,
            max_channel_turns: 4,
            max_stall_turns: 2,
            max_repeated_tool_errors: 3,
        }
    }
}

/// Unified lifecycle states for cross-device dispatches, bot delegations, and channel member turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentStatus {
    Queued,
    Running,
    Waiting,
    NeedsInput,
    Completed,
    Failed,
    Cancelled,
}

impl AssignmentStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentKind {
    ControlPlaneDispatch,
    BotDelegation,
    ChannelMemberTurn,
}

/// Persistent SQLite-backed work assignment unifying control-plane dispatches,
/// bot-to-bot delegations, and multi-bot channel member turns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub assignment_id: String,
    pub kind: AssignmentKind,
    #[serde(default)]
    pub parent_assignment_id: Option<String>,
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub target_session_id: Option<String>,
    #[serde(default)]
    pub source_bot_id: Option<String>,
    #[serde(default)]
    pub target_bot_id: Option<String>,
    pub prompt: String,
    pub status: AssignmentStatus,
    #[serde(default)]
    pub depth: u32,
    #[serde(default)]
    pub hop: u32,
    /// True once an irreversible external side effect (e.g. git push, external write/send)
    /// was executed; restart recovery MUST mark Failed instead of auto-replaying.
    #[serde(default)]
    pub has_external_side_effect: bool,
    #[serde(default)]
    pub stall_count: u32,
    #[serde(default)]
    pub consecutive_error_count: u32,
    #[serde(default)]
    pub last_error_signature: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub ended_at_ms: Option<u64>,
}

/// Append-only audit log entry for an `Assignment` state transition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssignmentEvent {
    pub event_id: String,
    pub assignment_id: String,
    #[serde(default)]
    pub from_status: Option<AssignmentStatus>,
    pub to_status: AssignmentStatus,
    #[serde(default)]
    pub detail: String,
    pub created_at_ms: u64,
}

/// Optional workspace binding attached to a multi-bot Team Channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamWorkspaceBinding {
    #[serde(default)]
    pub device_id: Option<String>,
    pub cwd: String,
}

/// Multi-bot group chat / Team collaboration space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamChannel {
    pub channel_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub member_bot_ids: Vec<String>,
    /// Optional Lead Bot ID (channel coordinator) that responds by default when
    /// a human posts without an explicit `@mention` or reply target. Bound by
    /// immutable `bot_id` so renaming a Bot never breaks routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_bot_id: Option<String>,
    #[serde(default)]
    pub workspaces: Vec<TeamWorkspaceBinding>,
    /// Shared tier-3 memory scope (`{data_dir}/memories/shared/{scope}/`).
    #[serde(default)]
    pub shared_memory_scope: String,
    #[serde(default = "default_max_mention_hops")]
    pub max_mention_hops: u32,
    #[serde(default = "default_max_turns_per_trigger")]
    pub max_turns_per_trigger: u32,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

fn default_max_mention_hops() -> u32 {
    ControlPlaneLimits::default().max_mention_hops
}

fn default_max_turns_per_trigger() -> u32 {
    ControlPlaneLimits::default().max_channel_turns
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamSenderKind {
    Human,
    Bot,
    System,
}

/// An independent topic / thread inside a Team Channel that shares the
/// channel's members, Lead Bot, and bound workspaces while giving every member
/// Bot a fresh isolated session context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamThread {
    pub thread_id: String,
    pub channel_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamStepKind {
    Reasoning,
    Tool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamStepStatus {
    Running,
    Done,
    Error,
}

/// One live or persisted execution step (reasoning block or tool invocation)
/// performed by a Bot while producing a Team Channel reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamActivityStep {
    pub id: String,
    pub kind: TeamStepKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    pub status: TeamStepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approval_pending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamTaskCardEvent {
    Created,
    InReview,
    Blocked,
    Done,
}

/// Lightweight structured task milestone snapshot embedded in a Team Channel message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamTaskCardMeta {
    pub task_id: String,
    #[serde(default)]
    pub number: u32,
    pub title: String,
    pub status: TaskStatus,
    pub event: TeamTaskCardEvent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// Single message inside a Team Channel transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMessage {
    pub message_id: String,
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub sender_kind: TeamSenderKind,
    pub sender_id: String,
    pub sender_name: String,
    pub content: String,
    #[serde(default)]
    pub mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<crate::PendingImage>,
    #[serde(default)]
    pub assignment_id: Option<String>,
    #[serde(default)]
    pub hop: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<TeamActivityStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_card: Option<TeamTaskCardMeta>,
    pub created_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    #[default]
    Todo,
    InProgress,
    InReview,
    Blocked,
    Done,
    Cancelled,
}

impl TaskStatus {
    /// True once a prerequisite task is ready for downstream dependent tasks to start.
    pub fn is_dependency_satisfied(self) -> bool {
        matches!(self, Self::InReview | Self::Done)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskExecutionMode {
    #[default]
    Local,
    Worktree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamTaskAttachmentKind {
    Image,
    Video,
    File,
}

/// Media or file attachment linked to a Team Task description or comment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAttachment {
    pub attachment_id: String,
    pub name: String,
    pub mime: String,
    pub kind: TeamTaskAttachmentKind,
    /// Local path stored under `{data_dir}/task-attachments/...`.
    pub path: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub created_at_ms: u64,
}

/// Issue-style comment posted on a Team Task by a human, Bot, or system event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskComment {
    pub comment_id: String,
    pub task_id: String,
    pub channel_id: String,
    pub author_kind: TeamSenderKind,
    pub author_id: String,
    pub author_name: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<TaskAttachment>,
    #[serde(default)]
    pub created_at_ms: u64,
}

/// Shared Task Board item visible to the human and all Bots in a Team Channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub task_id: String,
    pub channel_id: String,
    /// Monotonic per-channel human reference number (`#1`, `#2`, ...), assigned on creation.
    #[serde(default)]
    pub number: u32,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub assignee_bot_id: Option<String>,
    #[serde(default)]
    pub status: TaskStatus,
    #[serde(default)]
    pub result_summary: Option<String>,
    #[serde(default)]
    pub assignment_id: Option<String>,
    /// Optional prerequisite task IDs that must reach `in_review` or `done` first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    /// Optional parent task ID when decomposed into subtasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<String>,
    /// Optional associated Team Thread ID for focused execution/review discussion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Execution mode: directly in the workspace directory (`local`) or in a task-scoped git worktree (`worktree`).
    #[serde(default)]
    pub execution_mode: TaskExecutionMode,
    /// Optional git base branch/commit/ref used when creating a task worktree (derived from deps or HEAD if omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    /// Optional managed git worktree ID when executed in an isolated branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_id: Option<String>,
    /// Optional bound project/workspace directory for project-mode or standalone tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_cwd: Option<String>,
    /// Optional active or most recent execution session ID linked to this task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_session_id: Option<String>,
    /// Media/file attachments linked directly to the task description.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<TaskAttachment>,
    /// Display name of the task creator (human or Bot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_name: Option<String>,
    /// Cached number of comments posted on this task.
    #[serde(default)]
    pub comment_count: u32,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

/// Summary returned when sending a human message into a Team Channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamSendOutcome {
    pub human_message: TeamMessage,
    #[serde(default)]
    pub bot_messages: Vec<TeamMessage>,
    #[serde(default)]
    pub assignments: Vec<Assignment>,
    #[serde(default)]
    pub halted_reason: Option<String>,
    /// True when member turns are running asynchronously in the background.
    #[serde(default)]
    pub queued: bool,
}

/// Live streaming progress of a Bot currently executing inside a Team Channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamStreamUpdate {
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub bot_id: String,
    pub bot_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub running: bool,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_status: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<TeamActivityStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued_bots: Vec<String>,
    #[serde(default)]
    pub hop: u32,
}

/// One full-text search hit inside a Team Channel transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMessageSearchHit {
    pub message_id: String,
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub sender_kind: TeamSenderKind,
    pub sender_id: String,
    pub sender_name: String,
    pub before: String,
    pub hit: String,
    pub after: String,
    pub created_at_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn team_message_roundtrips_activity_steps_and_stays_backward_compatible() {
        let legacy_json = r#"{
            "message_id": "tmsg_legacy",
            "channel_id": "ch-1",
            "sender_kind": "bot",
            "sender_id": "pig-coder",
            "sender_name": "Pig Coder",
            "content": "Done.",
            "created_at_ms": 1700000000000
        }"#;
        let legacy: TeamMessage = serde_json::from_str(legacy_json).expect("parse legacy message");
        assert!(legacy.steps.is_empty());
        assert_eq!(legacy.duration_ms, None);
        assert_eq!(legacy.task_card, None);

        let rich = TeamMessage {
            message_id: "tmsg_rich".to_string(),
            channel_id: "ch-1".to_string(),
            thread_id: Some("thr_1".to_string()),
            sender_kind: TeamSenderKind::Bot,
            sender_id: "pig-coder".to_string(),
            sender_name: "Pig Coder".to_string(),
            content: "Tests pass.".to_string(),
            mentions: Vec::new(),
            reply_to_message_id: None,
            images: Vec::new(),
            assignment_id: Some("asgn_1".to_string()),
            hop: 0,
            steps: vec![
                TeamActivityStep {
                    id: "r1".to_string(),
                    kind: TeamStepKind::Reasoning,
                    tool: String::new(),
                    summary: String::new(),
                    detail: "Checking build logs first.".to_string(),
                    output: String::new(),
                    status: TeamStepStatus::Done,
                    duration_ms: Some(420),
                    approval_pending: false,
                },
                TeamActivityStep {
                    id: "t1".to_string(),
                    kind: TeamStepKind::Tool,
                    tool: "ExecCommand".to_string(),
                    summary: "cargo test".to_string(),
                    detail: "{\"command\":\"cargo test\"}".to_string(),
                    output: "test result: ok.".to_string(),
                    status: TeamStepStatus::Done,
                    duration_ms: Some(1250),
                    approval_pending: false,
                },
            ],
            duration_ms: Some(2100),
            task_card: Some(TeamTaskCardMeta {
                task_id: "task-1".to_string(),
                number: 1,
                title: "Implement worktree prune".to_string(),
                status: TaskStatus::InReview,
                event: TeamTaskCardEvent::InReview,
                assignee_bot_id: Some("pig-coder".to_string()),
                summary: Some("All tests passing.".to_string()),
            }),
            created_at_ms: 1700000001000,
        };
        let encoded = serde_json::to_string(&rich).expect("serialize rich message");
        let decoded: TeamMessage = serde_json::from_str(&encoded).expect("deserialize rich message");
        assert_eq!(decoded, rich);
    }
}
