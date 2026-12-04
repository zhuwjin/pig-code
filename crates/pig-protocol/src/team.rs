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
    pub created_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamTaskStatus {
    #[default]
    Todo,
    InProgress,
    Blocked,
    Done,
    Cancelled,
}

/// Shared Task Board item visible to the human and all Bots in a Team Channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamTask {
    pub task_id: String,
    pub channel_id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub assignee_bot_id: Option<String>,
    #[serde(default)]
    pub status: TeamTaskStatus,
    #[serde(default)]
    pub result_summary: Option<String>,
    #[serde(default)]
    pub assignment_id: Option<String>,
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
}
