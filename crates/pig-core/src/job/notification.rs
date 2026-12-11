//! Thin adapter translating local background jobs (`Shell` / `Subagent`)
//! into generic [`SessionNotification`] envelopes delivered by the session
//! notification engine.

use pig_protocol::{
    DeliveryChannel, JobKind, JobStatus, NotificationOutput, NotificationSeverity,
    NotificationSource, NotificationStatus, SessionNotification,
};

use crate::session::notifications::human_duration;
use crate::store::BackgroundJob;

use super::registry::JobEntry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryReceipt {
    pub channel: DeliveryChannel,
    pub confirmed: bool,
}

#[derive(Clone, Debug)]
pub enum JobChange {
    Snapshot {
        session_id: String,
        task: Option<BackgroundJob>,
    },
    Terminal {
        session_id: String,
        owner_agent_id: Option<String>,
        task: Box<BackgroundJob>,
        notification: SessionNotification,
    },
}

pub(crate) fn publish_change(sender: &async_channel::Sender<JobChange>, change: JobChange) {
    let (session_id, task_id, terminal) = match &change {
        JobChange::Snapshot { session_id, task } => (
            session_id.clone(),
            task.as_ref().map(|task| task.summary.id.clone()),
            false,
        ),
        JobChange::Terminal {
            session_id, task, ..
        } => (session_id.clone(), Some(task.summary.id.clone()), true),
    };
    if let Err(error) = sender.send_blocking(change) {
        tracing::error!(
            %session_id,
            task_id = task_id.as_deref().unwrap_or(""),
            terminal,
            error = ?error,
            "task change could not reach the session manager"
        );
    }
}

pub fn snapshot_change(session_id: &str, entry: &JobEntry) -> JobChange {
    JobChange::Snapshot {
        session_id: session_id.to_string(),
        task: Some(entry.background()),
    }
}

pub fn terminal_change(session_id: &str, entry: &JobEntry) -> JobChange {
    JobChange::Terminal {
        session_id: session_id.to_string(),
        owner_agent_id: entry.owner_agent_id.clone(),
        task: Box::new(entry.background()),
        notification: terminal_notification(session_id, entry),
    }
}

pub fn terminal_notification(session_id: &str, entry: &JobEntry) -> SessionNotification {
    let ended_at = entry.ended_at.unwrap_or(entry.started_at);
    let duration_ms = ended_at
        .saturating_sub(entry.started_at)
        .saturating_mul(1_000);
    let output_path = entry
        .result_path
        .clone()
        .or_else(|| entry.spill_path().map(std::path::Path::to_path_buf));
    let output = output_path.and_then(|path| {
        std::fs::metadata(&path)
            .ok()
            .map(|metadata| NotificationOutput::File {
                path,
                bytes: metadata.len(),
            })
    });
    let output = output.or_else(|| {
        (!entry.output.is_empty()).then(|| NotificationOutput::Preview {
            text: super::registry::tail_chars(&entry.output, 16_000),
            total_bytes: entry.output.len() as u64,
            truncated: entry.output.len() > 16_000,
        })
    });
    SessionNotification {
        id: notification_id(session_id, &entry.id, entry.status),
        source: NotificationSource::BackgroundJob {
            task_id: entry.id.clone(),
            job_kind: entry.kind,
            exit_code: entry.exit_code,
            turns: entry.turns,
            model: entry.model.clone(),
            agent_id: entry.agent_id.clone(),
            record_path: entry.record_path.clone(),
        },
        status: NotificationStatus::from(entry.status),
        severity: notification_severity(entry.status),
        description: entry.command.clone(),
        title: notification_title(entry.kind, entry.status),
        body: notification_body(
            &entry.command,
            entry.status,
            duration_ms,
            entry.reason.as_deref(),
            entry.agent_id.as_deref(),
        ),
        duration_ms: Some(duration_ms),
        output,
    }
}

pub fn background_notification(session_id: &str, task: &BackgroundJob) -> SessionNotification {
    let summary = &task.summary;
    let duration_ms = summary
        .ended_at_ms
        .unwrap_or(summary.started_at_ms)
        .saturating_sub(summary.started_at_ms);
    let output_path = task
        .result_path
        .clone()
        .or_else(|| summary.spill_path.clone());
    let output = output_path
        .and_then(|path| {
            std::fs::metadata(&path)
                .ok()
                .map(|metadata| NotificationOutput::File {
                    path,
                    bytes: metadata.len(),
                })
        })
        .or_else(|| {
            (!summary.output_tail.is_empty()).then(|| NotificationOutput::Preview {
                text: summary.output_tail.clone(),
                total_bytes: summary.output_tail.len() as u64,
                truncated: true,
            })
        });
    SessionNotification {
        id: notification_id(session_id, &summary.id, summary.status),
        source: NotificationSource::BackgroundJob {
            task_id: summary.id.clone(),
            job_kind: summary.kind,
            exit_code: summary.exit_code,
            turns: task.turns,
            model: task.model.clone(),
            agent_id: summary.agent_id.clone(),
            record_path: task.record_path.clone(),
        },
        status: NotificationStatus::from(summary.status),
        severity: notification_severity(summary.status),
        description: summary.command.clone(),
        title: notification_title(summary.kind, summary.status),
        body: notification_body(
            &summary.command,
            summary.status,
            duration_ms,
            if summary.status == JobStatus::Lost {
                Some(
                    "The previous process ended before a terminal state was observed. Do not assume the task completed; inspect its output and rerun or resume it as appropriate.",
                )
            } else {
                summary.reason.as_deref()
            },
            summary.agent_id.as_deref(),
        ),
        duration_ms: Some(duration_ms),
        output,
    }
}

pub fn lost_notification(
    session_id: &str,
    task: &BackgroundJob,
    ended_at_ms: u64,
) -> SessionNotification {
    let mut task = task.clone();
    task.summary.status = JobStatus::Lost;
    task.summary.exit_code = None;
    task.summary.ended_at_ms = Some(ended_at_ms);
    task.summary.reason = Some(
        "The previous process ended before a terminal state was observed. Do not assume the task completed; inspect its output and rerun or resume it as appropriate."
            .to_string(),
    );
    background_notification(session_id, &task)
}

pub fn notification_id(session_id: &str, task_id: &str, status: JobStatus) -> String {
    format!("task:{session_id}:{task_id}:{}", status.as_str())
}

pub fn notification_title(kind: JobKind, status: JobStatus) -> String {
    format!(
        "Background {} {}",
        kind.as_str(),
        status.as_str().replace('_', " ")
    )
}

pub fn notification_severity(status: JobStatus) -> NotificationSeverity {
    if status == JobStatus::Completed {
        NotificationSeverity::Info
    } else {
        NotificationSeverity::Warning
    }
}

pub fn notification_body(
    description: &str,
    status: JobStatus,
    duration_ms: u64,
    reason: Option<&str>,
    agent_id: Option<&str>,
) -> String {
    let outcome = match (status, reason) {
        (JobStatus::TimedOut, _) => format!("{description} timed out."),
        (JobStatus::Killed, Some(reason)) => {
            format!("{description} was stopped. Reason: {reason}")
        }
        (_, Some(reason)) => format!("{description} {}. Reason: {reason}", status.as_str()),
        (_, None) => format!("{description} {}.", status.as_str()),
    };
    let mut body = format!("Wall time: {}\n{outcome}", human_duration(duration_ms));
    if status != JobStatus::Completed
        && let Some(agent_id) = agent_id
    {
        body.push_str(&format!(
            "\n\nTo recover or continue this subagent, call Agent(resume=\"{agent_id}\", prompt=\"Pick up where you left off; redo the last tool call if its result was never observed.\").\nUse agent_id (\"{agent_id}\"), not task_id, when resuming. The subagent retains its full prior context."
        ));
    }
    body
}

pub fn active_job_reminder(registry: &super::registry::JobRegistry) -> Option<String> {
    let tasks = registry.lock().expect("task registry lock");
    let mut lines = vec![
        "<background-tasks>".to_string(),
        "These jobs are still active after compaction. Use JobOutput to inspect them or JobWait to wait for a terminal result; do not assume they completed.".to_string(),
    ];
    let mut count = 0usize;
    for entry in tasks.iter().filter(|entry| {
        !entry.foreground && matches!(entry.status, JobStatus::Queued | JobStatus::Running)
    }) {
        if count == 16 {
            lines.push("Additional active jobs are available through JobList.".to_string());
            break;
        }
        let description = entry.command.chars().take(500).collect::<String>();
        lines.push(format!(
            "<task id=\"{}\" kind=\"{}\" status=\"{}\">{}</task>",
            escape_xml(&entry.id),
            entry.kind.as_str(),
            entry.status.as_str(),
            escape_xml(&description),
        ));
        count += 1;
    }
    (count > 0).then(|| {
        lines.push("</background-tasks>".to_string());
        lines.join("\n")
    })
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_ids_are_stable_per_terminal_state() {
        assert_eq!(
            notification_id("s1", "b1", JobStatus::Completed),
            "task:s1:b1:completed"
        );
    }
}
