use serde::{Deserialize, Serialize};

/// Trigger schedule for a persistent Routine (works for both Bot routines and Project routines).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RoutineSchedule {
    /// Standard 5-field cron expression (`minute hour day-of-month month day-of-week`) in UTC.
    Cron { expression: String },
    /// Fixed repeating interval in seconds.
    Interval { every_secs: u64 },
    /// One-shot execution at an epoch timestamp in milliseconds.
    Once { run_at_ms: u64 },
    /// External webhook trigger validated with a shared secret token and delivery ID deduplication.
    Webhook { secret_token: String },
}

/// Execution channel controlling whether a routine runs isolated alongside the user
/// or queued inside an active chat session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineChannel {
    /// Runs in a dedicated isolated background session so it never blocks or pollutes main chat.
    #[default]
    Alongside,
    /// Queues directly into the target session (main Bot thread or active workspace session).
    InChat,
}

/// Lifecycle state of a single Routine execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineRunStatus {
    Running,
    Succeeded,
    Quiet,
    SkippedPrecheck,
    Failed,
    TimedOut,
    Cancelled,
}

/// Persistent scheduled or event-driven routine owned by a Bot, a Project workspace,
/// a Team Channel, or a combination of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routine {
    pub routine_id: String,
    pub name: String,
    pub prompt: String,
    /// Bound persistent Bot ID, or `None` for a standalone Project/Team routine.
    #[serde(default)]
    pub bot_id: Option<String>,
    /// Bound workspace directory, or `None` for a workspace-free global Bot routine.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Optional Team Channel ID to bind this routine and deliver non-quiet results into.
    #[serde(default)]
    pub team_channel_id: Option<String>,
    /// Optional Team Thread ID within `team_channel_id` for result delivery.
    #[serde(default)]
    pub team_thread_id: Option<String>,
    /// Optional target session ID for `InChat` execution or result delivery.
    #[serde(default)]
    pub target_session_id: Option<String>,
    pub schedule: RoutineSchedule,
    #[serde(default)]
    pub channel: RoutineChannel,
    /// Optional local shell command executed before scheduled/webhook runs.
    /// Exit code 0 proceeds to invoke the model; non-zero or timeout records
    /// `SkippedPrecheck` with zero LLM tokens consumed. Bypassed on manual `run_now`.
    #[serde(default)]
    pub precheck_command: Option<String>,
    /// Optional per-routine provider override (e.g. a cheaper model for frequent checks).
    #[serde(default)]
    pub provider_id: Option<String>,
    /// Optional per-routine model override.
    #[serde(default)]
    pub model_id: Option<String>,
    /// Optional per-routine reasoning effort override.
    #[serde(default)]
    pub reasoning_level: Option<String>,
    /// When true, a routine that calls `RoutineFinish(outcome="quiet")` (or replies with `[ROUTINE_NO_UPDATE]`)
    /// completes silently without producing unread badges or polluting main chat / team channels.
    #[serde(default = "default_quiet")]
    pub quiet_when_no_update: bool,
    /// Maximum seconds an unattended routine waits for human approval before auto-denying
    /// and timing out (never auto-approves).
    #[serde(default = "default_approval_timeout_secs")]
    pub approval_timeout_secs: u64,
    /// Optional expiration epoch timestamp in milliseconds; auto-disables after expiry.
    #[serde(default)]
    pub expires_at_ms: Option<u64>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub next_run_at_ms: Option<u64>,
    #[serde(default)]
    pub last_run_at_ms: Option<u64>,
    #[serde(default)]
    pub last_status: Option<RoutineRunStatus>,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

fn default_quiet() -> bool {
    true
}

fn default_approval_timeout_secs() -> u64 {
    1800
}

fn default_enabled() -> bool {
    true
}

/// Recorded execution history entry for one routine trigger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRun {
    pub run_id: String,
    pub routine_id: String,
    /// `"schedule"`, `"manual"`, or `"webhook"`.
    pub trigger: String,
    #[serde(default)]
    pub delivery_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    pub status: RoutineRunStatus,
    #[serde(default)]
    pub quiet: bool,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub error: Option<String>,
    /// Exit code returned by `precheck_command` when precheck ran.
    #[serde(default)]
    pub precheck_exit_code: Option<i32>,
    /// Team Channel message ID created when this run was delivered to a Team Channel.
    #[serde(default)]
    pub delivered_message_id: Option<String>,
    pub started_at_ms: u64,
    #[serde(default)]
    pub ended_at_ms: Option<u64>,
}
