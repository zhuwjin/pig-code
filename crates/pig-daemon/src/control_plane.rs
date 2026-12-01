use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_core::control_plane::{BoxFuture, ControlPlaneProvider};
use pig_core::store::Store;
use pig_protocol::{
    Assignment, AssignmentKind, AssignmentStatus, ControlPlaneLimits, DaemonMessage, Event,
    ExecMode, MessageDelivery, Op,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::client::{DaemonClient, RemoteConnectConfig};
use crate::relay::{RelayManager, default_device_name, load_saved_relay_credentials};
use crate::server::SharedState;

const SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(15);
const REMOTE_RPC_TIMEOUT: Duration = Duration::from_secs(60);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct ControlPlaneService {
    data_dir: PathBuf,
    cwd: PathBuf,
    agent_ops: async_channel::Sender<Op>,
    relay: RelayManager,
    state: Arc<Mutex<SharedState>>,
    events: broadcast::Sender<Event>,
    creating_session: Arc<tokio::sync::Mutex<()>>,
    limits: ControlPlaneLimits,
}

impl ControlPlaneService {
    pub(crate) fn new(
        data_dir: PathBuf,
        cwd: PathBuf,
        agent_ops: async_channel::Sender<Op>,
        relay: RelayManager,
        state: Arc<Mutex<SharedState>>,
    ) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            data_dir,
            cwd,
            agent_ops,
            relay,
            state,
            events,
            creating_session: Arc::new(tokio::sync::Mutex::new(())),
            limits: ControlPlaneLimits::default(),
        }
    }

    pub fn handle_core_event(&self, event: &Event) {
        let _ = self.events.send(event.clone());
    }

    fn is_local_device(&self, device_id: Option<&str>) -> bool {
        let Some(raw) = device_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return true;
        };
        if raw.eq_ignore_ascii_case("local") {
            return true;
        }
        self.relay
            .status()
            .device_id
            .as_deref()
            .is_some_and(|local_id| local_id == raw)
    }

    async fn call_remote_rpc(
        &self,
        device_id: &str,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let creds = load_saved_relay_credentials(&self.data_dir)
            .ok_or_else(|| "Relay account is not configured on this device.".to_string())?;
        let client = DaemonClient::connect_remote(
            RemoteConnectConfig {
                relay_url: creds.relay_url,
                session_token: creds.session_token,
                device_id: device_id.to_string(),
            },
            None,
            None,
        )
        .await
        .map_err(|error| format!("failed to connect to remote device `{device_id}`: {error}"))?;

        let request_id = format!("cp-{}", uuid::Uuid::new_v4().simple());
        client
            .send_rpc(request_id.clone(), method.to_string(), params)
            .map_err(|error| error.to_string())?;
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "timed out waiting for remote `{method}` on device `{device_id}`"
                ));
            }
            let msg = tokio::time::timeout(remaining, client.recv())
                .await
                .map_err(|_| {
                    format!("timed out waiting for remote `{method}` on device `{device_id}`")
                })?
                .map_err(|error| error.to_string())?;
            if let DaemonMessage::RpcResult { id, result, error } = msg
                && id == request_id
            {
                return match error {
                    Some(err) => Err(err),
                    None => Ok(result.unwrap_or(Value::Null)),
                };
            }
        }
    }

    pub async fn devices_list_json(&self) -> Result<Value, String> {
        let status = self.relay.status();
        let local_id = status
            .device_id
            .clone()
            .unwrap_or_else(|| "local".to_string());
        let local_name = status
            .device_name
            .clone()
            .unwrap_or_else(default_device_name);
        let workspaces = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .workspace_paths();
        let mut devices = vec![json!({
            "device_id": local_id,
            "name": local_name,
            "local": true,
            "online": true,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "workspaces": workspaces,
        })];
        if status.configured
            && let Ok(remote_devices) = self.relay.list_devices().await
        {
            for dev in remote_devices {
                if dev.device_id == local_id {
                    continue;
                }
                devices.push(json!({
                    "device_id": dev.device_id,
                    "name": dev.name,
                    "local": false,
                    "online": dev.online,
                    "os": dev.os,
                    "arch": dev.arch,
                    "workspaces": dev.workspaces,
                    "last_seen_ms": dev.last_seen_ms,
                }));
            }
        }
        Ok(json!({ "devices": devices }))
    }

    pub async fn workspaces_list_json(&self, device_id: Option<String>) -> Result<Value, String> {
        if !self.is_local_device(device_id.as_deref()) {
            let target = device_id.as_deref().unwrap_or_default();
            return self
                .call_remote_rpc(target, "control_plane.workspaces", json!({}), REMOTE_RPC_TIMEOUT)
                .await;
        }
        let data_dir = self.data_dir.clone();
        let default_cwd = self.cwd.clone();
        let list = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, String> {
            let store = Store::open(&data_dir)?;
            let mut out: Vec<Value> = store
                .workspaces()
                .into_iter()
                .filter(|w| !w.hidden)
                .map(|w| {
                    json!({
                        "path": w.path.display().to_string(),
                        "alias": w.alias,
                        "added_at": w.added_at,
                    })
                })
                .collect();
            let default_str = default_cwd.display().to_string();
            if !default_str.is_empty()
                && !out
                    .iter()
                    .any(|item| item["path"].as_str() == Some(default_str.as_str()))
            {
                out.push(json!({
                    "path": default_str,
                    "alias": Value::Null,
                    "added_at": 0,
                }));
            }
            Ok(out)
        })
        .await
        .map_err(|error| error.to_string())??;
        Ok(json!({
            "device_id": self.relay.status().device_id.unwrap_or_else(|| "local".to_string()),
            "workspaces": list,
        }))
    }

    pub async fn sessions_list_json(&self, device_id: Option<String>) -> Result<Value, String> {
        if !self.is_local_device(device_id.as_deref()) {
            let target = device_id.as_deref().unwrap_or_default();
            return self
                .call_remote_rpc(target, "control_plane.sessions", json!({}), REMOTE_RPC_TIMEOUT)
                .await;
        }
        let data_dir = self.data_dir.clone();
        let state = self.state.clone();
        let list = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, String> {
            let store = Store::open(&data_dir)?;
            let sessions = store.sorted_sessions();
            let guard = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let items = sessions
                .into_iter()
                .filter(|s| !s.archived)
                .map(|s| {
                    let (running, approvals, questions) = guard.session_live_status(&s.id);
                    json!({
                        "session_id": s.id,
                        "title": s.title,
                        "cwd": s.cwd.display().to_string(),
                        "bot_id": s.bot_id,
                        "global": s.global,
                        "updated_at": s.updated_at,
                        "running": running,
                        "pending_approvals": approvals.len(),
                        "pending_questions": questions.len(),
                    })
                })
                .collect();
            Ok(items)
        })
        .await
        .map_err(|error| error.to_string())??;
        Ok(json!({
            "device_id": self.relay.status().device_id.unwrap_or_else(|| "local".to_string()),
            "sessions": list,
        }))
    }

    pub async fn session_create_json(
        &self,
        device_id: Option<String>,
        cwd: String,
        bot_id: Option<String>,
        global: bool,
    ) -> Result<Value, String> {
        if !self.is_local_device(device_id.as_deref()) {
            let target = device_id.as_deref().unwrap_or_default();
            return self
                .call_remote_rpc(
                    target,
                    "control_plane.session_create",
                    json!({
                        "cwd": cwd,
                        "bot_id": bot_id,
                        "global": global,
                    }),
                    REMOTE_RPC_TIMEOUT,
                )
                .await;
        }
        let _guard = self.creating_session.lock().await;
        let mut rx = self.events.subscribe();
        let effective_global = global || cwd.trim().is_empty();
        let resolved_cwd = if effective_global {
            PathBuf::new()
        } else {
            PathBuf::from(&cwd)
        };
        // Security red line: Orchestrator ALWAYS starts sessions under Auto sandbox
        // permissions (never FullAccess, never bypassing approvals).
        self.agent_ops
            .send(Op::NewSession {
                cwd: resolved_cwd,
                provider_id: None,
                model_id: None,
                reasoning_level: None,
                permissions: Some(ExecMode::Auto.permissions()),
                plan_enabled: Some(false),
                bot_id: bot_id.clone(),
                global: effective_global,
                remote_device_id: None,
            })
            .await
            .map_err(|error| error.to_string())?;

        let deadline = tokio::time::Instant::now() + SESSION_CREATE_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err("timed out creating orchestrated session".to_string());
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(Event::SessionConfigured {
                    session_id,
                    cwd,
                    bot_id,
                    global,
                    ..
                })) => {
                    return Ok(json!({
                        "device_id": self.relay.status().device_id.unwrap_or_else(|| "local".to_string()),
                        "session_id": session_id,
                        "cwd": cwd.display().to_string(),
                        "bot_id": bot_id,
                        "global": global,
                    }));
                }
                Ok(Ok(_)) => continue,
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err("daemon event stream closed".to_string());
                }
                Err(_) => return Err("timed out creating orchestrated session".to_string()),
            }
        }
    }

    pub async fn session_send_json(
        &self,
        device_id: Option<String>,
        session_id: String,
        content: String,
        delivery: String,
        depth: u32,
    ) -> Result<Value, String> {
        if depth > self.limits.max_dispatch_depth {
            return Err(format!(
                "Dispatch depth limit exceeded ({depth} > {}). Halted automatically to prevent runaway orchestration.",
                self.limits.max_dispatch_depth
            ));
        }
        let now = now_ms();
        let assignment_id = format!("asg_{}", uuid::Uuid::new_v4().simple());
        let assignment = Assignment {
            assignment_id: assignment_id.clone(),
            kind: AssignmentKind::ControlPlaneDispatch,
            parent_assignment_id: None,
            channel_id: None,
            device_id: device_id.clone(),
            target_session_id: Some(session_id.clone()),
            source_bot_id: Some("pig-orchestrator".to_string()),
            target_bot_id: None,
            prompt: content.clone(),
            status: AssignmentStatus::Running,
            depth,
            hop: 0,
            has_external_side_effect: false,
            stall_count: 0,
            consecutive_error_count: 0,
            last_error_signature: None,
            summary: String::new(),
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
            ended_at_ms: None,
        };
        let store_dir = self.data_dir.clone();
        let to_save = assignment.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(mut store) = Store::open(&store_dir) {
                let _ = store.create_assignment(&to_save, "ControlPlaneSessionSend dispatched");
            }
        })
        .await;

        if !self.is_local_device(device_id.as_deref()) {
            let target = device_id.as_deref().unwrap_or_default();
            let mut res = self
                .call_remote_rpc(
                    target,
                    "control_plane.session_send",
                    json!({
                        "session_id": session_id,
                        "content": content,
                        "delivery": delivery,
                        "depth": depth,
                    }),
                    REMOTE_RPC_TIMEOUT,
                )
                .await?;
            if let Some(obj) = res.as_object_mut() {
                obj.insert("assignment_id".to_string(), json!(assignment_id));
            }
            return Ok(res);
        }

        let delivery_mode = if delivery.eq_ignore_ascii_case("steer") {
            MessageDelivery::Steer
        } else {
            MessageDelivery::Queue
        };
        self.agent_ops
            .send(Op::SendMessage {
                session_id: session_id.clone(),
                content,
                files: Vec::new(),
                images: Vec::new(),
                permissions: ExecMode::Auto.permissions(),
                delivery: delivery_mode,
            })
            .await
            .map_err(|error| error.to_string())?;

        Ok(json!({
            "accepted": true,
            "assignment_id": assignment_id,
            "device_id": self.relay.status().device_id.unwrap_or_else(|| "local".to_string()),
            "session_id": session_id,
            "delivery": if matches!(delivery_mode, MessageDelivery::Steer) { "steer" } else { "queue" },
            "depth": depth,
        }))
    }

    pub async fn session_read_json(
        &self,
        device_id: Option<String>,
        session_id: String,
        limit: usize,
    ) -> Result<Value, String> {
        if !self.is_local_device(device_id.as_deref()) {
            let target = device_id.as_deref().unwrap_or_default();
            return self
                .call_remote_rpc(
                    target,
                    "control_plane.session_read",
                    json!({ "session_id": session_id, "limit": limit }),
                    REMOTE_RPC_TIMEOUT,
                )
                .await;
        }
        let (running, approvals, questions, snapshot_items) = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let (running, approvals, questions) = guard.session_live_status(&session_id);
            let items = guard.recent_session_messages(&session_id, limit.clamp(1, 100));
            (running, approvals, questions, items)
        };
        Ok(json!({
            "device_id": self.relay.status().device_id.unwrap_or_else(|| "local".to_string()),
            "session_id": session_id,
            "running": running,
            "pending_approvals": approvals,
            "pending_questions": questions,
            "messages": snapshot_items,
        }))
    }

    pub async fn session_wait_json(
        &self,
        device_id: Option<String>,
        session_id: String,
        timeout_secs: u64,
    ) -> Result<Value, String> {
        let clamped = timeout_secs.clamp(1, 300);
        if !self.is_local_device(device_id.as_deref()) {
            let target = device_id.as_deref().unwrap_or_default();
            return self
                .call_remote_rpc(
                    target,
                    "control_plane.session_wait",
                    json!({ "session_id": session_id, "timeout_secs": clamped }),
                    Duration::from_secs(clamped + 10),
                )
                .await;
        }

        // Subscribe before inspecting live state so we never miss a transition
        // between the snapshot check and entering the event loop.
        let mut rx = self.events.subscribe();

        // Check immediately if target session is already paused awaiting human approval/question,
        // or already idle after completing a fast turn before `session_wait` was called.
        {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let (running, approvals, questions) = guard.session_live_status(&session_id);
            if !approvals.is_empty() {
                return Ok(json!({
                    "session_id": session_id,
                    "status": "needs_input",
                    "reason": "approval_required",
                    "pending_approvals": approvals,
                }));
            }
            if !questions.is_empty() {
                return Ok(json!({
                    "session_id": session_id,
                    "status": "needs_input",
                    "reason": "question_required",
                    "pending_questions": questions,
                }));
            }
            if !running {
                let recent = guard.recent_session_messages(&session_id, 4);
                if let Some(last) = recent.last()
                    && last.get("role").and_then(Value::as_str) == Some("assistant")
                {
                    return Ok(json!({
                        "session_id": session_id,
                        "status": "completed",
                        "reply": last.get("text").and_then(Value::as_str).unwrap_or(""),
                    }));
                }
            }
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(clamped);
        let mut reply_text = String::new();
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(json!({
                    "session_id": session_id,
                    "status": "waiting",
                    "timed_out": true,
                    "partial_reply": reply_text,
                }));
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(Event::TextDone {
                    session_id: sid,
                    full_text,
                    ..
                })) if sid == session_id => {
                    if !reply_text.is_empty() {
                        reply_text.push('\n');
                    }
                    reply_text.push_str(&full_text);
                }
                // Security red line: NEVER auto-approve! Surface `needs_input` immediately
                // so the human approves on their own online Desktop/Mobile/TUI device.
                Ok(Ok(Event::ApprovalRequested {
                    session_id: sid,
                    request_id,
                    tool,
                    detail,
                    ..
                })) if sid == session_id => {
                    return Ok(json!({
                        "session_id": session_id,
                        "status": "needs_input",
                        "reason": "approval_required",
                        "request_id": request_id,
                        "tool": tool,
                        "detail": detail,
                    }));
                }
                Ok(Ok(Event::QuestionRequested {
                    session_id: sid,
                    request_id,
                    questions,
                })) if sid == session_id => {
                    return Ok(json!({
                        "session_id": session_id,
                        "status": "needs_input",
                        "reason": "question_required",
                        "request_id": request_id,
                        "questions": questions,
                    }));
                }
                Ok(Ok(Event::TurnComplete {
                    session_id: sid,
                    duration_ms,
                    ..
                })) if sid == session_id => {
                    return Ok(json!({
                        "session_id": session_id,
                        "status": "completed",
                        "duration_ms": duration_ms,
                        "reply": reply_text,
                    }));
                }
                Ok(Ok(Event::TurnAborted { session_id: sid, .. })) if sid == session_id => {
                    return Ok(json!({
                        "session_id": session_id,
                        "status": "cancelled",
                    }));
                }
                Ok(Ok(Event::Error {
                    session_id: Some(sid),
                    error,
                    ..
                })) if sid == session_id => {
                    return Ok(json!({
                        "session_id": session_id,
                        "status": "failed",
                        "error": format!("{error:?}"),
                    }));
                }
                Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err("daemon event stream closed".to_string());
                }
                Err(_) => {
                    return Ok(json!({
                        "session_id": session_id,
                        "status": "waiting",
                        "timed_out": true,
                        "partial_reply": reply_text,
                    }));
                }
            }
        }
    }

    pub async fn session_stop_json(
        &self,
        device_id: Option<String>,
        session_id: String,
    ) -> Result<Value, String> {
        if !self.is_local_device(device_id.as_deref()) {
            let target = device_id.as_deref().unwrap_or_default();
            return self
                .call_remote_rpc(
                    target,
                    "control_plane.session_stop",
                    json!({ "session_id": session_id }),
                    REMOTE_RPC_TIMEOUT,
                )
                .await;
        }
        self.agent_ops
            .send(Op::Interrupt {
                session_id: session_id.clone(),
            })
            .await
            .map_err(|error| error.to_string())?;
        Ok(json!({
            "stopped": true,
            "session_id": session_id,
        }))
    }
}

impl ControlPlaneProvider for ControlPlaneService {
    fn devices_list(&self) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.devices_list_json().await })
    }

    fn workspaces_list(&self, device_id: Option<String>) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.workspaces_list_json(device_id).await })
    }

    fn sessions_list(&self, device_id: Option<String>) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.sessions_list_json(device_id).await })
    }

    fn session_create(
        &self,
        device_id: Option<String>,
        cwd: String,
        bot_id: Option<String>,
        global: bool,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.session_create_json(device_id, cwd, bot_id, global).await })
    }

    fn session_send(
        &self,
        device_id: Option<String>,
        session_id: String,
        content: String,
        delivery: String,
        depth: u32,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            self.session_send_json(device_id, session_id, content, delivery, depth)
                .await
        })
    }

    fn session_read(
        &self,
        device_id: Option<String>,
        session_id: String,
        limit: usize,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.session_read_json(device_id, session_id, limit).await })
    }

    fn session_wait(
        &self,
        device_id: Option<String>,
        session_id: String,
        timeout_secs: u64,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.session_wait_json(device_id, session_id, timeout_secs).await })
    }

    fn session_stop(
        &self,
        device_id: Option<String>,
        session_id: String,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.session_stop_json(device_id, session_id).await })
    }
}
