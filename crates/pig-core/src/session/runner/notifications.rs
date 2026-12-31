use futures_util::stream::FuturesUnordered;
use pig_protocol::{CoreError, Event};

use super::entry::{SessionEntry, TurnFuture, resolve_entry};
use super::queue::{next_queue_id, queue_len, start_queued_head};
use super::{Manager, emit};

pub(super) fn sync_notification_mailbox(
    entry: &SessionEntry,
    store: &std::sync::Arc<std::sync::Mutex<crate::store::Store>>,
    session_id: &str,
) -> Result<Vec<pig_protocol::SessionNotification>, CoreError> {
    let mut notifications = store
        .lock()
        .expect("store lock")
        .pending_notifications(session_id)?;
    let receipts = entry
        .state
        .delivery_receipts
        .lock()
        .expect("notification receipt lock");
    notifications.retain(|notification| {
        !receipts.contains_key(&notification.id)
            && notification
                .background_job_task_id()
                .is_none_or(|task_id| !crate::job::job_wait_is_pending(&entry.state, task_id))
    });
    drop(receipts);
    *entry.notifications.lock().expect("notification lock") = notifications
        .iter()
        .map(|notification| notification.id.clone())
        .collect();
    Ok(notifications)
}

impl Manager {
    pub(super) fn retry_terminal_notifications(&mut self, event_tx: &async_channel::Sender<Event>) {
        for (session_id, task, notification) in std::mem::take(&mut self.pending_terminal) {
            if self.deleted_sessions.contains(&session_id) {
                continue;
            }
            let result = if let Some(entry) = self.sessions.get(&session_id) {
                entry
                    .state
                    .agents
                    .record_root_terminal(&task, &notification)
            } else {
                self.store.lock().expect("store lock").record_terminal_task(
                    &session_id,
                    &task,
                    &notification,
                )
            };
            if let Err(error) = result {
                tracing::warn!(
                    session_id = %session_id,
                    error = ?error,
                    "terminal task persistence failed; retrying in the background"
                );
                self.pending_terminal.push((session_id, task, notification));
            } else {
                self.emit_task_list(event_tx, &session_id);
            }
        }
    }

    pub(super) fn task_changed(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        change: crate::job::JobChange,
        turns: &mut FuturesUnordered<TurnFuture>,
    ) {
        match change {
            crate::job::JobChange::Snapshot { session_id, task } => {
                if self.deleted_sessions.contains(&session_id) {
                    return;
                }
                if let Some(task) = task {
                    let result = self
                        .store
                        .lock()
                        .expect("store lock")
                        .upsert_background_task(&session_id, &task);
                    if let Err(error) = result {
                        emit(
                            &event_tx,
                            Event::Error {
                                session_id: Some(session_id.clone()),
                                error,
                                fatal: false,
                            },
                        );
                    }
                }
                self.emit_task_list(&event_tx, &session_id);
            }
            crate::job::JobChange::Terminal {
                session_id,
                owner_agent_id,
                task,
                notification,
            } => {
                if self.deleted_sessions.contains(&session_id) {
                    return;
                }
                let detached = task.detached;
                let suppressed = task.terminal_notification_suppressed;
                if let Some(owner) = owner_agent_id {
                    let entry = self.sessions.get(&session_id);
                    let wait_delivered = entry.is_some_and(|entry| {
                        crate::job::job_wait_pending(&entry.state, &owner, &task.summary.id)
                    });
                    let owner_running =
                        entry.is_some_and(|entry| entry.state.agents.is_active(&owner));
                    let direct_notification =
                        detached && !suppressed && !wait_delivered && owner_running;
                    if direct_notification {
                        if let Some(entry) = self.sessions.get(&session_id) {
                            let text = crate::session::notifications::render_notification_batch(
                                std::slice::from_ref(&notification),
                            );
                            let steer =
                                crate::agent::AgentSteer::notification(notification.clone(), text);
                            match entry
                                .state
                                .agents
                                .push_terminal_notification(&owner, &task, steer)
                            {
                                Ok(()) => {
                                    self.emit_task_list(&event_tx, &session_id);
                                    return;
                                }
                                Err(error) => {
                                    tracing::warn!(session_id = %session_id, agent_id = %owner, %error, "direct-parent notification commit failed; using root fallback");
                                }
                            }
                        }
                    } else if !detached || suppressed || wait_delivered || owner_running {
                        let result = self
                            .store
                            .lock()
                            .expect("store lock")
                            .upsert_background_task(&session_id, task.as_ref());
                        if let Err(error) = result {
                            emit(
                                &event_tx,
                                Event::Error {
                                    session_id: Some(session_id),
                                    error,
                                    fatal: false,
                                },
                            );
                            return;
                        }
                        self.emit_task_list(&event_tx, &session_id);
                        return;
                    }
                }
                let result = if let Some(entry) = self.sessions.get(&session_id) {
                    entry
                        .state
                        .agents
                        .record_root_terminal(&task, &notification)
                } else {
                    self.store.lock().expect("store lock").record_terminal_task(
                        &session_id,
                        &task,
                        &notification,
                    )
                };
                if let Err(error) = result {
                    emit(
                        &event_tx,
                        Event::Error {
                            session_id: Some(session_id.clone()),
                            error,
                            fatal: false,
                        },
                    );
                    self.pending_terminal
                        .push((session_id, *task, notification));
                    return;
                }
                self.emit_task_list(&event_tx, &session_id);
                if !detached || suppressed {
                    return;
                }
                self.refresh_notification_queue(&event_tx, &session_id);
                self.start_notification_turn_if_ready(&event_tx, &session_id, turns);
            }
        }
    }

    fn emit_task_list(&self, event_tx: &async_channel::Sender<Event>, session_id: &str) {
        let Some(entry) = self.sessions.get(session_id) else {
            return;
        };
        let tasks = entry.state.task_snapshot();
        emit(
            event_tx,
            Event::JobListChanged {
                session_id: session_id.to_string(),
                tasks,
            },
        );
    }

    pub(super) fn refresh_notification_queue(
        &mut self,
        event_tx: &async_channel::Sender<Event>,
        session_id: &str,
    ) {
        self.retry_terminal_notifications(event_tx);
        let Some(entry) = self.sessions.get(session_id) else {
            return;
        };
        let notifications = match sync_notification_mailbox(entry, &self.store, session_id) {
            Ok(notifications) => notifications,
            Err(error) => {
                emit(
                    event_tx,
                    Event::Error {
                        session_id: Some(session_id.to_string()),
                        error,
                        fatal: false,
                    },
                );
                return;
            }
        };
        emit(
            event_tx,
            Event::SessionNotificationQueueChanged {
                session_id: session_id.to_string(),
                notifications,
            },
        );
    }

    pub(super) fn start_notification_turn_if_ready(
        &mut self,
        event_tx: &async_channel::Sender<Event>,
        session_id: &str,
        turns: &mut FuturesUnordered<TurnFuture>,
    ) -> bool {
        self.retry_terminal_notifications(event_tx);
        let Some(entry) = self.sessions.get_mut(session_id) else {
            return false;
        };
        start_notification_turn(entry, session_id, event_tx, turns, &self.store)
    }

    /// Enqueue a layer-agnostic async notification into a session's durable
    /// mailbox without touching `background_jobs`. If `wake` is true, cold
    /// sessions are opened and idle sessions immediately start a notification
    /// turn; busy sessions drain it cleanly at the next turn boundary.
    pub(super) fn enqueue_session_notification(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        session_id: String,
        notification: pig_protocol::SessionNotification,
        wake: bool,
        turns: &mut FuturesUnordered<TurnFuture>,
    ) {
        if self.deleted_sessions.contains(&session_id) {
            return;
        }
        let schedule_res = self
            .store
            .lock()
            .expect("store lock")
            .schedule_notification(&session_id, &notification);
        if let Err(error) = schedule_res {
            emit(
                &event_tx,
                Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: false,
                },
            );
            return;
        }
        let was_loaded = self.sessions.contains_key(&session_id);
        if wake && !was_loaded {
            self.open_session(event_tx.clone(), session_id.clone());
            if let Some(entry) = self.sessions.get_mut(&session_id) {
                entry.auto_drain = true;
            }
        }
        self.refresh_notification_queue(&event_tx, &session_id);
        if wake {
            self.start_notification_turn_if_ready(&event_tx, &session_id, turns);
        }
    }
}

pub(super) fn start_notification_turn(
    entry: &mut SessionEntry,
    session_id: &str,
    event_tx: &async_channel::Sender<Event>,
    turns: &mut FuturesUnordered<TurnFuture>,
    store: &std::sync::Arc<std::sync::Mutex<crate::store::Store>>,
) -> bool {
    if entry.session.is_none() || !entry.auto_drain {
        return false;
    }
    if queue_len(entry) > 0 {
        return start_queued_head(entry, session_id, event_tx, turns, store);
    }
    let notifications = match sync_notification_mailbox(entry, store, session_id) {
        Ok(notifications) => notifications,
        Err(error) => {
            emit(
                event_tx,
                Event::Error {
                    session_id: Some(session_id.to_string()),
                    error,
                    fatal: false,
                },
            );
            return false;
        }
    };
    emit(
        event_tx,
        Event::SessionNotificationQueueChanged {
            session_id: session_id.to_string(),
            notifications: notifications.clone(),
        },
    );
    if notifications.is_empty() {
        return false;
    }
    let resolved = match resolve_entry(entry) {
        Ok(resolved) => resolved,
        Err(error) => {
            emit(
                event_tx,
                Event::Error {
                    session_id: Some(session_id.to_string()),
                    error,
                    fatal: false,
                },
            );
            return false;
        }
    };
    let message = crate::session::PendingMessage {
        id: next_queue_id(&mut entry.queue_seq),
        text: String::new(),
        files: vec![],
        skills: vec![],
        referenced_sessions: vec![],
        images: vec![],
        permissions: entry.last_permissions,
        steer: false,
        held: false,
        recovered: false,
    };
    if super::queue::start_turn_inner(
        entry,
        session_id.to_string(),
        message,
        &resolved,
        true,
        event_tx,
        turns,
    )
    .is_err()
    {
        emit(
            event_tx,
            Event::Error {
                session_id: Some(session_id.to_string()),
                error: CoreError::Internal {
                    detail: "The session was busy; the notification stays queued.".to_string(),
                },
                fatal: false,
            },
        );
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use pig_protocol::{NotificationSeverity, JobKind, JobStatus};

    fn terminal_task() -> (crate::store::BackgroundJob, pig_protocol::SessionNotification) {
        let summary = pig_protocol::JobSummary {
            id: "b1".into(),
            kind: JobKind::Shell,
            command: "done".into(),
            status: JobStatus::Completed,
            exit_code: Some(0),
            reason: None,
            started_at_ms: 1,
            ended_at_ms: Some(2),
            output_tail: "done".into(),
            agent_id: None,
            spill_path: None,
        };
        let task = crate::store::BackgroundJob {
            summary: summary.clone(),
            detached: true,
            record_path: None,
            result_path: None,
            turns: None,
            model: None,
            run: None,
            terminal_notification_suppressed: false,
        };
        let notification = pig_protocol::SessionNotification {
            id: "task:s1:b1:completed".into(),
            source: pig_protocol::NotificationSource::BackgroundJob {
                task_id: "b1".into(),
                job_kind: JobKind::Shell,
                exit_code: Some(0),
                turns: None,
                model: None,
                agent_id: None,
                record_path: None,
            },
            status: pig_protocol::NotificationStatus::Completed,
            severity: NotificationSeverity::Info,
            description: "done".into(),
            title: "Background shell completed".into(),
            body: "done".into(),
            duration_ms: Some(1),
            output: None,
        };
        (task, notification)
    }

    #[test]
    fn an_inactive_subagent_owner_falls_back_to_the_root_notification() {
        let dir = std::env::temp_dir().join(format!(
            "pig-terminal-owner-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test data dir");
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "").expect("empty test config");
        let (event_tx, _event_rx) = async_channel::unbounded();
        let (_op_tx, op_rx) = async_channel::unbounded();
        let mut manager = Manager::new(
            &event_tx,
            op_rx,
            Some(config_path),
            dir.clone(),
            dir.clone(),
            std::sync::Arc::new(crate::credentials::CredentialManager::mock()),
            Default::default(),
            Default::default(),
        );
        let (task, notification) = terminal_task();
        manager.task_changed(
            event_tx.clone(),
            crate::job::JobChange::Terminal {
                session_id: "s1".into(),
                owner_agent_id: Some("agent-1".into()),
                task: Box::new(task),
                notification,
            },
            &mut FuturesUnordered::new(),
        );
        let store = manager.store.lock().expect("store lock");
        assert_eq!(
            store.background_jobs("s1").expect("task rows").len(),
            1,
            "the panel still sees the child's completed task"
        );
        let pending = store.pending_notifications("s1").expect("notifications");
        assert_eq!(pending.len(), 1, "the root receives the orphan's result");
        assert_eq!(pending[0].id, "task:s1:b1:completed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_terminal_writes_roll_back_and_retry_owned_facts() {
        let dir = std::env::temp_dir().join(format!("pig-terminal-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test data dir");
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "").expect("empty test config");
        let (event_tx, _event_rx) = async_channel::unbounded();
        let (_op_tx, op_rx) = async_channel::unbounded();
        let mut manager = Manager::new(
            &event_tx,
            op_rx,
            Some(config_path),
            dir.clone(),
            dir.clone(),
            std::sync::Arc::new(crate::credentials::CredentialManager::mock()),
            Default::default(),
            Default::default(),
        );
        rusqlite::Connection::open(dir.join("store.sqlite"))
            .expect("open store")
            .execute("DROP TABLE session_notifications", [])
            .expect("break the outbox");
        let (task, notification) = terminal_task();
        manager.task_changed(
            event_tx.clone(),
            crate::job::JobChange::Terminal {
                session_id: "s1".into(),
                owner_agent_id: None,
                task: Box::new(task),
                notification,
            },
            &mut FuturesUnordered::new(),
        );
        assert_eq!(manager.pending_terminal.len(), 1);
        assert!(
            manager
                .store
                .lock()
                .expect("store lock")
                .background_jobs("s1")
                .expect("task rows")
                .is_empty(),
            "the terminal fact and its outbox entry roll back together"
        );

        rusqlite::Connection::open(dir.join("store.sqlite"))
            .expect("open store")
            .execute("PRAGMA user_version = 0", [])
            .expect("reset schema version so Store::open recreates the outbox");
        crate::store::Store::open(&dir).expect("recreate the outbox schema");
        manager.retry_terminal_notifications(&event_tx);
        assert!(manager.pending_terminal.is_empty());
        assert_eq!(
            manager
                .store
                .lock()
                .expect("store lock")
                .background_jobs("s1")
                .expect("task rows")
                .len(),
            1
        );
        assert_eq!(
            manager
                .store
                .lock()
                .expect("store lock")
                .pending_notifications("s1")
                .expect("pending notifications")
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn enqueue_external_session_notification_does_not_touch_background_jobs() {
        let dir = std::env::temp_dir().join(format!(
            "pig-ext-notify-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test data dir");
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "").expect("empty test config");
        let (event_tx, _event_rx) = async_channel::unbounded();
        let (_op_tx, op_rx) = async_channel::unbounded();
        let mut manager = Manager::new(
            &event_tx,
            op_rx,
            Some(config_path),
            dir.clone(),
            dir.clone(),
            std::sync::Arc::new(crate::credentials::CredentialManager::mock()),
            Default::default(),
            Default::default(),
        );
        let notification = pig_protocol::SessionNotification {
            id: "dispatched:s-bot:s-wt:completed".into(),
            source: pig_protocol::NotificationSource::DispatchedSession {
                target_session_id: "s-wt".into(),
                cwd: Some(dir.clone()),
                worktree_branch: Some("pig/wt/s-wt".into()),
                worktree_repo_root: Some(dir.clone()),
                additions: Some(12),
                deletions: Some(3),
                changed_files: Some(2),
            },
            status: pig_protocol::NotificationStatus::Completed,
            severity: NotificationSeverity::Info,
            description: "Implement auth".into(),
            title: "Dispatched session completed".into(),
            body: "Done".into(),
            duration_ms: Some(500),
            output: None,
        };
        manager.enqueue_session_notification(
            event_tx.clone(),
            "s-bot".into(),
            notification.clone(),
            false,
            &mut FuturesUnordered::new(),
        );
        let store = manager.store.lock().expect("store lock");
        assert!(
            store.background_jobs("s-bot").expect("jobs").is_empty(),
            "external session notifications must not pollute background_jobs"
        );
        let pending = store.pending_notifications("s-bot").expect("pending");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, notification.id);
        assert!(pending[0].background_job_task_id().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
