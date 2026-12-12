//! Generic asynchronous session notification engine & XML renderer.
//!
//! Renders any [`SessionNotification`] (regardless of upper-layer producer:
//! background shell/subagent jobs, control-plane dispatched sessions, or future
//! external events) and manages durable mailbox draining, rollout recording,
//! receipt reconciliation, and queue notifications.

use pig_protocol::{
    DeliveryChannel, Event, NotificationOutput, NotificationSource, SessionNotification,
};

use super::runner::entry::NotificationMailbox;
use super::*;

pub fn human_duration(ms: u64) -> String {
    if ms >= 60_000 {
        format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000)
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

pub fn render_notification(notification: &SessionNotification) -> String {
    let mut lines = match &notification.source {
        NotificationSource::BackgroundJob {
            task_id,
            exit_code,
            turns,
            model,
            agent_id,
            ..
        } => {
            let mut lines = vec![format!(
                "<notification id=\"{}\" category=\"task\" type=\"task.{}\" source_kind=\"background_job\" source_id=\"{}\"{}>",
                escape_xml(&notification.id),
                notification.status.as_str(),
                escape_xml(task_id),
                agent_id.as_ref().map_or_else(String::new, |id| {
                    format!(" agent_id=\"{}\"", escape_xml(id))
                }),
            )];
            lines.push(format!("Title: {}", notification.title));
            lines.push(format!("Severity: {}", notification.severity.as_str()));
            if let Some(exit_code) = exit_code {
                lines.push(format!("Exit code: {exit_code}"));
            }
            if let Some(turns) = turns {
                lines.push(format!("Steps: {turns}"));
            }
            if let Some(model) = model {
                lines.push(format!("Model: {model}"));
            }
            lines
        }
        NotificationSource::DispatchedSession {
            target_session_id,
            cwd,
            worktree_branch,
            worktree_repo_root,
            additions,
            deletions,
            changed_files,
        } => {
            let mut attrs = format!(
                "id=\"{}\" category=\"session\" type=\"session.{}\" source_kind=\"dispatched_session\" target_session_id=\"{}\"",
                escape_xml(&notification.id),
                notification.status.as_str(),
                escape_xml(target_session_id),
            );
            if let Some(branch) = worktree_branch {
                attrs.push_str(&format!(" worktree_branch=\"{}\"", escape_xml(branch)));
            }
            if let Some(cwd) = cwd {
                attrs.push_str(&format!(
                    " cwd=\"{}\"",
                    escape_xml(&cwd.display().to_string())
                ));
            }
            if let Some(root) = worktree_repo_root {
                attrs.push_str(&format!(
                    " worktree_repo_root=\"{}\"",
                    escape_xml(&root.display().to_string())
                ));
            }
            if let Some(changed) = changed_files {
                attrs.push_str(&format!(" changed_files=\"{changed}\""));
            }
            if let Some(add) = additions {
                attrs.push_str(&format!(" additions=\"{add}\""));
            }
            if let Some(del) = deletions {
                attrs.push_str(&format!(" deletions=\"{del}\""));
            }
            vec![
                format!("<notification {attrs}>"),
                format!("Title: {}", notification.title),
                format!("Severity: {}", notification.severity.as_str()),
            ]
        }
        NotificationSource::DispatchedSessionQuestion {
            target_session_id,
            request_id,
            cwd,
            worktree_branch,
        } => {
            let mut attrs = format!(
                "id=\"{}\" category=\"session\" type=\"session.question\" source_kind=\"dispatched_session_question\" target_session_id=\"{}\" request_id=\"{}\"",
                escape_xml(&notification.id),
                escape_xml(target_session_id),
                escape_xml(request_id),
            );
            if let Some(branch) = worktree_branch {
                attrs.push_str(&format!(" worktree_branch=\"{}\"", escape_xml(branch)));
            }
            if let Some(cwd) = cwd {
                attrs.push_str(&format!(
                    " cwd=\"{}\"",
                    escape_xml(&cwd.display().to_string())
                ));
            }
            vec![
                format!("<notification {attrs}>"),
                format!("Title: {}", notification.title),
                format!("Severity: {}", notification.severity.as_str()),
            ]
        }
        NotificationSource::External {
            source_kind,
            source_id,
        } => vec![
            format!(
                "<notification id=\"{}\" category=\"external\" type=\"external.{}\" source_kind=\"{}\" source_id=\"{}\">",
                escape_xml(&notification.id),
                notification.status.as_str(),
                escape_xml(source_kind),
                escape_xml(source_id),
            ),
            format!("Title: {}", notification.title),
            format!("Severity: {}", notification.severity.as_str()),
        ],
    };
    lines.push(notification.body.clone());
    if let Some(output) = &notification.output {
        match output {
            NotificationOutput::File { path, bytes } => {
                let path = path.display().to_string();
                lines.push(format!(
                    "<output-file path=\"{}\" bytes=\"{bytes}\">",
                    escape_xml(&path)
                ));
                lines.push(format!(
                    "Read the output file to retrieve the result: {}",
                    escape_xml(&path)
                ));
                lines.push("</output-file>".to_string());
            }
            NotificationOutput::Preview {
                text,
                total_bytes,
                truncated,
            } => {
                lines.push(format!(
                    "<output-preview bytes=\"{}\" total_bytes=\"{total_bytes}\" truncated=\"{truncated}\">",
                    text.len()
                ));
                lines.push(if *truncated {
                    "Showing the tail of the available output. No persisted full output is available.".to_string()
                } else {
                    "No persisted full output is available; this preview is the currently buffered output.".to_string()
                });
                lines.push(escape_xml(text));
                lines.push("</output-preview>".to_string());
            }
        }
    }
    lines.push("</notification>".to_string());
    lines.join("\n")
}

pub fn render_notification_batch(notifications: &[SessionNotification]) -> String {
    notifications
        .iter()
        .map(render_notification)
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

impl Session {
    pub(super) fn drain_ready_notifications(
        &mut self,
        mailbox: &NotificationMailbox,
        tx: &async_channel::Sender<Event>,
    ) -> usize {
        let ids = mailbox
            .lock()
            .expect("notification lock")
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return 0;
        }
        if self.rollout_failure.is_some() {
            self.note_notification_write_failure(ids.as_slice());
            self.report_rollout_failure(tx);
            return 0;
        }
        let pending = self
            .store
            .lock()
            .expect("store lock")
            .pending_notifications(&self.agent.id);
        let mut notifications = match pending {
            Ok(notifications) => notifications,
            Err(error) => {
                self.emit(
                    |session_id| Event::Error {
                        session_id: Some(session_id),
                        error,
                        fatal: false,
                    },
                    tx,
                );
                return 0;
            }
        };
        notifications.retain(|notification| {
            !self
                .delivery_receipts
                .lock()
                .expect("notification receipt lock")
                .contains_key(&notification.id)
                && ids.contains(&notification.id)
                && notification
                    .background_job_task_id()
                    .is_none_or(|task_id| !crate::job::job_wait_is_pending(&self.state, task_id))
        });
        if notifications.is_empty() {
            self.refresh_notification_queue(mailbox, tx);
            return 0;
        }
        let count = notifications.len();
        let model_text = render_notification_batch(&notifications);
        let sent_at_ms = crate::model_io::now_ms();
        self.record(&RolloutRecord::SessionNotificationBatch {
            notifications: notifications.clone(),
            model_text: model_text.clone(),
            sent_at_ms,
        });
        if self.rollout_failure.is_some() {
            self.note_notification_write_failure(ids.as_slice());
            self.report_rollout_failure(tx);
            self.refresh_notification_queue(mailbox, tx);
            return 0;
        }
        self.agent.history.push(ChatMsg::user(model_text.clone()));
        self.delivery_receipts
            .lock()
            .expect("notification receipt lock")
            .extend(notifications.iter().map(|notification| {
                (
                    notification.id.clone(),
                    crate::job::notification::DeliveryReceipt {
                        channel: DeliveryChannel::Automatic,
                        confirmed: false,
                    },
                )
            }));
        self.emit(
            |session_id| Event::SessionNotificationBatch {
                session_id,
                notifications,
                model_text,
                sent_at_ms,
            },
            tx,
        );
        self.sync_rollout();
        self.note_notification_write_failure(ids.as_slice());
        self.report_rollout_failure(tx);
        self.refresh_notification_queue(mailbox, tx);
        count
    }

    fn note_notification_write_failure(&mut self, ids: &[String]) {
        let Some(error) = self.rollout_failure.clone() else {
            return;
        };
        if let Err(error) = self
            .store
            .lock()
            .expect("store lock")
            .record_notification_error(ids, &format!("{error:?}"))
        {
            self.notification_delivery_failure = Some(error);
        }
    }

    pub(super) fn restore_delivery_receipts(&mut self, receipts: HashMap<String, DeliveryChannel>) {
        let mut current = self
            .delivery_receipts
            .lock()
            .expect("notification receipt lock");
        current.clear();
        current.extend(receipts.into_iter().map(|(id, channel)| {
            (
                id,
                crate::job::notification::DeliveryReceipt {
                    channel,
                    confirmed: true,
                },
            )
        }));
    }

    pub(super) fn reconcile_notification_history(&mut self) -> Result<(), CoreError> {
        let records = Rollout::load(
            &self
                .data_dir
                .join("sessions")
                .join(format!("{}.jsonl", self.agent.id)),
        )?;
        let receipts = crate::rollout::notification_delivery_receipts(&records);
        self.store
            .lock()
            .expect("store lock")
            .reconcile_with_history(
                &self.agent.id,
                &receipts
                    .iter()
                    .map(|(id, channel)| (id.clone(), *channel))
                    .collect::<Vec<_>>(),
            )?;
        self.restore_delivery_receipts(receipts);
        self.notification_reconcile_required = false;
        Ok(())
    }

    fn refresh_notification_queue(
        &mut self,
        mailbox: &NotificationMailbox,
        tx: &async_channel::Sender<Event>,
    ) {
        let pending = self
            .store
            .lock()
            .expect("store lock")
            .pending_notifications(&self.agent.id);
        let mut notifications = match pending {
            Ok(notifications) => notifications,
            Err(error) => {
                self.emit(
                    |session_id| Event::Error {
                        session_id: Some(session_id),
                        error,
                        fatal: false,
                    },
                    tx,
                );
                return;
            }
        };
        notifications.retain(|notification| {
            !self
                .delivery_receipts
                .lock()
                .expect("notification receipt lock")
                .contains_key(&notification.id)
        });
        *mailbox.lock().expect("notification lock") = notifications
            .iter()
            .map(|notification| notification.id.clone())
            .collect();
        self.emit(
            |session_id| Event::SessionNotificationQueueChanged {
                session_id,
                notifications,
            },
            tx,
        );
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use pig_protocol::{JobKind, NotificationSeverity, NotificationStatus};

    #[test]
    fn renderer_escapes_dynamic_output_and_preserves_structure() {
        let note = SessionNotification {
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
            description: "cargo test".into(),
            title: "Background shell completed".into(),
            body: "cargo test completed.".into(),
            duration_ms: Some(1_250),
            output: Some(NotificationOutput::Preview {
                text: "ok <xml> & more".into(),
                total_bytes: 15,
                truncated: false,
            }),
        };
        let text = render_notification(&note);
        assert!(text.contains("type=\"task.completed\""));
        assert!(text.contains("ok &lt;xml&gt; &amp; more"));
        assert!(!text.contains("ok <xml>"));
    }

    #[test]
    fn renderer_formats_dispatched_session_metadata() {
        let dispatched = SessionNotification {
            id: "dispatched:s-bot:s-wt:completed".into(),
            source: NotificationSource::DispatchedSession {
                target_session_id: "s-wt".into(),
                cwd: Some(std::path::PathBuf::from("/tmp/repo-wt")),
                worktree_branch: Some("pig/wt/s-wt".into()),
                worktree_repo_root: Some(std::path::PathBuf::from("/tmp/repo")),
                additions: Some(42),
                deletions: Some(7),
                changed_files: Some(3),
            },
            status: NotificationStatus::Completed,
            severity: NotificationSeverity::Info,
            description: "Refactor auth flow".into(),
            title: "Dispatched session completed".into(),
            body: "All tests pass.".into(),
            duration_ms: Some(4_200),
            output: None,
        };
        let text = render_notification(&dispatched);
        assert!(text.contains("category=\"session\""));
        assert!(text.contains("source_kind=\"dispatched_session\""));
        assert!(text.contains("target_session_id=\"s-wt\""));
        assert!(text.contains("worktree_branch=\"pig/wt/s-wt\""));
        assert!(text.contains("additions=\"42\" deletions=\"7\""));
    }
}
