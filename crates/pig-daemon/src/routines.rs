use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_core::routines::{
    build_routine_prompt, compute_next_run_ms, parse_quiet_routine_output, validate_routine,
};
use pig_core::store::Store;
use pig_protocol::{
    ApprovalDecision, DaemonMessage, Event, ExecMode, MessageDelivery, Op, Routine, RoutineChannel,
    RoutineRun, RoutineRunStatus, RoutineSchedule,
};
use serde::Serialize;
use tokio::sync::{Notify, broadcast};

const SCHEDULER_POLL_INTERVAL: Duration = Duration::from_secs(1);
const SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(15);
const ROUTINE_MAX_WALL_TIME: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Debug, Serialize)]
pub struct WebhookTriggerResult {
    pub accepted: bool,
    pub duplicate: bool,
    pub run: Option<RoutineRun>,
}

#[derive(Clone)]
pub struct RoutineManager {
    data_dir: PathBuf,
    agent_ops: async_channel::Sender<Op>,
    events: broadcast::Sender<Event>,
    broadcast: Option<Arc<dyn Fn(DaemonMessage) + Send + Sync>>,
    in_flight: Arc<Mutex<HashSet<String>>>,
    creating_session: Arc<tokio::sync::Mutex<()>>,
    wake: Arc<Notify>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl RoutineManager {
    pub fn new(data_dir: PathBuf, agent_ops: async_channel::Sender<Op>) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            data_dir,
            agent_ops,
            events,
            broadcast: None,
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            creating_session: Arc::new(tokio::sync::Mutex::new(())),
            wake: Arc::new(Notify::new()),
        }
    }

    pub fn with_broadcast(mut self, broadcast: Arc<dyn Fn(DaemonMessage) + Send + Sync>) -> Self {
        self.broadcast = Some(broadcast);
        self
    }

    pub fn handle_core_event(&self, event: &Event) {
        let _ = self.events.send(event.clone());
    }

    /// Recover interrupted runs left by a prior crash/restart and spawn the
    /// background scheduler loop.
    pub fn start(&self) {
        let data_dir = self.data_dir.clone();
        let recovered = (|| -> usize {
            let Ok(store) = Store::open(&data_dir) else {
                return 0;
            };
            let now = now_ms();
            let count = store.recover_interrupted_routine_runs(now);
            // Backfill missing next_run_at_ms for enabled scheduled routines on startup.
            for mut routine in store.list_routines(None, None, false) {
                if !routine.enabled || routine.next_run_at_ms.is_some() {
                    continue;
                }
                if let Ok(Some(next)) =
                    compute_next_run_ms(&routine.schedule, now, routine.expires_at_ms)
                {
                    routine.next_run_at_ms = Some(next);
                    let _ = store.upsert_routine(&routine);
                }
            }
            count
        })();
        if recovered > 0 {
            tracing::info!(recovered, "recovered interrupted routine runs after daemon restart");
        }

        let manager = self.clone();
        tokio::spawn(async move {
            loop {
                manager.dispatch_due().await;
                tokio::select! {
                    _ = tokio::time::sleep(SCHEDULER_POLL_INTERVAL) => {}
                    _ = manager.wake.notified() => {}
                }
            }
        });
    }

    async fn dispatch_due(&self) {
        let data_dir = self.data_dir.clone();
        let now = now_ms();
        let due = tokio::task::spawn_blocking(move || {
            Store::open(&data_dir)
                .map(|store| store.due_routines(now))
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default();

        for mut routine in due {
            if !self.try_acquire_in_flight(&routine.routine_id) {
                continue;
            }
            // Advance schedule BEFORE spawning so the same tick never fires twice.
            let next_run = match &routine.schedule {
                RoutineSchedule::Once { .. } => None,
                _ => compute_next_run_ms(&routine.schedule, now, routine.expires_at_ms)
                    .ok()
                    .flatten(),
            };
            routine.next_run_at_ms = next_run;
            if next_run.is_none()
                && !matches!(routine.schedule, RoutineSchedule::Webhook { .. })
            {
                routine.enabled = false;
            }
            routine.updated_at_ms = now;
            let persist_dir = self.data_dir.clone();
            let updated_routine = routine.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(store) = Store::open(&persist_dir) {
                    let _ = store.upsert_routine(&updated_routine);
                }
            })
            .await;

            let manager = self.clone();
            tokio::spawn(async move {
                let _ = manager
                    .execute_locked(routine, "schedule", None, None)
                    .await;
            });
        }
    }

    fn try_acquire_in_flight(&self, routine_id: &str) -> bool {
        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.insert(routine_id.to_string())
    }

    fn release_in_flight(&self, routine_id: &str) {
        let mut guard = self
            .in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(routine_id);
    }

    pub async fn list(
        &self,
        bot_id: Option<String>,
        cwd: Option<String>,
        project_only: bool,
    ) -> Result<Vec<Routine>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_routines(bot_id.as_deref(), cwd.as_deref(), project_only))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn upsert(&self, mut routine: Routine) -> Result<Routine, String> {
        let now = now_ms();
        if routine.routine_id.trim().is_empty() {
            routine.routine_id = format!("rt_{}", uuid::Uuid::new_v4().simple());
        }
        if routine.created_at_ms == 0 {
            routine.created_at_ms = now;
        }
        routine.updated_at_ms = now;
        if routine.approval_timeout_secs == 0 {
            routine.approval_timeout_secs = 1800;
        }
        validate_routine(&routine)?;
        if routine.enabled {
            if routine.next_run_at_ms.is_none() {
                routine.next_run_at_ms =
                    compute_next_run_ms(&routine.schedule, now, routine.expires_at_ms)?;
            }
        } else {
            routine.next_run_at_ms = None;
        }
        let data_dir = self.data_dir.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.upsert_routine(&routine)
        })
        .await
        .map_err(|error| error.to_string())??;
        self.wake.notify_one();
        Ok(saved)
    }

    pub async fn toggle(&self, routine_id: String, enabled: bool) -> Result<Routine, String> {
        let data_dir = self.data_dir.clone();
        let now = now_ms();
        let saved = tokio::task::spawn_blocking(move || -> Result<Routine, String> {
            let store = Store::open(&data_dir)?;
            let mut routine = store
                .get_routine(&routine_id)
                .ok_or_else(|| format!("routine `{routine_id}` not found"))?;
            routine.enabled = enabled;
            routine.updated_at_ms = now;
            routine.next_run_at_ms = if enabled {
                compute_next_run_ms(&routine.schedule, now, routine.expires_at_ms)?
            } else {
                None
            };
            store.upsert_routine(&routine)
        })
        .await
        .map_err(|error| error.to_string())??;
        self.wake.notify_one();
        Ok(saved)
    }

    pub async fn delete(&self, routine_id: String) -> Result<bool, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.delete_routine(&routine_id)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn runs(&self, routine_id: String, limit: usize) -> Result<Vec<RoutineRun>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_routine_runs(&routine_id, limit))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// Execute a routine immediately ("Test run" / "Run now") and return the completed run record.
    pub async fn run_now(&self, routine_id: String) -> Result<RoutineRun, String> {
        let data_dir = self.data_dir.clone();
        let routine = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store
                .get_routine(&routine_id)
                .ok_or_else(|| format!("routine `{routine_id}` not found"))
        })
        .await
        .map_err(|error| error.to_string())??;

        if !self.try_acquire_in_flight(&routine.routine_id) {
            return Err(format!("routine `{}` is already running", routine.routine_id));
        }
        self.execute_locked(routine, "manual", None, None).await
    }

    /// Validate a webhook token, deduplicate `delivery_id`, and trigger execution.
    pub async fn trigger_webhook(
        &self,
        routine_id: String,
        token: String,
        delivery_id: String,
        payload: Option<String>,
    ) -> Result<WebhookTriggerResult, String> {
        if delivery_id.trim().is_empty() {
            return Err("delivery_id cannot be empty".to_string());
        }
        let data_dir = self.data_dir.clone();
        let rid = routine_id.clone();
        let did = delivery_id.clone();
        let now = now_ms();
        let (routine, claimed) = tokio::task::spawn_blocking(move || -> Result<(Routine, bool), String> {
            let store = Store::open(&data_dir)?;
            let routine = store
                .get_routine(&rid)
                .ok_or_else(|| format!("routine `{rid}` not found"))?;
            if !routine.enabled {
                return Err(format!("routine `{rid}` is disabled"));
            }
            let expected = match &routine.schedule {
                RoutineSchedule::Webhook { secret_token } => secret_token.as_bytes(),
                _ => return Err(format!("routine `{rid}` is not a webhook routine")),
            };
            if !constant_time_eq(expected, token.as_bytes()) {
                return Err("invalid webhook token".to_string());
            }
            let claimed = store.claim_webhook_delivery(&rid, &did, now)?;
            Ok((routine, claimed))
        })
        .await
        .map_err(|error| error.to_string())??;

        if !claimed {
            return Ok(WebhookTriggerResult {
                accepted: false,
                duplicate: true,
                run: None,
            });
        }
        if !self.try_acquire_in_flight(&routine.routine_id) {
            return Err(format!("routine `{}` is already running", routine.routine_id));
        }
        let run = self
            .execute_locked(routine, "webhook", Some(delivery_id), payload)
            .await?;
        Ok(WebhookTriggerResult {
            accepted: true,
            duplicate: false,
            run: Some(run),
        })
    }

    async fn execute_locked(
        &self,
        routine: Routine,
        trigger: &str,
        delivery_id: Option<String>,
        webhook_payload: Option<String>,
    ) -> Result<RoutineRun, String> {
        let routine_id = routine.routine_id.clone();
        let result = self
            .execute_inner(routine, trigger, delivery_id, webhook_payload)
            .await;
        self.release_in_flight(&routine_id);
        result
    }

    async fn execute_inner(
        &self,
        mut routine: Routine,
        trigger: &str,
        delivery_id: Option<String>,
        webhook_payload: Option<String>,
    ) -> Result<RoutineRun, String> {
        let started_at_ms = now_ms();
        let run_id = format!("run_{}", uuid::Uuid::new_v4().simple());
        let mut run = RoutineRun {
            run_id: run_id.clone(),
            routine_id: routine.routine_id.clone(),
            trigger: trigger.to_string(),
            delivery_id,
            session_id: None,
            status: RoutineRunStatus::Running,
            quiet: false,
            summary: String::new(),
            error: None,
            started_at_ms,
            ended_at_ms: None,
        };
        self.persist_run(&run).await;

        let (session_id, ephemeral_alongside) = match self.resolve_execution_session(&routine).await
        {
            Ok(pair) => pair,
            Err(error) => {
                run.status = RoutineRunStatus::Failed;
                run.error = Some(error.clone());
                run.ended_at_ms = Some(now_ms());
                self.finish_run(&mut routine, &run).await;
                return Ok(run);
            }
        };
        run.session_id = Some(session_id.clone());
        self.persist_run(&run).await;

        let mut rx = self.events.subscribe();
        let prompt = build_routine_prompt(&routine, trigger, webhook_payload.as_deref());
        // Always enforce Auto permissions (workspace sandbox + explicit approval on risky tools):
        // unattended routines NEVER escalate to FullAccess or bypass BotCapabilities.
        if let Err(error) = self
            .agent_ops
            .send(Op::SendMessage {
                session_id: session_id.clone(),
                content: prompt,
                files: Vec::new(),
                images: Vec::new(),
                permissions: ExecMode::Auto.permissions(),
                delivery: MessageDelivery::Queue,
            })
            .await
        {
            run.status = RoutineRunStatus::Failed;
            run.error = Some(error.to_string());
            run.ended_at_ms = Some(now_ms());
            self.finish_run(&mut routine, &run).await;
            return Ok(run);
        }

        let approval_timeout = Duration::from_secs(routine.approval_timeout_secs.max(1));
        let wall_deadline = tokio::time::Instant::now() + ROUTINE_MAX_WALL_TIME;
        let mut pending_approval: Option<(String, tokio::time::Instant)> = None;
        let mut reply_text = String::new();

        loop {
            let next_deadline = match &pending_approval {
                Some((_, deadline)) => (*deadline).min(wall_deadline),
                None => wall_deadline,
            };
            let sleep = tokio::time::sleep_until(next_deadline);
            tokio::pin!(sleep);
            tokio::select! {
                _ = &mut sleep => {
                    if let Some((request_id, _)) = pending_approval.take() {
                        let _ = self.agent_ops.send(Op::ApprovalReply {
                            request_id,
                            decision: ApprovalDecision::Reject,
                            feedback: Some(format!(
                                "Routine approval timed out after {}s without human confirmation.",
                                routine.approval_timeout_secs
                            )),
                        }).await;
                        let _ = self.agent_ops.send(Op::Interrupt {
                            session_id: session_id.clone(),
                        }).await;
                        run.status = RoutineRunStatus::TimedOut;
                        run.error = Some("Approval timed out without human confirmation".to_string());
                    } else {
                        let _ = self.agent_ops.send(Op::Interrupt {
                            session_id: session_id.clone(),
                        }).await;
                        run.status = RoutineRunStatus::TimedOut;
                        run.error = Some("Routine exceeded maximum wall-clock duration".to_string());
                    }
                    break;
                }
                recv = rx.recv() => {
                    let event = match recv {
                        Ok(event) => event,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            run.status = RoutineRunStatus::Failed;
                            run.error = Some("Daemon event stream closed".to_string());
                            break;
                        }
                    };
                    match event {
                        Event::TextDone { session_id: sid, full_text, .. } if sid == session_id => {
                            if !reply_text.is_empty() {
                                reply_text.push('\n');
                            }
                            reply_text.push_str(&full_text);
                        }
                        Event::ApprovalRequested { session_id: sid, request_id, .. } if sid == session_id => {
                            pending_approval = Some((request_id, tokio::time::Instant::now() + approval_timeout));
                        }
                        Event::ApprovalResolved { session_id: sid, request_id } if sid == session_id => {
                            if pending_approval.as_ref().is_some_and(|(id, _)| id == &request_id) {
                                pending_approval = None;
                            }
                        }
                        Event::TurnComplete { session_id: sid, .. } if sid == session_id => {
                            let (is_quiet, cleaned) = parse_quiet_routine_output(&reply_text);
                            if routine.quiet_when_no_update && is_quiet {
                                run.status = RoutineRunStatus::Quiet;
                                run.quiet = true;
                                run.summary.clear();
                            } else {
                                run.status = RoutineRunStatus::Succeeded;
                                run.quiet = false;
                                let (redacted, _) = pig_utils::redact::redact_memory_secrets(&cleaned);
                                run.summary = redacted.chars().take(4000).collect();
                            }
                            break;
                        }
                        Event::TurnAborted { session_id: sid, .. } if sid == session_id => {
                            run.status = RoutineRunStatus::Cancelled;
                            break;
                        }
                        Event::Error { session_id: Some(sid), error, .. } if sid == session_id => {
                            run.status = RoutineRunStatus::Failed;
                            run.error = Some(format!("{error:?}"));
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        if ephemeral_alongside {
            let _ = self
                .agent_ops
                .send(Op::UpdateSessionMeta {
                    session_id,
                    pinned: None,
                    archived: Some(true),
                    title: None,
                })
                .await;
        }

        run.ended_at_ms = Some(now_ms());
        self.finish_run(&mut routine, &run).await;
        Ok(run)
    }

    async fn resolve_execution_session(&self, routine: &Routine) -> Result<(String, bool), String> {
        if routine.channel == RoutineChannel::InChat {
            if let Some(target) = routine.target_session_id.clone().filter(|s| !s.is_empty()) {
                return Ok((target, false));
            }
            let data_dir = self.data_dir.clone();
            let bot_id = routine.bot_id.clone();
            let cwd = routine.cwd.clone();
            let existing = tokio::task::spawn_blocking(move || -> Option<String> {
                let store = Store::open(&data_dir).ok()?;
                let mut sessions: Vec<_> = store
                    .sorted_sessions()
                    .into_iter()
                    .filter(|s| !s.archived)
                    .filter(|s| match (&bot_id, &cwd) {
                        (Some(bid), _) => s.bot_id.as_deref() == Some(bid.as_str()),
                        (None, Some(path)) => s.bot_id.is_none() && s.cwd.to_string_lossy() == path.as_str(),
                        (None, None) => false,
                    })
                    .collect();
                sessions.sort_by_key(|s| s.created_at);
                sessions.first().map(|s| s.id.clone())
            })
            .await
            .ok()
            .flatten();
            if let Some(sid) = existing {
                return Ok((sid, false));
            }
        }

        let _create_guard = self.creating_session.lock().await;
        let mut rx = self.events.subscribe();
        let global = routine.cwd.as_deref().map(str::trim).unwrap_or("").is_empty();
        let cwd = if global {
            PathBuf::new()
        } else {
            PathBuf::from(routine.cwd.as_deref().unwrap_or_default())
        };
        self.agent_ops
            .send(Op::NewSession {
                cwd,
                provider_id: None,
                model_id: None,
                reasoning_level: None,
                permissions: Some(ExecMode::Auto.permissions()),
                plan_enabled: Some(false),
                bot_id: routine.bot_id.clone(),
                global,
                remote_device_id: None,
                worktree: false,
                channel_id: None,
            })
            .await
            .map_err(|error| error.to_string())?;

        let deadline = tokio::time::Instant::now() + SESSION_CREATE_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err("timed out creating routine execution session".to_string());
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(Event::SessionConfigured { session_id, .. })) => {
                    let ephemeral = routine.channel == RoutineChannel::Alongside;
                    return Ok((session_id, ephemeral));
                }
                Ok(Ok(_)) => continue,
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err("daemon event stream closed while starting routine".to_string());
                }
                Err(_) => return Err("timed out creating routine execution session".to_string()),
            }
        }
    }

    async fn persist_run(&self, run: &RoutineRun) {
        let data_dir = self.data_dir.clone();
        let run = run.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(store) = Store::open(&data_dir) {
                let _ = store.upsert_routine_run(&run);
            }
        })
        .await;
    }

    async fn finish_run(&self, routine: &mut Routine, run: &RoutineRun) {
        self.persist_run(run).await;
        let data_dir = self.data_dir.clone();
        let rid = routine.routine_id.clone();
        let status = run.status;
        let ended = run.ended_at_ms.unwrap_or_else(now_ms);
        let updated = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir).ok()?;
            let mut latest = store.get_routine(&rid)?;
            latest.last_run_at_ms = Some(ended);
            latest.last_status = Some(status);
            latest.updated_at_ms = ended;
            let _ = store.upsert_routine(&latest);
            Some(latest)
        })
        .await
        .ok()
        .flatten();
        if let Some(latest) = updated {
            *routine = latest;
        } else {
            routine.last_run_at_ms = Some(ended);
            routine.last_status = Some(status);
            routine.updated_at_ms = ended;
        }
        if let Some(broadcast) = &self.broadcast {
            broadcast(DaemonMessage::RoutineRunFinished {
                routine: routine.clone(),
                run: run.clone(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finish_run_persists_and_broadcasts_routine_run_finished() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!(
            "pig-daemon-routine-finish-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&data_dir).expect("data dir");

        let mut routine = Routine {
            routine_id: "rt_notify".to_string(),
            name: "Daily Digest".to_string(),
            prompt: "Summarize updates".to_string(),
            bot_id: Some("bot_daily".to_string()),
            cwd: None,
            target_session_id: None,
            schedule: RoutineSchedule::Interval { every_secs: 3600 },
            channel: RoutineChannel::Alongside,
            quiet_when_no_update: true,
            approval_timeout_secs: 1800,
            expires_at_ms: None,
            enabled: true,
            next_run_at_ms: None,
            last_run_at_ms: None,
            last_status: None,
            created_at_ms: 1000,
            updated_at_ms: 1000,
        };
        {
            let store = Store::open(&data_dir).expect("store");
            store.upsert_routine(&routine).expect("upsert routine");
        }

        let captured: Arc<Mutex<Vec<DaemonMessage>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = captured.clone();
        let (ops_tx, _ops_rx) = async_channel::unbounded();
        let manager = RoutineManager::new(data_dir.clone(), ops_tx).with_broadcast(Arc::new(
            move |message| {
                captured_clone
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(message);
            },
        ));

        let run = RoutineRun {
            run_id: "run_1".to_string(),
            routine_id: routine.routine_id.clone(),
            trigger: "schedule".to_string(),
            delivery_id: None,
            session_id: Some("sess_1".to_string()),
            status: RoutineRunStatus::Succeeded,
            quiet: false,
            summary: "All checks green".to_string(),
            error: None,
            started_at_ms: 2000,
            ended_at_ms: Some(2500),
        };
        manager.finish_run(&mut routine, &run).await;

        let messages = captured
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(messages.len(), 1);
        match &messages[0] {
            DaemonMessage::RoutineRunFinished {
                routine: pushed_routine,
                run: pushed_run,
            } => {
                assert_eq!(pushed_routine.routine_id, "rt_notify");
                assert_eq!(pushed_routine.last_status, Some(RoutineRunStatus::Succeeded));
                assert_eq!(pushed_routine.last_run_at_ms, Some(2500));
                assert_eq!(pushed_run.run_id, "run_1");
                assert_eq!(pushed_run.summary, "All checks green");
            }
            other => panic!("unexpected daemon message: {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
