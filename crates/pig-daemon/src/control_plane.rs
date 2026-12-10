use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pig_core::bots::{normalize_bot_profile, validate_bot_id};
use pig_core::control_plane::{BoxFuture, ControlPlaneProvider};
use pig_core::store::Store;
use pig_protocol::{
    Assignment, AssignmentKind, AssignmentStatus, BotCapabilities, BotProfile, ControlPlaneLimits,
    DaemonMessage, Event, ExecMode, MessageDelivery, Op, TeamChannel, TeamWorkspaceBinding,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::client::{DaemonClient, RemoteConnectConfig};
use crate::relay::{RelayManager, default_device_name, load_saved_relay_credentials};
use crate::remote_devices::{RemoteDeviceManager, RemoteDeviceStatus};
use crate::server::SharedState;
use crate::team::TeamManager;

const SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(15);
const BOT_MUTATION_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_RPC_TIMEOUT: Duration = Duration::from_secs(60);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn derive_bot_id(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            slug.push(lower);
            last_dash = false;
        } else if matches!(ch, '-' | '_' | ' ') && !slug.is_empty() && !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.len() >= 2 && slug.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
        slug
    } else {
        format!("bot-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
    }
}

#[derive(Clone)]
pub struct ControlPlaneService {
    data_dir: PathBuf,
    cwd: PathBuf,
    agent_ops: async_channel::Sender<Op>,
    relay: RelayManager,
    remote_devices: RemoteDeviceManager,
    team: TeamManager,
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
        remote_devices: RemoteDeviceManager,
        team: TeamManager,
        state: Arc<Mutex<SharedState>>,
    ) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            data_dir,
            cwd,
            agent_ops,
            relay,
            remote_devices,
            team,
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

    fn resolve_exec_remote_device(&self, device_id: Option<&str>) -> Option<String> {
        let raw = device_id.map(str::trim).filter(|s| !s.is_empty())?;
        self.remote_devices.get(raw).map(|dev| dev.id)
    }

    fn is_local_daemon_managed(&self, device_id: Option<&str>) -> bool {
        self.is_local_device(device_id) || self.resolve_exec_remote_device(device_id).is_some()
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
            "transport": "local",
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
                    "transport": "relay",
                    "online": dev.online,
                    "os": dev.os,
                    "arch": dev.arch,
                    "workspaces": dev.workspaces,
                    "last_seen_ms": dev.last_seen_ms,
                }));
            }
        }
        for rdev in self.remote_devices.list() {
            devices.push(json!({
                "device_id": rdev.id,
                "remote_device_id": rdev.id,
                "name": rdev.name,
                "local": false,
                "transport": rdev.kind_label(),
                "status": rdev.status,
                "online": rdev.status == RemoteDeviceStatus::Connected,
                "host": rdev.host,
                "username": rdev.username,
                "distro": rdev.distro,
                "container": rdev.container,
                "default_path": rdev.default_path,
                "os": rdev.remote_os,
                "arch": rdev.remote_arch,
                "sandbox_backend": rdev.sandbox_backend,
                "supports_sandbox": rdev.supports_sandbox,
                "last_connected_ms": rdev.last_connected_ms,
            }));
        }
        Ok(json!({ "devices": devices }))
    }

    pub async fn workspaces_list_json(&self, device_id: Option<String>) -> Result<Value, String> {
        let exec_remote = self.resolve_exec_remote_device(device_id.as_deref());
        if !self.is_local_device(device_id.as_deref()) && exec_remote.is_none() {
            let target = device_id.as_deref().unwrap_or_default();
            return self
                .call_remote_rpc(target, "control_plane.workspaces", json!({}), REMOTE_RPC_TIMEOUT)
                .await;
        }
        let data_dir = self.data_dir.clone();
        let default_cwd = self.cwd.clone();
        let filter_remote = exec_remote.clone();
        let list = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, String> {
            let store = Store::open(&data_dir)?;
            let mut out: Vec<Value> = store
                .workspaces()
                .into_iter()
                .filter(|w| !w.hidden)
                .filter(|w| {
                    filter_remote
                        .as_deref()
                        .is_none_or(|rid| w.remote_device_id.as_deref() == Some(rid))
                })
                .map(|w| {
                    json!({
                        "path": w.path.display().to_string(),
                        "alias": w.alias,
                        "added_at": w.added_at,
                        "remote_device_id": w.remote_device_id,
                    })
                })
                .collect();
            if filter_remote.is_none() {
                let default_str = default_cwd.display().to_string();
                if !default_str.is_empty()
                    && !out.iter().any(|item| {
                        item["path"].as_str() == Some(default_str.as_str())
                            && item["remote_device_id"].is_null()
                    })
                {
                    out.push(json!({
                        "path": default_str,
                        "alias": Value::Null,
                        "added_at": 0,
                        "remote_device_id": Value::Null,
                    }));
                }
            }
            Ok(out)
        })
        .await
        .map_err(|error| error.to_string())??;
        let reported_device_id = exec_remote
            .or_else(|| self.relay.status().device_id)
            .unwrap_or_else(|| "local".to_string());
        Ok(json!({
            "device_id": reported_device_id,
            "workspaces": list,
        }))
    }

    pub async fn sessions_list_json(&self, device_id: Option<String>) -> Result<Value, String> {
        let exec_remote = self.resolve_exec_remote_device(device_id.as_deref());
        if !self.is_local_device(device_id.as_deref()) && exec_remote.is_none() {
            let target = device_id.as_deref().unwrap_or_default();
            return self
                .call_remote_rpc(target, "control_plane.sessions", json!({}), REMOTE_RPC_TIMEOUT)
                .await;
        }
        let data_dir = self.data_dir.clone();
        let state = self.state.clone();
        let filter_remote = exec_remote.clone();
        let list = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, String> {
            let store = Store::open(&data_dir)?;
            let sessions = store.sorted_sessions();
            let guard = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let items = sessions
                .into_iter()
                .filter(|s| !s.archived)
                .filter(|s| {
                    filter_remote
                        .as_deref()
                        .is_none_or(|rid| s.remote_device_id.as_deref() == Some(rid))
                })
                .map(|s| {
                    let (running, approvals, questions) = guard.session_live_status(&s.id);
                    json!({
                        "session_id": s.id,
                        "title": s.title,
                        "cwd": s.cwd.display().to_string(),
                        "bot_id": s.bot_id,
                        "global": s.global,
                        "remote_device_id": s.remote_device_id,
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
        let reported_device_id = exec_remote
            .or_else(|| self.relay.status().device_id)
            .unwrap_or_else(|| "local".to_string());
        Ok(json!({
            "device_id": reported_device_id,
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
        let exec_remote = self.resolve_exec_remote_device(device_id.as_deref());
        if !self.is_local_device(device_id.as_deref()) && exec_remote.is_none() {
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
                remote_device_id: exec_remote.clone(),
                worktree: false,
                channel_id: None,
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
                    remote_device_id,
                    ..
                })) => {
                    let reported_device_id = remote_device_id
                        .clone()
                        .or_else(|| self.relay.status().device_id)
                        .unwrap_or_else(|| "local".to_string());
                    return Ok(json!({
                        "device_id": reported_device_id,
                        "session_id": session_id,
                        "cwd": cwd.display().to_string(),
                        "bot_id": bot_id,
                        "global": global,
                        "remote_device_id": remote_device_id,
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

        if !self.is_local_daemon_managed(device_id.as_deref()) {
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
        if !self.is_local_daemon_managed(device_id.as_deref()) {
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
        if !self.is_local_daemon_managed(device_id.as_deref()) {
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
        if !self.is_local_daemon_managed(device_id.as_deref()) {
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

    pub async fn bots_list_json(&self) -> Result<Value, String> {
        let data_dir = self.data_dir.clone();
        let bots = tokio::task::spawn_blocking(move || -> Result<Vec<BotProfile>, String> {
            let store = Store::open(&data_dir)?;
            Ok(store.list_bots())
        })
        .await
        .map_err(|error| error.to_string())??;
        Ok(json!({ "bots": bots }))
    }

    pub async fn bot_upsert_json(&self, input: Value) -> Result<Value, String> {
        let obj = input
            .as_object()
            .ok_or_else(|| "bot_upsert payload must be a JSON object".to_string())?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing non-empty `name`".to_string())?
            .to_string();
        let bot_id = match obj
            .get("bot_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => validate_bot_id(raw)?,
            None => derive_bot_id(&name),
        };

        let data_dir = self.data_dir.clone();
        let lookup_id = bot_id.clone();
        let existing = tokio::task::spawn_blocking(move || -> Result<Option<BotProfile>, String> {
            let store = Store::open(&data_dir)?;
            Ok(store.get_bot(&lookup_id))
        })
        .await
        .map_err(|error| error.to_string())??;

        let mut bot = existing.unwrap_or_else(|| BotProfile {
            bot_id: bot_id.clone(),
            name: name.clone(),
            avatar: None,
            description: String::new(),
            system_prompt: String::new(),
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            allowed_folders: Vec::new(),
            capabilities: BotCapabilities::coding(),
            builtin: false,
            created_at_ms: 0,
            updated_at_ms: 0,
        });
        bot.bot_id = bot_id.clone();
        bot.name = name;
        bot.updated_at_ms = 0;

        if let Some(description) = obj.get("description").and_then(Value::as_str) {
            bot.description = description.to_string();
        }
        if let Some(system_prompt) = obj.get("system_prompt").and_then(Value::as_str) {
            bot.system_prompt = system_prompt.to_string();
        }
        if let Some(val) = obj.get("avatar") {
            bot.avatar = val.as_str().map(str::to_string);
        }
        if let Some(val) = obj.get("provider_id") {
            bot.provider_id = val.as_str().map(str::to_string);
        }
        if let Some(val) = obj.get("model_id") {
            bot.model_id = val.as_str().map(str::to_string);
        }
        if let Some(val) = obj.get("reasoning_level") {
            bot.reasoning_level = val.as_str().map(str::to_string);
        }
        if let Some(arr) = obj.get("allowed_folders").and_then(Value::as_array) {
            bot.allowed_folders = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
        }
        if let Some(flag) = obj.get("control_plane").and_then(Value::as_bool) {
            bot.capabilities.control_plane = flag;
        }
        if let Some(flag) = obj.get("mcp").and_then(Value::as_bool) {
            bot.capabilities.mcp = flag;
        }
        if let Some(flag) = obj.get("skills").and_then(Value::as_bool) {
            bot.capabilities.skills = flag;
        }
        if let Some(flag) = obj.get("network").and_then(Value::as_bool) {
            bot.capabilities.network = flag;
        }
        if let Some(flag) = obj.get("browser").and_then(Value::as_bool) {
            bot.capabilities.browser = flag;
        }
        if let Some(flag) = obj.get("subagents").and_then(Value::as_bool) {
            bot.capabilities.subagents = flag;
        }

        let normalized = normalize_bot_profile(bot)?;
        let expected_id = normalized.bot_id.clone();

        let mut rx = self.events.subscribe();
        self.agent_ops
            .send(Op::UpsertBot { bot: normalized })
            .await
            .map_err(|error| error.to_string())?;

        let deadline = tokio::time::Instant::now() + BOT_MUTATION_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!("timed out saving bot `{expected_id}`"));
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(Event::BotUpdated { bot })) if bot.bot_id == expected_id => {
                    return Ok(json!({ "bot": bot }));
                }
                Ok(Ok(Event::Error {
                    session_id: None,
                    error,
                    ..
                })) => return Err(format!("{error:?}")),
                Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err("daemon event stream closed".to_string());
                }
                Err(_) => return Err(format!("timed out saving bot `{expected_id}`")),
            }
        }
    }

    pub async fn bot_delete_json(&self, bot_id: String) -> Result<Value, String> {
        let target_id = bot_id.trim().to_string();
        if target_id.is_empty() {
            return Err("missing `bot_id`".to_string());
        }
        let data_dir = self.data_dir.clone();
        let lookup_id = target_id.clone();
        let existing = tokio::task::spawn_blocking(move || -> Result<Option<BotProfile>, String> {
            let store = Store::open(&data_dir)?;
            Ok(store.get_bot(&lookup_id))
        })
        .await
        .map_err(|error| error.to_string())??;

        let Some(existing) = existing else {
            return Err(format!("bot `{target_id}` not found"));
        };
        if existing.builtin {
            return Err(format!("cannot delete built-in bot `{target_id}`"));
        }

        let mut rx = self.events.subscribe();
        self.agent_ops
            .send(Op::DeleteBot {
                bot_id: target_id.clone(),
            })
            .await
            .map_err(|error| error.to_string())?;

        let deadline = tokio::time::Instant::now() + BOT_MUTATION_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!("timed out deleting bot `{target_id}`"));
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(Event::BotDeleted { bot_id })) if bot_id == target_id => {
                    return Ok(json!({
                        "deleted": true,
                        "bot_id": target_id,
                    }));
                }
                Ok(Ok(Event::Error {
                    session_id: None,
                    error,
                    ..
                })) => return Err(format!("{error:?}")),
                Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err("daemon event stream closed".to_string());
                }
                Err(_) => return Err(format!("timed out deleting bot `{target_id}`")),
            }
        }
    }

    pub async fn channels_list_json(&self) -> Result<Value, String> {
        let channels = self.team.list_channels().await?;
        Ok(json!({ "channels": channels }))
    }

    pub async fn channel_upsert_json(&self, input: Value) -> Result<Value, String> {
        let obj = input
            .as_object()
            .ok_or_else(|| "channel_upsert payload must be a JSON object".to_string())?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing non-empty `name`".to_string())?
            .to_string();
        let member_bot_ids: Vec<String> = obj
            .get("member_bot_ids")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing `member_bot_ids` array".to_string())?
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if member_bot_ids.is_empty() {
            return Err("`member_bot_ids` must contain at least one bot_id".to_string());
        }
        let channel_id = obj
            .get("channel_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let data_dir = self.data_dir.clone();
        let lookup_cid = channel_id.clone();
        let check_members = member_bot_ids.clone();
        let existing =
            tokio::task::spawn_blocking(move || -> Result<Option<TeamChannel>, String> {
                let store = Store::open(&data_dir)?;
                let bots = store.list_bots();
                let missing: Vec<&String> = check_members
                    .iter()
                    .filter(|id| !bots.iter().any(|b| &b.bot_id == *id))
                    .collect();
                if !missing.is_empty() {
                    let valid: Vec<&str> = bots.iter().map(|b| b.bot_id.as_str()).collect();
                    return Err(format!(
                        "unknown member_bot_ids: {:?}; available bots: {:?}",
                        missing, valid
                    ));
                }
                Ok(lookup_cid.and_then(|cid| store.get_team_channel(&cid)))
            })
            .await
            .map_err(|error| error.to_string())??;

        let mut channel = existing.unwrap_or_else(|| TeamChannel {
            channel_id: channel_id.clone().unwrap_or_default(),
            name: name.clone(),
            description: String::new(),
            member_bot_ids: member_bot_ids.clone(),
            lead_bot_id: None,
            workspaces: Vec::new(),
            shared_memory_scope: String::new(),
            max_mention_hops: 0,
            max_turns_per_trigger: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        });
        channel.name = name;
        channel.member_bot_ids = member_bot_ids;
        if let Some(lead) = obj.get("lead_bot_id") {
            channel.lead_bot_id = lead
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if let Some(description) = obj.get("description").and_then(Value::as_str) {
            channel.description = description.trim().to_string();
        }
        if let Some(ws_arr) = obj.get("workspaces").and_then(Value::as_array) {
            let mut parsed = Vec::with_capacity(ws_arr.len());
            for item in ws_arr {
                let binding: TeamWorkspaceBinding = serde_json::from_value(item.clone())
                    .map_err(|error| format!("invalid workspace binding: {error}"))?;
                if !binding.cwd.trim().is_empty() {
                    parsed.push(binding);
                }
            }
            channel.workspaces = parsed;
        }

        let saved = self.team.upsert_channel(channel).await?;
        Ok(json!({ "channel": saved }))
    }

    pub async fn channel_delete_json(&self, channel_id: String) -> Result<Value, String> {
        let deleted = self.team.delete_channel(channel_id.clone()).await?;
        Ok(json!({
            "deleted": deleted,
            "channel_id": channel_id,
        }))
    }

    pub async fn channel_messages_json(
        &self,
        channel_id: String,
        limit: usize,
    ) -> Result<Value, String> {
        let messages = self
            .team
            .list_messages(channel_id.clone(), limit.clamp(1, 200))
            .await?;
        Ok(json!({
            "channel_id": channel_id,
            "messages": messages,
        }))
    }

    pub async fn channel_send_json(
        &self,
        channel_id: String,
        content: String,
    ) -> Result<Value, String> {
        let outcome = self.team.send_human_message(channel_id, content).await?;
        serde_json::to_value(outcome).map_err(|error| error.to_string())
    }

    pub async fn channel_tasks_json(&self, channel_id: String) -> Result<Value, String> {
        let tasks = self.team.list_tasks(channel_id.clone()).await?;
        Ok(json!({
            "channel_id": channel_id,
            "tasks": tasks,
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

    fn bots_list(&self) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.bots_list_json().await })
    }

    fn bot_upsert(&self, input: Value) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.bot_upsert_json(input).await })
    }

    fn bot_delete(&self, bot_id: String) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.bot_delete_json(bot_id).await })
    }

    fn channels_list(&self) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.channels_list_json().await })
    }

    fn channel_upsert(&self, input: Value) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.channel_upsert_json(input).await })
    }

    fn channel_delete(&self, channel_id: String) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.channel_delete_json(channel_id).await })
    }

    fn channel_messages(
        &self,
        channel_id: String,
        limit: usize,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.channel_messages_json(channel_id, limit).await })
    }

    fn channel_send(
        &self,
        channel_id: String,
        content: String,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.channel_send_json(channel_id, content).await })
    }

    fn channel_tasks(&self, channel_id: String) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.channel_tasks_json(channel_id).await })
    }

    fn on_task_tool_mutation(
        &self,
        mutation: pig_core::control_plane::TaskToolMutation,
    ) -> BoxFuture<'_, Result<Option<Value>, String>> {
        Box::pin(async move { self.team.handle_task_tool_mutation(mutation).await })
    }
}
