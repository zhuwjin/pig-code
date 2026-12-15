use std::net::SocketAddr;

use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventCursor {
    pub epoch: String,
    pub sequence: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchProvenance {
    pub assignment_id: String,
    pub origin_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_bot_name: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task_summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchSessionState {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<DispatchProvenance>,
    #[serde(default)]
    pub human_taken_over: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting_dispatcher_question_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalated_question_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalated_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingApprovalRequest {
    pub request_id: String,
    pub tool: String,
    pub detail: String,
    #[serde(default)]
    pub danger_key: Option<String>,
    #[serde(default)]
    pub requested_write_roots: Vec<String>,
    #[serde(default)]
    pub available_decisions: Vec<ApprovalDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_provenance: Option<DispatchProvenance>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingQuestionRequest {
    pub request_id: String,
    pub questions: Vec<QuestionItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_provenance: Option<DispatchProvenance>,
    #[serde(default)]
    pub awaiting_dispatcher: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalated_reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionConfigurationSnapshot {
    pub cwd: PathBuf,
    pub model: String,
    pub provider_name: String,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub reasoning_level: Option<String>,
    pub permissions: PermissionSettings,
    pub plan_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub global: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsageSnapshot {
    pub used: u64,
    pub total: u64,
    #[serde(default)]
    pub cache_read_total: u64,
    #[serde(default)]
    pub input_total: u64,
    #[serde(default)]
    pub output_total: u64,
    #[serde(default)]
    pub steps_total: u64,
    #[serde(default)]
    pub decode_ms_total: u64,
    #[serde(default)]
    pub recent_output: u64,
    #[serde(default)]
    pub recent_decode_ms: u64,
    #[serde(default)]
    pub recent_ttft_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatusSnapshot {
    Running,
    Done,
    Stopped,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TurnHookRunSnapshot {
    pub id: String,
    pub hook_event: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<HookSource>,
    pub duration_ms: u64,
    pub state: HookRunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TurnStateSnapshot {
    pub id: String,
    pub status: TurnStatusSnapshot,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<TurnUsageStats>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<FinishReason>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<EditDiff>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<TurnHookRunSnapshot>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionStateSnapshot {
    pub session_id: String,
    pub configuration: Option<SessionConfigurationSnapshot>,
    pub items: Vec<ConversationItem>,
    #[serde(default)]
    pub turns: Vec<TurnStateSnapshot>,
    pub pending_queue: Vec<QueueItem>,
    #[serde(default)]
    pub steer_queue: Vec<QueueItem>,
    pub pending_approvals: Vec<PendingApprovalRequest>,
    pub pending_questions: Vec<PendingQuestionRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_state: Option<DispatchSessionState>,
    #[serde(default)]
    pub todos: Vec<TodoItem>,
    #[serde(default)]
    pub tasks: Vec<JobSummary>,
    #[serde(default)]
    pub session_notifications: Vec<SessionNotification>,
    #[serde(default)]
    pub context_usage: Option<ContextUsageSnapshot>,
    #[serde(default)]
    pub context_breakdown: Option<ContextBreakdown>,
    pub running: bool,
    pub cursor: EventCursor,
}

pub const DAEMON_PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DaemonEndpoint {
    pub protocol: u32,
    pub address: SocketAddr,
    pub token: String,
    pub pid: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectedEventBatch {
    pub epoch: String,
    pub sequence: u64,
    pub session_id: Option<String>,
    pub events: Vec<Event>,
}

impl ProjectedEventBatch {
    pub fn cursor(&self) -> EventCursor {
        EventCursor {
            epoch: self.epoch.clone(),
            sequence: self.sequence,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DaemonRequest {
    Subscribe {
        after: Option<EventCursor>,
        #[serde(default)]
        session_ids: Option<Vec<String>>,
    },
    Op {
        op: Op,
    },
    Rpc {
        id: String,
        method: String,
        #[serde(default)]
        params: serde_json::Value,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DaemonMessage {
    Subscription {
        cursor: EventCursor,
        resync_required: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compression: Option<String>,
    },
    Batch(ProjectedEventBatch),
    Snapshot(SessionStateSnapshot),
    RpcResult {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    PluginEvent {
        payload: String,
    },
    RoutineRunFinished {
        routine: Routine,
        run: RoutineRun,
    },
    RoutinesUpdated,
    TeamUpdated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<String>,
    },
    TeamStream(crate::TeamStreamUpdate),
    ExpertStream(crate::ExpertStreamUpdate),
    DispatchState(DispatchSessionState),
    TerminalOutput {
        terminal_id: String,
        data: String,
    },
    TerminalExit {
        terminal_id: String,
    },
    Error {
        detail: String,
    },
}
