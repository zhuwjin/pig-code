use std::path::PathBuf;

use pig_protocol::{CoreError, JobStatus, JobSummary, SessionNotification};
use rusqlite::params;

use super::Store;
use super::notifications::schedule_notification_on;

#[derive(Clone, Debug)]
pub struct BackgroundJob {
    pub summary: JobSummary,
    pub detached: bool,
    pub record_path: Option<PathBuf>,
    pub result_path: Option<PathBuf>,
    pub turns: Option<u32>,
    pub model: Option<String>,
    pub run: Option<crate::job::AgentRunMetadata>,
    pub terminal_notification_suppressed: bool,
}

fn task_error(error: impl std::fmt::Display) -> CoreError {
    CoreError::JobStore {
        detail: error.to_string(),
    }
}

pub(super) fn write_background_job(
    conn: &rusqlite::Connection,
    session_id: &str,
    task: &BackgroundJob,
) -> Result<(), CoreError> {
    let summary = &task.summary;
    conn.execute(
        "INSERT INTO background_jobs (
            session_id, task_id, kind, agent_id, command, state, exit_code, reason,
            detached, output_path, output_tail, record_path, result_path,
            started_at_ms, ended_at_ms, turns, model, run_id, parent_agent_id,
            delegation_depth, profile, run_input_tokens, run_cache_read_tokens,
            run_output_tokens, terminal_notification_suppressed
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)
        ON CONFLICT(session_id, task_id) DO UPDATE SET
            kind = excluded.kind, agent_id = excluded.agent_id,
            command = excluded.command, state = excluded.state,
            exit_code = excluded.exit_code, reason = excluded.reason,
            detached = excluded.detached, output_path = excluded.output_path,
            output_tail = excluded.output_tail, record_path = excluded.record_path,
            result_path = excluded.result_path, started_at_ms = excluded.started_at_ms,
            ended_at_ms = excluded.ended_at_ms, turns = excluded.turns, model = excluded.model,
            run_id = excluded.run_id, parent_agent_id = excluded.parent_agent_id,
            delegation_depth = excluded.delegation_depth, profile = excluded.profile,
            run_input_tokens = excluded.run_input_tokens,
            run_cache_read_tokens = excluded.run_cache_read_tokens,
            run_output_tokens = excluded.run_output_tokens,
            terminal_notification_suppressed = excluded.terminal_notification_suppressed
        WHERE background_jobs.state NOT IN ('completed', 'failed', 'timed_out', 'killed', 'lost')
            OR excluded.state NOT IN ('queued', 'running')",
        params![
            session_id,
            summary.id,
            summary.kind.as_str(),
            summary.agent_id,
            summary.command,
            summary.status.as_str(),
            summary.exit_code,
            summary.reason,
            task.detached,
            summary
                .spill_path
                .as_ref()
                .map(|path| path.display().to_string()),
            summary.output_tail,
            task.record_path
                .as_ref()
                .map(|path| path.display().to_string()),
            task.result_path
                .as_ref()
                .map(|path| path.display().to_string()),
            summary.started_at_ms as i64,
            summary.ended_at_ms.map(|value| value as i64),
            task.turns,
            task.model,
            task.run.as_ref().map(|run| run.run_id.as_str()),
            task.run
                .as_ref()
                .and_then(|run| run.parent_agent_id.as_deref()),
            task.run.as_ref().map(|run| run.delegation_depth),
            task.run.as_ref().map(|run| run.profile.as_str()),
            task.run.as_ref().map(|run| run.usage.0 as i64),
            task.run.as_ref().map(|run| run.usage.1 as i64),
            task.run.as_ref().map(|run| run.usage.2 as i64),
            task.terminal_notification_suppressed,
        ],
    )
    .map_err(task_error)?;
    Ok(())
}

impl Store {
    pub fn upsert_background_task(
        &self,
        session_id: &str,
        task: &BackgroundJob,
    ) -> Result<(), CoreError> {
        write_background_job(&self.conn, session_id, task)
    }

    pub fn record_terminal_task(
        &mut self,
        session_id: &str,
        task: &BackgroundJob,
        notification: &SessionNotification,
    ) -> Result<(), CoreError> {
        let transaction = self.conn.transaction().map_err(task_error)?;
        write_background_job(&transaction, session_id, task)?;
        if task.detached && !task.terminal_notification_suppressed {
            schedule_notification_on(&transaction, session_id, notification)?;
        }
        transaction.commit().map_err(task_error)
    }

    pub fn background_jobs(&self, session_id: &str) -> Result<Vec<BackgroundJob>, CoreError> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT task_id, kind, agent_id, command, state, exit_code, reason, detached,
                        output_path, output_tail, record_path, result_path, started_at_ms,
                        ended_at_ms, turns, model, run_id, parent_agent_id, delegation_depth,
                        profile, run_input_tokens, run_cache_read_tokens, run_output_tokens,
                        terminal_notification_suppressed
                 FROM background_jobs WHERE session_id = ?1 ORDER BY started_at_ms, task_id",
            )
            .map_err(task_error)?;
        let rows = statement
            .query_map(params![session_id], |row| {
                let kind = match row.get::<_, String>(1)?.as_str() {
                    "shell" => pig_protocol::JobKind::Shell,
                    "subagent" => pig_protocol::JobKind::Subagent,
                    other => {
                        return Err(rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            format!("unknown task kind: {other}").into(),
                        ));
                    }
                };
                let status = match row.get::<_, String>(4)?.as_str() {
                    "queued" => JobStatus::Queued,
                    "running" => JobStatus::Running,
                    "completed" => JobStatus::Completed,
                    "failed" => JobStatus::Failed,
                    "timed_out" => JobStatus::TimedOut,
                    "killed" => JobStatus::Killed,
                    "lost" => JobStatus::Lost,
                    other => {
                        return Err(rusqlite::Error::FromSqlConversionFailure(
                            4,
                            rusqlite::types::Type::Text,
                            format!("unknown task state: {other}").into(),
                        ));
                    }
                };
                let agent_id: Option<String> = row.get(2)?;
                let run = match (agent_id.clone(), row.get::<_, Option<String>>(16)?) {
                    (Some(agent_id), Some(run_id)) => Some(crate::job::AgentRunMetadata {
                        agent_id,
                        run_id,
                        parent_agent_id: row.get::<_, Option<String>>(17)?,
                        delegation_depth: row
                            .get::<_, Option<i64>>(18)?
                            .unwrap_or(0)
                            .clamp(0, u32::MAX as i64)
                            as u32,
                        profile: row.get::<_, Option<String>>(19)?.unwrap_or_default(),
                        usage: (
                            row.get::<_, Option<i64>>(20)?.unwrap_or(0).max(0) as u64,
                            row.get::<_, Option<i64>>(21)?.unwrap_or(0).max(0) as u64,
                            row.get::<_, Option<i64>>(22)?.unwrap_or(0).max(0) as u64,
                        ),
                    }),
                    _ => None,
                };
                Ok(BackgroundJob {
                    summary: JobSummary {
                        id: row.get(0)?,
                        kind,
                        command: row.get(3)?,
                        status,
                        exit_code: row.get(5)?,
                        reason: row.get(6)?,
                        started_at_ms: row.get::<_, i64>(12)? as u64,
                        ended_at_ms: row.get::<_, Option<i64>>(13)?.map(|value| value as u64),
                        output_tail: row.get(9)?,
                        agent_id,
                        spill_path: row.get::<_, Option<String>>(8)?.map(PathBuf::from),
                    },
                    detached: row.get(7)?,
                    record_path: row.get::<_, Option<String>>(10)?.map(PathBuf::from),
                    result_path: row.get::<_, Option<String>>(11)?.map(PathBuf::from),
                    turns: row.get(14)?,
                    model: row.get(15)?,
                    run,
                    terminal_notification_suppressed: row.get(23)?,
                })
            })
            .map_err(task_error)?;
        rows.map(|row| row.map_err(task_error)).collect()
    }

    pub fn recover_interrupted_tasks(
        &mut self,
        session_id: &str,
    ) -> Result<Vec<SessionNotification>, CoreError> {
        let tasks = self.background_jobs(session_id)?;
        let transaction = self.conn.transaction().map_err(task_error)?;
        let mut recovered = Vec::new();
        for mut task in tasks {
            if !task.detached
                || !matches!(
                    task.summary.status,
                    JobStatus::Queued | JobStatus::Running
                )
            {
                continue;
            }
            let ended_at_ms = crate::model_io::now_ms();
            let notification =
                crate::job::notification::lost_notification(session_id, &task, ended_at_ms);
            task.summary.status = JobStatus::Lost;
            task.summary.exit_code = None;
            task.summary.ended_at_ms = Some(ended_at_ms);
            task.summary.reason =
                Some("The previous process ended before a terminal state was observed".to_string());
            write_background_job(&transaction, session_id, &task)?;
            if !task.terminal_notification_suppressed {
                schedule_notification_on(&transaction, session_id, &notification)?;
            }
            recovered.push(notification);
        }
        transaction.commit().map_err(task_error)?;
        Ok(recovered)
    }

    pub fn recover_terminal_notifications(
        &mut self,
        session_id: &str,
    ) -> Result<Vec<SessionNotification>, CoreError> {
        let mut recovered = Vec::new();
        for task in self.background_jobs(session_id)? {
            if !task.detached
                || task.terminal_notification_suppressed
                || !task.summary.status.is_terminal()
            {
                continue;
            }
            let notification =
                crate::job::notification::background_notification(session_id, &task);
            if self.notification_delivery(&notification.id)?.is_some() {
                continue;
            }
            self.schedule_notification(session_id, &notification)?;
            recovered.push(notification);
        }
        Ok(recovered)
    }

    pub fn delete_session_tasks(&self, session_id: &str) -> Result<(), CoreError> {
        self.delete_session_notifications(session_id)?;
        self.conn
            .execute(
                "DELETE FROM background_jobs WHERE session_id = ?1",
                params![session_id],
            )
            .map_err(task_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pig_protocol::{
        DeliveryChannel, DeliveryState, JobKind, NotificationSeverity, NotificationSource,
        NotificationStatus,
    };

    fn job_notification() -> SessionNotification {
        SessionNotification {
            id: "task:s1:b1:completed".into(),
            source: NotificationSource::BackgroundJob {
                task_id: "b1".into(),
                job_kind: JobKind::Shell,
                exit_code: Some(0),
                turns: None,
                model: None,
                agent_id: None,
                record_path: None,
            },
            status: NotificationStatus::Completed,
            severity: NotificationSeverity::Info,
            description: "done".into(),
            title: "Background shell completed".into(),
            body: "done".into(),
            duration_ms: Some(10),
            output: None,
        }
    }

    #[test]
    fn terminal_task_and_outbox_commit_together() {
        let dir = std::env::temp_dir().join(format!("pig-terminal-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = Store::open(&dir).expect("open store");
        let notification = job_notification();
        let task = BackgroundJob {
            summary: JobSummary {
                id: "b1".into(),
                kind: JobKind::Shell,
                command: "cargo test".into(),
                status: JobStatus::Completed,
                exit_code: Some(0),
                reason: None,
                started_at_ms: 10,
                ended_at_ms: Some(20),
                output_tail: "tail".into(),
                agent_id: None,
                spill_path: Some("/tmp/task.log".into()),
            },
            detached: true,
            record_path: Some("/tmp/context.jsonl".into()),
            result_path: Some("/tmp/result.md".into()),
            turns: Some(3),
            model: Some("mock-model".into()),
            run: None,
            terminal_notification_suppressed: false,
        };
        store
            .record_terminal_task("s1", &task, &notification)
            .expect("atomic terminal");
        store
            .record_terminal_task("s1", &task, &notification)
            .expect("idempotent terminal");
        let restored = store.background_jobs("s1").expect("task rows");
        assert_eq!(restored.len(), 1);
        assert_eq!(restored[0].summary.status, JobStatus::Completed);
        assert_eq!(restored[0].summary.output_tail, "tail");
        assert_eq!(restored[0].turns, Some(3));
        assert_eq!(restored[0].model.as_deref(), Some("mock-model"));
        assert_eq!(
            restored[0].result_path.as_deref(),
            Some(std::path::Path::new("/tmp/result.md"))
        );
        assert_eq!(store.pending_notifications("s1").expect("pending").len(), 1);
        let mut stale = task.clone();
        stale.summary.status = JobStatus::Running;
        stale.summary.ended_at_ms = None;
        store
            .upsert_background_task("s1", &stale)
            .expect("stale snapshot");
        assert_eq!(
            store.background_jobs("s1").expect("task rows")[0]
                .summary
                .status,
            JobStatus::Completed,
            "an active snapshot cannot overwrite a saved terminal state"
        );

        store
            .mark_delivered(
                std::slice::from_ref(&notification.id),
                DeliveryChannel::Automatic,
                30,
            )
            .expect("deliver");
        store
            .mark_delivered(
                std::slice::from_ref(&notification.id),
                DeliveryChannel::JobWait,
                40,
            )
            .expect("idempotent delivery");
        assert_eq!(
            store
                .notification_delivery(&notification.id)
                .expect("delivery"),
            Some((DeliveryState::Delivered, Some(DeliveryChannel::Automatic))),
            "a later channel cannot overwrite the first durable delivery"
        );
        store
            .reconcile_with_history("s1", &[])
            .expect("revoke missing receipt");
        assert_eq!(store.pending_notifications("s1").expect("pending").len(), 1);
        store
            .reconcile_with_history(
                "s1",
                &[(notification.id.clone(), DeliveryChannel::Automatic)],
            )
            .expect("restore receipt");
        assert!(
            store
                .pending_notifications("s1")
                .expect("pending")
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn agent_run_metadata_survives_reopen_and_marks_interrupted_work_lost() {
        let dir = std::env::temp_dir().join(format!("pig-agent-run-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::open(&dir).expect("open store");
        let run = crate::job::AgentRunMetadata {
            agent_id: "a1-1".into(),
            run_id: "run-1".into(),
            parent_agent_id: Some("a-parent".into()),
            delegation_depth: 2,
            profile: "explore".into(),
            usage: (11, 12, 13),
        };
        let task = BackgroundJob {
            summary: JobSummary {
                id: "b1".into(),
                kind: JobKind::Subagent,
                command: "Subagent explore: catalog".into(),
                status: JobStatus::Running,
                exit_code: None,
                reason: None,
                started_at_ms: 10,
                ended_at_ms: None,
                output_tail: String::new(),
                agent_id: Some(run.agent_id.clone()),
                spill_path: None,
            },
            detached: true,
            record_path: Some("agent.jsonl".into()),
            result_path: Some("agent.result.md".into()),
            turns: Some(3),
            model: Some("mock-model".into()),
            run: Some(run.clone()),
            terminal_notification_suppressed: false,
        };
        store
            .upsert_background_task("s1", &task)
            .expect("persist run");
        drop(store);

        let mut store = Store::open(&dir).expect("reopen store");
        store
            .recover_interrupted_tasks("s1")
            .expect("recover interrupted run");
        let restored = store.background_jobs("s1").expect("task rows");
        assert_eq!(restored[0].summary.status, JobStatus::Lost);
        assert_eq!(restored[0].run.as_ref(), Some(&run));
        assert_eq!(restored[0].turns, Some(3));
        assert_eq!(restored[0].model.as_deref(), Some("mock-model"));
        assert_eq!(
            restored[0].record_path.as_deref(),
            Some(std::path::Path::new("agent.jsonl"))
        );
        assert_eq!(
            restored[0].result_path.as_deref(),
            Some(std::path::Path::new("agent.result.md"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
