use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_core::routines::{
    ROUTINE_FINISH_TOOL, build_routine_prompt_with_context, compute_next_run_ms,
    parse_quiet_routine_output, validate_routine,
};
use pig_core::store::Store;
use pig_protocol::{
    ApprovalDecision, DaemonMessage, Event, ExecMode, MessageDelivery, Op, Routine, RoutineChannel,
    RoutineRun, RoutineRunStatus, RoutineSchedule, TeamMessage, TeamSenderKind,
};
use serde::Serialize;
use tokio::sync::{Notify, broadcast};

const SCHEDULER_POLL_INTERVAL: Duration = Duration::from_secs(1);
const SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(15);
const PRECHECK_TIMEOUT: Duration = Duration::from_secs(30);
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
    routine_tool_items: Arc<Mutex<HashSet<String>>>,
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
            routine_tool_items: Arc::new(Mutex::new(HashSet::new())),
            creating_session: Arc::new(tokio::sync::Mutex::new(())),
            wake: Arc::new(Notify::new()),
        }
    }

    pub fn with_broadcast(mut self, broadcast: Arc<dyn Fn(DaemonMessage) + Send + Sync>) -> Self {
        self.broadcast = Some(broadcast);
        self
    }

    fn notify_updated(&self) {
        if let Some(broadcast) = &self.broadcast {
            broadcast(DaemonMessage::RoutinesUpdated);
        }
    }

    pub fn handle_core_event(&self, event: &Event) {
        match event {
            Event::ToolCallBegin { item_id, tool, .. }
                if matches!(
                    tool.as_str(),
                    "RoutineCreate" | "RoutineUpdate" | "RoutineDelete"
                ) =>
            {
                self.routine_tool_items
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(item_id.clone());
            }
            Event::ToolCallEnd {
                item_id,
                is_error,
                stopped,
                ..
            } => {
                let was_routine_tool = self
                    .routine_tool_items
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(item_id);
                if was_routine_tool && !*is_error && !*stopped {
                    self.wake.notify_one();
                    self.notify_updated();
                }
            }
            _ => {}
        }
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
            // Recompute schedules on startup without backfilling missed recurring runs:
            // if the daemon was down across scheduled ticks, fast-forward Cron/Interval
            // routines strictly past `now` instead of firing a burst of stale runs.
            for mut routine in store.list_routines(None, None, false) {
                if !routine.enabled {
                    continue;
                }
                let is_recurring = matches!(
                    routine.schedule,
                    RoutineSchedule::Cron { .. } | RoutineSchedule::Interval { .. }
                );
                let missed_recurring =
                    is_recurring && routine.next_run_at_ms.is_some_and(|next| next <= now);
                if routine.next_run_at_ms.is_none() || missed_recurring {
                    match compute_next_run_ms(&routine.schedule, now, routine.expires_at_ms) {
                        Ok(Some(next)) => {
                            routine.next_run_at_ms = Some(next);
                            routine.updated_at_ms = now;
                            let _ = store.upsert_routine(&routine);
                        }
                        Ok(None) if is_recurring => {
                            routine.next_run_at_ms = None;
                            routine.enabled = false;
                            routine.updated_at_ms = now;
                            let _ = store.upsert_routine(&routine);
                        }
                        _ => {}
                    }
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
            // Advance schedule BEFORE spawning so the same tick never fires twice,
            // and also advance recurring routines if an earlier run is still active
            // (skip overlapping tick rather than firing back-to-back right after).
            let next_run = match &routine.schedule {
                RoutineSchedule::Once { .. } => None,
                _ => compute_next_run_ms(&routine.schedule, now, routine.expires_at_ms)
                    .ok()
                    .flatten(),
            };
            if !self.try_acquire_in_flight(&routine.routine_id) {
                if matches!(
                    routine.schedule,
                    RoutineSchedule::Cron { .. } | RoutineSchedule::Interval { .. }
                ) {
                    routine.next_run_at_ms = next_run;
                    if next_run.is_none() {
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
                }
                continue;
            }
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
        self.list_filtered(bot_id, cwd, None, project_only).await
    }

    pub async fn list_filtered(
        &self,
        bot_id: Option<String>,
        cwd: Option<String>,
        team_channel_id: Option<String>,
        project_only: bool,
    ) -> Result<Vec<Routine>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_routines_filtered(
                bot_id.as_deref(),
                cwd.as_deref(),
                team_channel_id.as_deref(),
                project_only,
            ))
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
        self.notify_updated();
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
        self.notify_updated();
        Ok(saved)
    }

    pub async fn delete(&self, routine_id: String) -> Result<bool, String> {
        let data_dir = self.data_dir.clone();
        let deleted = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.delete_routine(&routine_id)
        })
        .await
        .map_err(|error| error.to_string())??;
        if deleted {
            self.notify_updated();
        }
        Ok(deleted)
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

    pub async fn recent_runs(&self, limit: usize) -> Result<Vec<RoutineRun>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_recent_routine_runs(limit))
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
            precheck_exit_code: None,
            delivered_message_id: None,
            started_at_ms,
            ended_at_ms: None,
        };
        self.persist_run(&run).await;

        let (resolved_bot_id, resolved_cwd, previous_run) =
            self.load_execution_context(&routine).await;

        // Zero-token precheck gate (Orca style): run local shell command before invoking the
        // model on scheduled / webhook triggers. Manual `run_now` bypasses precheck for testing.
        if trigger != "manual"
            && let Some(cmd) = routine
                .precheck_command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            match run_precheck_command(cmd, resolved_cwd.as_deref()).await {
                Ok(()) => {
                    run.precheck_exit_code = Some(0);
                }
                Err((code, note)) => {
                    run.status = RoutineRunStatus::SkippedPrecheck;
                    run.quiet = true;
                    run.precheck_exit_code = code;
                    let (redacted, _) = pig_utils::redact::redact_memory_secrets(&note);
                    run.summary = redacted.chars().take(1000).collect();
                    run.ended_at_ms = Some(now_ms());
                    self.finish_run(&mut routine, &run).await;
                    return Ok(run);
                }
            }
        }

        let (session_id, ephemeral_alongside) = match self
            .resolve_execution_session(&routine, resolved_bot_id.clone(), resolved_cwd.clone())
            .await
        {
            Ok(pair) => pair,
            Err(error) => {
                run.status = RoutineRunStatus::Failed;
                run.error = Some(error.clone());
                run.ended_at_ms = Some(now_ms());
                self.deliver_to_team_channel(&routine, &mut run, resolved_bot_id.as_deref())
                    .await;
                self.finish_run(&mut routine, &run).await;
                return Ok(run);
            }
        };
        run.session_id = Some(session_id.clone());
        self.persist_run(&run).await;

        let mut rx = self.events.subscribe();
        let prompt = build_routine_prompt_with_context(
            &routine,
            trigger,
            webhook_payload.as_deref(),
            previous_run.as_ref(),
        );
        // Always enforce Auto permissions (workspace sandbox + explicit approval on risky tools):
        // unattended routines NEVER escalate to FullAccess or bypass BotCapabilities.
        if let Err(error) = self
            .agent_ops
            .send(Op::SendMessage {
                session_id: session_id.clone(),
                content: prompt,
                files: Vec::new(),
                skills: Vec::new(),
                images: Vec::new(),
                permissions: ExecMode::Auto.permissions(),
                delivery: MessageDelivery::Queue,
            })
            .await
        {
            run.status = RoutineRunStatus::Failed;
            run.error = Some(error.to_string());
            run.ended_at_ms = Some(now_ms());
            self.deliver_to_team_channel(&routine, &mut run, resolved_bot_id.as_deref())
                .await;
            self.finish_run(&mut routine, &run).await;
            return Ok(run);
        }

        let approval_timeout = Duration::from_secs(routine.approval_timeout_secs.max(1));
        let wall_deadline = tokio::time::Instant::now() + ROUTINE_MAX_WALL_TIME;
        let mut pending_approval: Option<(String, tokio::time::Instant)> = None;
        let mut reply_text = String::new();
        let mut tracked_routine_tools: HashMap<String, String> = HashMap::new();
        let mut structured_quiet: Option<String> = None;
        let mut structured_failure: Option<String> = None;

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
                        Event::ToolCallBegin { session_id: sid, item_id, tool, .. }
                            if sid == session_id && tool == ROUTINE_FINISH_TOOL =>
                        {
                            tracked_routine_tools.insert(item_id, tool);
                        }
                        Event::ToolCallEnd { session_id: sid, item_id, output, is_error, .. }
                            if sid == session_id =>
                        {
                            if tracked_routine_tools.remove(&item_id).is_some() && !is_error {
                                let outcome = parse_routine_tool_field(&output, "outcome")
                                    .unwrap_or_default()
                                    .to_ascii_lowercase();
                                if outcome == "quiet" {
                                    let reason = parse_routine_tool_field(&output, "reason")
                                        .unwrap_or_default();
                                    structured_quiet = Some(reason);
                                } else if outcome == "failed" {
                                    let reason = parse_routine_tool_field(&output, "reason")
                                        .unwrap_or_else(|| output.trim().to_string());
                                    let details = parse_routine_tool_field(&output, "details");
                                    let combined = match details {
                                        Some(d) if !d.is_empty() => format!("{reason}: {d}"),
                                        _ => reason,
                                    };
                                    structured_failure = Some(combined);
                                }
                            }
                        }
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
                            let (is_quiet_sentinel, cleaned) = parse_quiet_routine_output(&reply_text);
                            if let Some(failure_msg) = structured_failure.take() {
                                run.status = RoutineRunStatus::Failed;
                                run.quiet = false;
                                let (redacted_err, _) = pig_utils::redact::redact_memory_secrets(&failure_msg);
                                run.error = Some(redacted_err.chars().take(2000).collect());
                                if !cleaned.is_empty() {
                                    let (redacted, _) = pig_utils::redact::redact_memory_secrets(&cleaned);
                                    run.summary = redacted.chars().take(4000).collect();
                                }
                            } else if routine.quiet_when_no_update
                                && (structured_quiet.is_some() || is_quiet_sentinel)
                            {
                                run.status = RoutineRunStatus::Quiet;
                                run.quiet = true;
                                if let Some(reason) = structured_quiet.take().filter(|s| !s.is_empty()) {
                                    let (redacted, _) = pig_utils::redact::redact_memory_secrets(&reason);
                                    run.summary = redacted.chars().take(1000).collect();
                                } else {
                                    run.summary.clear();
                                }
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
        self.deliver_to_team_channel(&routine, &mut run, resolved_bot_id.as_deref())
            .await;
        self.finish_run(&mut routine, &run).await;
        Ok(run)
    }

    async fn load_execution_context(
        &self,
        routine: &Routine,
    ) -> (Option<String>, Option<String>, Option<RoutineRun>) {
        let data_dir = self.data_dir.clone();
        let routine_id = routine.routine_id.clone();
        let explicit_bot = routine.bot_id.clone();
        let explicit_cwd = routine.cwd.clone();
        let team_channel_id = routine.team_channel_id.clone();
        tokio::task::spawn_blocking(move || {
            let Ok(store) = Store::open(&data_dir) else {
                return (explicit_bot, explicit_cwd, None);
            };
            let mut resolved_bot = explicit_bot;
            let mut resolved_cwd = explicit_cwd;
            if let Some(cid) = team_channel_id.as_deref()
                && let Some(channel) = store.get_team_channel(cid)
            {
                if resolved_bot.is_none() {
                    resolved_bot = channel
                        .lead_bot_id
                        .clone()
                        .or_else(|| channel.member_bot_ids.first().cloned());
                }
                if resolved_cwd
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    resolved_cwd = channel
                        .workspaces
                        .iter()
                        .find(|w| w.device_id.is_none() && !w.cwd.trim().is_empty())
                        .or_else(|| channel.workspaces.first())
                        .map(|w| w.cwd.clone());
                }
            }
            let previous_run = store
                .list_routine_runs(&routine_id, 10)
                .into_iter()
                .find(|r| {
                    !matches!(
                        r.status,
                        RoutineRunStatus::Running | RoutineRunStatus::SkippedPrecheck
                    )
                });
            (resolved_bot, resolved_cwd, previous_run)
        })
        .await
        .unwrap_or_else(|_| (routine.bot_id.clone(), routine.cwd.clone(), None))
    }

    async fn deliver_to_team_channel(
        &self,
        routine: &Routine,
        run: &mut RoutineRun,
        effective_bot_id: Option<&str>,
    ) {
        let Some(channel_id) = routine
            .team_channel_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            return;
        };
        if run.quiet
            || matches!(
                run.status,
                RoutineRunStatus::Quiet
                    | RoutineRunStatus::SkippedPrecheck
                    | RoutineRunStatus::Cancelled
                    | RoutineRunStatus::Running
            )
        {
            return;
        }
        let body = match run.status {
            RoutineRunStatus::Succeeded => {
                if run.summary.trim().is_empty() {
                    return;
                }
                format!("**[Routine: {}]**\n\n{}", routine.name, run.summary.trim())
            }
            RoutineRunStatus::Failed | RoutineRunStatus::TimedOut => {
                let err = run
                    .error
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Routine run failed");
                if run.summary.trim().is_empty() {
                    format!("**[Routine Failed: {}]**\n\n{err}", routine.name)
                } else {
                    format!(
                        "**[Routine Failed: {}]**\n\n{err}\n\n{}",
                        routine.name,
                        run.summary.trim()
                    )
                }
            }
            _ => return,
        };

        let data_dir = self.data_dir.clone();
        let cid = channel_id.clone();
        let thread_id = routine
            .team_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let bot_id = effective_bot_id.map(str::to_string);
        let duration_ms = run
            .ended_at_ms
            .map(|end| end.saturating_sub(run.started_at_ms));
        let created_at_ms = run.ended_at_ms.unwrap_or_else(now_ms);
        let message_id = format!("tmsg_{}", uuid::Uuid::new_v4().simple());
        let mid_clone = message_id.clone();

        let delivered = tokio::task::spawn_blocking(move || -> bool {
            let Ok(store) = Store::open(&data_dir) else {
                return false;
            };
            if store.get_team_channel(&cid).is_none() {
                return false;
            }
            let valid_thread = thread_id.filter(|tid| {
                store
                    .get_team_thread(tid)
                    .is_some_and(|t| t.channel_id == cid)
            });
            let (sender_kind, sender_id, sender_name) = if let Some(bid) = bot_id {
                let name = store
                    .list_bots()
                    .into_iter()
                    .find(|b| b.bot_id == bid)
                    .map(|b| b.name)
                    .unwrap_or_else(|| bid.clone());
                (TeamSenderKind::Bot, bid, name)
            } else {
                (
                    TeamSenderKind::System,
                    "routine".to_string(),
                    "Routine".to_string(),
                )
            };
            let msg = TeamMessage {
                message_id: mid_clone,
                channel_id: cid,
                thread_id: valid_thread,
                sender_kind,
                sender_id,
                sender_name,
                content: body,
                mentions: Vec::new(),
                reply_to_message_id: None,
                images: Vec::new(),
                assignment_id: None,
                hop: 0,
                steps: Vec::new(),
                duration_ms,
                task_card: None,
                created_at_ms,
            };
            store.append_team_message(&msg).is_ok()
        })
        .await
        .unwrap_or(false);

        if delivered {
            run.delivered_message_id = Some(message_id);
            if let Some(broadcast) = &self.broadcast {
                broadcast(DaemonMessage::TeamUpdated {
                    channel_id: Some(channel_id),
                });
            }
        }
    }

    async fn resolve_execution_session(
        &self,
        routine: &Routine,
        resolved_bot_id: Option<String>,
        resolved_cwd: Option<String>,
    ) -> Result<(String, bool), String> {
        if routine.channel == RoutineChannel::InChat && routine.team_channel_id.is_none() {
            if let Some(target) = routine.target_session_id.clone().filter(|s| !s.is_empty()) {
                return Ok((target, false));
            }
            let data_dir = self.data_dir.clone();
            let bot_id = resolved_bot_id.clone();
            let cwd = resolved_cwd.clone();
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
        let global = resolved_cwd
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty();
        let cwd = if global {
            PathBuf::new()
        } else {
            PathBuf::from(resolved_cwd.as_deref().unwrap_or_default())
        };
        self.agent_ops
            .send(Op::NewSession {
                cwd,
                provider_id: routine.provider_id.clone(),
                model_id: routine.model_id.clone(),
                reasoning_level: routine.reasoning_level.clone(),
                permissions: Some(ExecMode::Auto.permissions()),
                plan_enabled: Some(false),
                bot_id: resolved_bot_id,
                global,
                remote_device_id: None,
                worktree: false,
                channel_id: routine.team_channel_id.clone(),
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
                    let ephemeral = routine.channel == RoutineChannel::Alongside
                        || routine.team_channel_id.is_some();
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

fn parse_routine_tool_field(output: &str, key: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(output)
        .ok()
        .and_then(|val| val.get(key).and_then(serde_json::Value::as_str).map(str::trim).map(str::to_string))
        .filter(|s| !s.is_empty())
}

async fn run_precheck_command(
    command: &str,
    cwd: Option<&str>,
) -> Result<(), (Option<i32>, String)> {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-lc", command]);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            cmd.current_dir(path);
        }
    }
    let output = match tokio::time::timeout(PRECHECK_TIMEOUT, cmd.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            return Err((None, format!("Precheck failed to spawn: {error}")));
        }
        Err(_) => {
            return Err((
                None,
                format!("Precheck timed out after {}s", PRECHECK_TIMEOUT.as_secs()),
            ));
        }
    };
    if output.status.success() {
        return Ok(());
    }
    let code = output.status.code();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr.lines().next().unwrap_or("").to_string()
    } else if !stdout.is_empty() {
        stdout.lines().next().unwrap_or("").to_string()
    } else {
        String::new()
    };
    let summary = match (code, detail.is_empty()) {
        (Some(c), true) => format!("Precheck exited with code {c}"),
        (Some(c), false) => format!("Precheck exited with code {c}: {detail}"),
        (None, true) => "Precheck terminated by signal".to_string(),
        (None, false) => format!("Precheck terminated: {detail}"),
    };
    Err((code, summary))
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
            team_channel_id: None,
            team_thread_id: None,
            target_session_id: None,
            schedule: RoutineSchedule::Interval { every_secs: 3600 },
            channel: RoutineChannel::Alongside,
            precheck_command: None,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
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
            precheck_exit_code: None,
            delivered_message_id: None,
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
