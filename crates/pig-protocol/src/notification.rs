//! Layer-agnostic asynchronous session notification protocol types.
//!
//! Any producer — local background jobs (`JobKind::Shell` / `JobKind::Subagent`),
//! control-plane dispatched worktree sessions, or future external callbacks —
//! delivers a [`SessionNotification`] through the session's durable inbox without
//! coupling the notification layer to producer-specific domain tables.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{JobKind, JobStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationStatus {
    Completed,
    Failed,
    TimedOut,
    Killed,
    Lost,
}

impl NotificationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Killed => "killed",
            Self::Lost => "lost",
        }
    }
}

impl From<JobStatus> for NotificationStatus {
    fn from(status: JobStatus) -> Self {
        match status {
            JobStatus::Completed => Self::Completed,
            JobStatus::Failed => Self::Failed,
            JobStatus::TimedOut => Self::TimedOut,
            JobStatus::Killed => Self::Killed,
            JobStatus::Lost | JobStatus::Queued | JobStatus::Running => Self::Lost,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationSeverity {
    Info,
    Warning,
}

impl NotificationSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NotificationOutput {
    File {
        path: PathBuf,
        bytes: u64,
    },
    Preview {
        text: String,
        total_bytes: u64,
        truncated: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotificationSource {
    /// A session-owned local background shell command or subagent job.
    BackgroundJob {
        task_id: String,
        job_kind: JobKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turns: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        record_path: Option<PathBuf>,
    },
    /// A cross-session or isolated Git worktree session dispatched by a Bot or control plane.
    DispatchedSession {
        target_session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree_branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree_repo_root: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        additions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deletions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        changed_files: Option<u32>,
    },
    /// A dispatched project session asked a structured `AskUserQuestion`
    /// routed to its origin Bot for first-look triage before escalating to the user.
    DispatchedSessionQuestion {
        target_session_id: String,
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree_branch: Option<String>,
    },
    /// Any other host- or external-originated asynchronous event.
    External {
        source_kind: String,
        source_id: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionNotification {
    pub id: String,
    pub source: NotificationSource,
    pub status: NotificationStatus,
    pub severity: NotificationSeverity,
    pub description: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<NotificationOutput>,
}

impl SessionNotification {
    /// Stable producer-side identifier used for indexing/diagnostics.
    pub fn source_key(&self) -> &str {
        match &self.source {
            NotificationSource::BackgroundJob { task_id, .. } => task_id,
            NotificationSource::DispatchedSession {
                target_session_id, ..
            } => target_session_id,
            NotificationSource::DispatchedSessionQuestion { request_id, .. } => request_id,
            NotificationSource::External { source_id, .. } => source_id,
        }
    }

    pub fn background_job_task_id(&self) -> Option<&str> {
        match &self.source {
            NotificationSource::BackgroundJob { task_id, .. } => Some(task_id),
            _ => None,
        }
    }

    pub fn background_job_kind(&self) -> Option<JobKind> {
        match &self.source {
            NotificationSource::BackgroundJob { job_kind, .. } => Some(*job_kind),
            _ => None,
        }
    }

    pub fn background_job_agent_id(&self) -> Option<&str> {
        match &self.source {
            NotificationSource::BackgroundJob { agent_id, .. } => agent_id.as_deref(),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryChannel {
    Automatic,
    JobWait,
}

impl DeliveryChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::JobWait => "job_wait",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Scheduled,
    Delivered,
}

impl DeliveryState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Delivered => "delivered",
        }
    }
}
