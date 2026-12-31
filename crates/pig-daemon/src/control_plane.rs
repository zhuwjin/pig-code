use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pig_core::bots::{is_path_allowed_for_bot, normalize_bot_profile, validate_bot_id};
use pig_core::control_plane::{
    BoxFuture, ControlPlaneProvider, ControlPlaneQuestionEscalateParams,
    ControlPlaneQuestionReplyParams, ControlPlaneSessionCreateParams,
    ControlPlaneSessionSendParams,
};
use pig_core::store::Store;
use pig_protocol::{
    Assignment, AssignmentKind, AssignmentStatus, BotCapabilities, BotProfile, ControlPlaneLimits,
    DaemonMessage, DispatchProvenance, Event, ExecMode, MessageDelivery, NotificationOutput,
    NotificationSeverity, NotificationSource, NotificationStatus, Op, QuestionItem,
    SessionNotification, TeamChannel, TeamWorkspaceBinding,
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
const DISPATCH_WATCH_TIMEOUT: Duration = Duration::from_secs(60 * 60);
const DISPATCH_QUESTION_ESCALATE_TIMEOUT: Duration = Duration::from_secs(90);

fn format_dispatched_questions_body(
    target_session_id: &str,
    request_id: &str,
    questions: &[QuestionItem],
    branch: Option<&str>,
) -> String {
    let mut lines = Vec::new();
    if let Some(branch_name) = branch {
        lines.push(format!("Worktree branch: {branch_name}"));
    }
    lines.push(format!(
        "Dispatched session `{target_session_id}` paused on AskUserQuestion (`request_id`: `{request_id}`):"
    ));
    for (idx, item) in questions.iter().enumerate() {
        let header = match item.header.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(h) => format!("Q{} [{h}]", idx + 1),
            None => format!("Q{}", idx + 1),
        };
        let multi = if item.multi_select { " (multi-select)" } else { "" };
        lines.push(format!("{header}{multi}: {}", item.question.trim()));
        for opt in &item.options {
            match opt
                .description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(desc) => lines.push(format!("  - {}: {desc}", opt.label.trim())),
                None => lines.push(format!("  - {}", opt.label.trim())),
            }
        }
    }
    lines.push(format!(
        "If you know the answer from your context or memory, call `ControlPlaneQuestionReply(session_id=\"{target_session_id}\", request_id=\"{request_id}\", answers=[...])` so the session continues immediately. If human judgment is needed or you are unsure, call `ControlPlaneQuestionEscalate(session_id=\"{target_session_id}\", request_id=\"{request_id}\", reason=\"...\")` so it surfaces in Needs You."
    ));
    lines.join("\n")
}

fn summarize_reply_preview(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn summarize_prompt_title(prompt: &str) -> String {
    let first = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Dispatched session");
    summarize_reply_preview(first, 96)
}

fn inspect_session_diff_stats(
    data_dir: &Path,
    cwd: &Path,
) -> (Option<u32>, Option<u32>, Option<u32>, Option<String>, Option<PathBuf>) {
    if cwd.as_os_str().is_empty() || !cwd.is_dir() {
        return (None, None, None, None, None);
    }
    if let Ok(store) = Store::open(data_dir)
        && let Some(wt) = store.find_worktree_for_path(cwd)
    {
        let status = pig_core::worktree::inspect_worktree(&wt);
        let changed = status.diff_files.len() as u32;
        let additions: u32 = status.diff_files.iter().map(|f| f.additions).sum();
        let deletions: u32 = status.diff_files.iter().map(|f| f.deletions).sum();
        return (
            Some(additions),
            Some(deletions),
            Some(changed),
            Some(wt.branch),
            Some(wt.repo_root),
        );
    }
    let mut additions = 0u32;
    let mut deletions = 0u32;
    let mut files = std::collections::HashSet::new();
    if let Some((unstaged, staged)) = pig_core::git::git_status(cwd) {
        for item in unstaged.iter().chain(staged.iter()) {
            additions = additions.saturating_add(item.additions);
            deletions = deletions.saturating_add(item.deletions);
            files.insert(item.path.clone());
        }
    }
    let repo_root = pig_core::worktree::resolve_repo_root(cwd).ok();
    let (branch, _) = pig_core::git::git_info(cwd);
    (
        Some(additions),
        Some(deletions),
        Some(files.len() as u32),
        branch,
        repo_root,
    )
}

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
        agent_ops: async_channel::Sender<Op>,
        relay: RelayManager,
        remote_devices: RemoteDeviceManager,
        team: TeamManager,
        state: Arc<Mutex<SharedState>>,
    ) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            data_dir,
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

    pub fn subscribe_events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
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

    async fn check_allowed_folders(
        &self,
        caller_bot_id: Option<&str>,
        target_path: &Path,
    ) -> Result<(), String> {
        let Some(bot_id) = caller_bot_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        if target_path.as_os_str().is_empty() {
            return Ok(());
        }
        let data_dir = self.data_dir.clone();
        let bot_id = bot_id.to_string();
        let target = target_path.to_path_buf();
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let store = Store::open(&data_dir)?;
            let Some(bot) = store.get_bot(&bot_id) else {
                return Ok(());
            };
            if is_path_allowed_for_bot(&bot, &target) {
                return Ok(());
            }
            Err(format!(
                "Bot `{}` is restricted by allowed_folders ({}) and cannot dispatch work in `{}`.",
                bot.bot_id,
                bot.allowed_folders.join(", "),
                target.display()
            ))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub fn mark_human_takeover(&self, session_id: &str) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mark_human_takeover(session_id)
    }

    pub async fn worktrees_list_json(&self, repo_root: Option<String>) -> Result<Value, String> {
        let data_dir = self.data_dir.clone();
        let state = self.state.clone();
        let worktrees = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, String> {
            let store = Store::open(&data_dir)?;
            let filter_root = repo_root
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|raw| {
                    let path = PathBuf::from(raw);
                    pig_core::worktree::resolve_repo_root(&path)
                        .unwrap_or_else(|_| pig_utils::paths::normalize_workspace_path(&path))
                });
            let list = store.list_worktrees(filter_root.as_deref());
            let guard = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut out = Vec::with_capacity(list.len());
            for wt in list {
                let status = pig_core::worktree::inspect_worktree(&wt);
                let additions: u32 = status.diff_files.iter().map(|f| f.additions).sum();
                let deletions: u32 = status.diff_files.iter().map(|f| f.deletions).sum();
                let (running, approvals, questions) = wt
                    .session_id
                    .as_deref()
                    .map(|sid| guard.session_live_status(sid))
                    .unwrap_or_default();
                out.push(json!({
                    "id": wt.id,
                    "repo_root": wt.repo_root.display().to_string(),
                    "repo_name": wt.repo_name,
                    "worktree_path": wt.worktree_path.display().to_string(),
                    "branch": wt.branch,
                    "base_branch": wt.base_branch,
                    "created_at_ms": wt.created_at_ms,
                    "session_id": wt.session_id,
                    "bot_id": wt.bot_id,
                    "exists": status.exists,
                    "running": running,
                    "pending_approvals": approvals.len(),
                    "pending_questions": questions.len(),
                    "commits_ahead": status.commits_ahead,
                    "dirty_files": status.dirty_files,
                    "changed_files": status.diff_files.len(),
                    "additions": additions,
                    "deletions": deletions,
                }));
            }
            Ok(out)
        })
        .await
        .map_err(|error| error.to_string())??;
        Ok(json!({ "worktrees": worktrees }))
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
        let filter_remote = exec_remote.clone();
        let list = tokio::task::spawn_blocking(move || -> Result<Vec<Value>, String> {
            let store = Store::open(&data_dir)?;
            let dedupe_key = |path: &Path, remote: Option<&str>| -> (String, String) {
                let normalized = pig_utils::paths::normalize_workspace_path_for(path, remote);
                let mut key = normalized.display().to_string();
                if remote.is_none() && cfg!(windows) {
                    key = key.to_ascii_lowercase();
                }
                (remote.unwrap_or("").to_string(), key)
            };
            let mut hidden_keys = std::collections::HashSet::new();
            let mut seen_keys = std::collections::HashSet::new();
            let mut out: Vec<Value> = Vec::new();
            for w in store.workspaces() {
                let key = dedupe_key(&w.path, w.remote_device_id.as_deref());
                if w.hidden {
                    hidden_keys.insert(key);
                    continue;
                }
                if !filter_remote
                    .as_deref()
                    .is_none_or(|rid| w.remote_device_id.as_deref() == Some(rid))
                {
                    continue;
                }
                if seen_keys.insert(key) {
                    out.push(json!({
                        "path": w.path.display().to_string(),
                        "alias": w.alias,
                        "added_at": w.added_at,
                        "remote_device_id": w.remote_device_id,
                    }));
                }
            }
            for session in store.sorted_sessions() {
                if session.global || session.bot_id.is_some() || session.cwd.as_os_str().is_empty()
                {
                    continue;
                }
                if !filter_remote
                    .as_deref()
                    .is_none_or(|rid| session.remote_device_id.as_deref() == Some(rid))
                {
                    continue;
                }
                let effective = session
                    .worktree_repo_root
                    .as_deref()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(&session.cwd);
                let normalized = pig_utils::paths::normalize_workspace_path_for(
                    effective,
                    session.remote_device_id.as_deref(),
                );
                let key = dedupe_key(&normalized, session.remote_device_id.as_deref());
                if hidden_keys.contains(&key) || !seen_keys.insert(key) {
                    continue;
                }
                out.push(json!({
                    "path": normalized.display().to_string(),
                    "alias": Value::Null,
                    "added_at": session.created_at,
                    "remote_device_id": session.remote_device_id,
                }));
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
                    let dispatch_state = guard.dispatch_session_state(&s.id);
                    json!({
                        "session_id": s.id,
                        "title": s.title,
                        "cwd": s.cwd.display().to_string(),
                        "bot_id": s.bot_id,
                        "global": s.global,
                        "remote_device_id": s.remote_device_id,
                        "updated_at": s.updated_at,
                        "running": running,
                        "waiting_approval": !approvals.is_empty(),
                        "waiting_question": !questions.is_empty(),
                        "pending_approvals": approvals.len(),
                        "pending_questions": questions.len(),
                        "dispatch_state": dispatch_state,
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
        params: ControlPlaneSessionCreateParams,
    ) -> Result<Value, String> {
        let ControlPlaneSessionCreateParams {
            device_id,
            cwd,
            bot_id,
            global,
            worktree,
            branch_name,
            base_branch,
            caller_session_id: _,
            caller_bot_id,
        } = params;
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
                        "worktree": worktree,
                        "branch_name": branch_name,
                        "base_branch": base_branch,
                    }),
                    REMOTE_RPC_TIMEOUT,
                )
                .await;
        }
        let effective_global = global || cwd.trim().is_empty();
        let initial_cwd = if effective_global {
            PathBuf::new()
        } else {
            PathBuf::from(&cwd)
        };
        if !effective_global && exec_remote.is_none() {
            self.check_allowed_folders(caller_bot_id.as_deref(), &initial_cwd)
                .await?;
        }

        let mut precreated_worktree: Option<pig_protocol::ManagedWorktree> = None;
        let resolved_cwd = if worktree && !effective_global && exec_remote.is_none() {
            let data_dir = self.data_dir.clone();
            let repo_cwd = initial_cwd.clone();
            let hint = branch_name.clone();
            let base = base_branch.clone();
            let target_bot = bot_id.clone();
            let wt = tokio::task::spawn_blocking(move || -> Result<pig_protocol::ManagedWorktree, String> {
                let wt = pig_core::worktree::create_worktree(
                    &data_dir,
                    &repo_cwd,
                    hint.as_deref(),
                    base.as_deref(),
                    None,
                    target_bot.as_deref(),
                )?;
                let store = Store::open(&data_dir)?;
                store.insert_worktree(&wt)?;
                Ok(wt)
            })
            .await
            .map_err(|error| error.to_string())??;
            let wt_path = wt.worktree_path.clone();
            precreated_worktree = Some(wt);
            wt_path
        } else {
            initial_cwd
        };

        let _guard = self.creating_session.lock().await;
        let mut rx = self.events.subscribe();
        // Security red line: Orchestrator ALWAYS starts sessions under Auto sandbox
        // permissions (never FullAccess, never bypassing approvals).
        if let Err(error) = self
            .agent_ops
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
        {
            if let Some(wt) = precreated_worktree {
                let data_dir = self.data_dir.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = pig_core::worktree::discard_worktree(&wt, true);
                    if let Ok(store) = Store::open(&data_dir) {
                        let _ = store.delete_worktree(&wt.id);
                    }
                })
                .await;
            }
            return Err(error.to_string());
        }

        let deadline = tokio::time::Instant::now() + SESSION_CREATE_TIMEOUT;
        let configured = loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break Err("timed out creating orchestrated session".to_string());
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
                    break Ok((session_id, cwd, bot_id, global, remote_device_id));
                }
                Ok(Ok(_)) => continue,
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    break Err("daemon event stream closed".to_string());
                }
                Err(_) => break Err("timed out creating orchestrated session".to_string()),
            }
        };

        let (session_id, cwd, bot_id, global, remote_device_id) = match configured {
            Ok(tuple) => tuple,
            Err(err) => {
                if let Some(wt) = precreated_worktree {
                    let data_dir = self.data_dir.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = pig_core::worktree::discard_worktree(&wt, true);
                        if let Ok(store) = Store::open(&data_dir) {
                            let _ = store.delete_worktree(&wt.id);
                        }
                    })
                    .await;
                }
                return Err(err);
            }
        };

        let linked_worktree = if let Some(mut wt) = precreated_worktree {
            wt.session_id = Some(session_id.clone());
            let data_dir = self.data_dir.clone();
            let wt_copy = wt.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(store) = Store::open(&data_dir) {
                    let _ = store.insert_worktree(&wt_copy);
                }
            })
            .await;
            Some(wt)
        } else if !global && remote_device_id.is_none() && !cwd.as_os_str().is_empty() {
            let data_dir = self.data_dir.clone();
            let cwd_copy = cwd.clone();
            tokio::task::spawn_blocking(move || {
                Store::open(&data_dir)
                    .ok()
                    .and_then(|store| store.find_worktree_for_path(&cwd_copy))
            })
            .await
            .ok()
            .flatten()
        } else {
            None
        };

        let reported_device_id = remote_device_id
            .clone()
            .or_else(|| self.relay.status().device_id)
            .unwrap_or_else(|| "local".to_string());
        Ok(json!({
            "device_id": reported_device_id,
            "session_id": session_id,
            "cwd": cwd.display().to_string(),
            "bot_id": bot_id,
            "global": global,
            "remote_device_id": remote_device_id,
            "worktree_id": linked_worktree.as_ref().map(|w| w.id.clone()),
            "worktree_branch": linked_worktree.as_ref().map(|w| w.branch.clone()),
            "worktree_repo_root": linked_worktree.as_ref().map(|w| w.repo_root.display().to_string()),
        }))
    }

    pub async fn session_send_json(
        &self,
        params: ControlPlaneSessionSendParams,
    ) -> Result<Value, String> {
        let ControlPlaneSessionSendParams {
            device_id,
            session_id,
            content,
            delivery,
            depth,
            notify_on_complete,
            caller_session_id,
            caller_bot_id,
        } = params;
        if depth > self.limits.max_dispatch_depth {
            return Err(format!(
                "Dispatch depth limit exceeded ({depth} > {}). Halted automatically to prevent runaway orchestration.",
                self.limits.max_dispatch_depth
            ));
        }

        let target_meta = if self.is_local_daemon_managed(device_id.as_deref()) {
            let data_dir = self.data_dir.clone();
            let sid = session_id.clone();
            tokio::task::spawn_blocking(move || {
                Store::open(&data_dir)
                    .ok()
                    .and_then(|store| store.get_session(&sid))
            })
            .await
            .ok()
            .flatten()
        } else {
            None
        };
        if let Some(meta) = target_meta.as_ref()
            && !meta.global
            && meta.remote_device_id.is_none()
        {
            let check_root = meta.worktree_repo_root.as_deref().unwrap_or(&meta.cwd);
            self.check_allowed_folders(caller_bot_id.as_deref(), check_root)
                .await?;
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
            source_bot_id: caller_bot_id
                .clone()
                .or_else(|| Some("pig-orchestrator".to_string())),
            target_bot_id: target_meta.as_ref().and_then(|m| m.bot_id.clone()),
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

        let needs_open = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            !guard.is_session_loaded(&session_id)
        };
        if needs_open && target_meta.is_some() {
            let mut open_rx = self.events.subscribe();
            self.agent_ops
                .send(Op::OpenSession {
                    session_id: session_id.clone(),
                })
                .await
                .map_err(|error| error.to_string())?;
            let open_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                let remaining = open_deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match tokio::time::timeout(remaining, open_rx.recv()).await {
                    Ok(Ok(Event::SessionConfigured { session_id: sid, .. }))
                        if sid == session_id =>
                    {
                        break;
                    }
                    Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    _ => break,
                }
            }
        }

        let watch_caller = notify_on_complete
            .then(|| {
                caller_session_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|sid| !sid.is_empty() && *sid != session_id)
                    .map(str::to_string)
            })
            .flatten();
        // Register active dispatch provenance BEFORE Op::SendMessage so any subsequent
        // ApprovalRequested or QuestionRequested event is enriched atomically.
        if let Some(caller_sid) = watch_caller.as_ref() {
            let origin_bot_name = if let Some(bot_id) = caller_bot_id.clone() {
                let data_dir = self.data_dir.clone();
                tokio::task::spawn_blocking(move || {
                    Store::open(&data_dir)
                        .ok()
                        .and_then(|store| store.get_bot(&bot_id))
                        .map(|bot| bot.name)
                })
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            let provenance = DispatchProvenance {
                assignment_id: assignment_id.clone(),
                origin_session_id: caller_sid.clone(),
                origin_bot_id: caller_bot_id.clone(),
                origin_bot_name,
                task_summary: summarize_prompt_title(&content),
            };
            self.state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .register_dispatch(session_id.clone(), provenance);
        }
        // Subscribe BEFORE dispatching Op::SendMessage so fast completions are never missed.
        let watcher_rx = watch_caller.as_ref().map(|_| self.events.subscribe());

        let delivery_mode = if delivery.eq_ignore_ascii_case("steer") {
            MessageDelivery::Steer
        } else {
            MessageDelivery::Queue
        };
        self.agent_ops
            .send(Op::SendMessage {
                session_id: session_id.clone(),
                content: content.clone(),
                files: Vec::new(),
                skills: Vec::new(),
                images: Vec::new(),
                permissions: ExecMode::Auto.permissions(),
                delivery: delivery_mode,
            })
            .await
            .map_err(|error| error.to_string())?;

        if let (Some(caller_sid), Some(rx)) = (watch_caller.clone(), watcher_rx) {
            self.spawn_dispatched_session_watcher(
                rx,
                assignment_id.clone(),
                caller_sid,
                caller_bot_id.clone(),
                session_id.clone(),
                content,
                target_meta.as_ref().map(|m| m.title.clone()).unwrap_or_default(),
                target_meta.as_ref().map(|m| m.cwd.clone()).unwrap_or_default(),
                target_meta.as_ref().and_then(|m| m.worktree_branch.clone()),
                target_meta
                    .as_ref()
                    .and_then(|m| m.worktree_repo_root.clone()),
            );
        }

        Ok(json!({
            "accepted": true,
            "assignment_id": assignment_id,
            "device_id": self.relay.status().device_id.unwrap_or_else(|| "local".to_string()),
            "session_id": session_id,
            "cwd": target_meta.as_ref().map(|m| m.cwd.display().to_string()),
            "worktree_branch": target_meta.as_ref().and_then(|m| m.worktree_branch.clone()),
            "worktree_repo_root": target_meta.as_ref().and_then(|m| m.worktree_repo_root.as_ref().map(|p| p.display().to_string())),
            "delivery": if matches!(delivery_mode, MessageDelivery::Steer) { "steer" } else { "queue" },
            "depth": depth,
            "notify_on_complete": watch_caller.is_some(),
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_dispatched_session_watcher(
        &self,
        mut rx: broadcast::Receiver<Event>,
        assignment_id: String,
        caller_session_id: String,
        caller_bot_id: Option<String>,
        target_session_id: String,
        prompt: String,
        target_title: String,
        target_cwd: PathBuf,
        initial_branch: Option<String>,
        initial_repo_root: Option<PathBuf>,
    ) {
        let data_dir = self.data_dir.clone();
        let agent_ops = self.agent_ops.clone();
        let state = self.state.clone();
        let events_tx = self.events.clone();
        let started_at = Instant::now();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + DISPATCH_WATCH_TIMEOUT;
            let mut reply_text = String::new();
            let (status, severity, duration_ms, error_detail) = loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break (
                        NotificationStatus::TimedOut,
                        NotificationSeverity::Warning,
                        started_at.elapsed().as_millis() as u64,
                        Some("Dispatched session exceeded the background watch window.".to_string()),
                    );
                }
                match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Ok(Event::QuestionRequested {
                        session_id: sid,
                        request_id,
                        questions,
                    })) if sid == target_session_id => {
                        let should_route = state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .should_route_question_to_dispatcher(&target_session_id);
                        if should_route {
                            let notification_id = format!(
                                "dispatched-question:{caller_session_id}:{target_session_id}:{request_id}"
                            );
                            let summary_q = questions
                                .first()
                                .map(|q| summarize_prompt_title(&q.question))
                                .unwrap_or_else(|| "Dispatched session needs a decision".to_string());
                            let body = format_dispatched_questions_body(
                                &target_session_id,
                                &request_id,
                                &questions,
                                initial_branch.as_deref(),
                            );
                            let notification = SessionNotification {
                                id: notification_id.clone(),
                                source: NotificationSource::DispatchedSessionQuestion {
                                    target_session_id: target_session_id.clone(),
                                    request_id: request_id.clone(),
                                    cwd: (!target_cwd.as_os_str().is_empty())
                                        .then_some(target_cwd.clone()),
                                    worktree_branch: initial_branch.clone(),
                                },
                                status: NotificationStatus::Completed,
                                severity: NotificationSeverity::Info,
                                description: summary_q,
                                title: "Dispatched session asked a question".to_string(),
                                body,
                                duration_ms: None,
                                output: None,
                            };
                            let mut monitor_rx = events_tx.subscribe();
                            let _ = agent_ops
                                .send(Op::EnqueueSessionNotification {
                                    session_id: caller_session_id.clone(),
                                    notification,
                                    wake: true,
                                })
                                .await;
                            let monitor_state = state.clone();
                            let monitor_caller = caller_session_id.clone();
                            let monitor_target = target_session_id.clone();
                            let monitor_req = request_id.clone();
                            let monitor_notif_id = notification_id;
                            tokio::spawn(async move {
                                let esc_deadline = tokio::time::Instant::now()
                                    + DISPATCH_QUESTION_ESCALATE_TIMEOUT;
                                let mut saw_caller_batch = false;
                                loop {
                                    let left = esc_deadline
                                        .saturating_duration_since(tokio::time::Instant::now());
                                    if left.is_zero() {
                                        let mut guard = monitor_state
                                            .lock()
                                            .unwrap_or_else(|p| p.into_inner());
                                        if guard.is_question_awaiting_dispatcher(
                                            &monitor_target,
                                            &monitor_req,
                                        ) {
                                            guard.escalate_dispatched_question(
                                                &monitor_target,
                                                &monitor_req,
                                                Some(
                                                    "Timed out waiting for origin Bot triage; escalated to you."
                                                        .to_string(),
                                                ),
                                            );
                                        }
                                        return;
                                    }
                                    match tokio::time::timeout(left, monitor_rx.recv()).await {
                                        Ok(Ok(Event::QuestionResolved {
                                            session_id,
                                            request_id,
                                        })) if session_id == monitor_target
                                            && request_id == monitor_req =>
                                        {
                                            return;
                                        }
                                        Ok(Ok(Event::TurnAborted { session_id, .. }))
                                            if session_id == monitor_target =>
                                        {
                                            return;
                                        }
                                        Ok(Ok(Event::SessionNotificationBatch {
                                            session_id,
                                            notifications,
                                            ..
                                        })) if session_id == monitor_caller
                                            && notifications
                                                .iter()
                                                .any(|n| n.id == monitor_notif_id) =>
                                        {
                                            saw_caller_batch = true;
                                        }
                                        Ok(Ok(
                                            Event::TurnComplete { session_id, .. }
                                            | Event::TurnAborted { session_id, .. },
                                        )) if saw_caller_batch && session_id == monitor_caller => {
                                            let mut guard = monitor_state
                                                .lock()
                                                .unwrap_or_else(|p| p.into_inner());
                                            if guard.is_question_awaiting_dispatcher(
                                                &monitor_target,
                                                &monitor_req,
                                            ) {
                                                guard.escalate_dispatched_question(
                                                    &monitor_target,
                                                    &monitor_req,
                                                    Some(
                                                        "Origin Bot did not answer directly; escalated to you."
                                                            .to_string(),
                                                    ),
                                                );
                                            }
                                            return;
                                        }
                                        Ok(Ok(Event::Error {
                                            session_id: Some(session_id),
                                            ..
                                        })) if saw_caller_batch && session_id == monitor_caller => {
                                            let mut guard = monitor_state
                                                .lock()
                                                .unwrap_or_else(|p| p.into_inner());
                                            if guard.is_question_awaiting_dispatcher(
                                                &monitor_target,
                                                &monitor_req,
                                            ) {
                                                guard.escalate_dispatched_question(
                                                    &monitor_target,
                                                    &monitor_req,
                                                    Some(
                                                        "Origin Bot encountered an error; escalated to you."
                                                            .to_string(),
                                                    ),
                                                );
                                            }
                                            return;
                                        }
                                        Ok(Ok(_))
                                        | Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                                            continue;
                                        }
                                        Ok(Err(broadcast::error::RecvError::Closed)) => return,
                                        Err(_) => continue,
                                    }
                                }
                            });
                        }
                    }
                    Ok(Ok(Event::TextDone {
                        session_id: sid,
                        full_text,
                        ..
                    })) if sid == target_session_id => {
                        if !reply_text.is_empty() {
                            reply_text.push('\n');
                        }
                        reply_text.push_str(&full_text);
                    }
                    Ok(Ok(Event::TurnComplete {
                        session_id: sid,
                        duration_ms,
                        ..
                    })) if sid == target_session_id => {
                        break (
                            NotificationStatus::Completed,
                            NotificationSeverity::Info,
                            duration_ms,
                            None,
                        );
                    }
                    Ok(Ok(Event::TurnAborted {
                        session_id: sid,
                        ..
                    })) if sid == target_session_id => {
                        break (
                            NotificationStatus::Killed,
                            NotificationSeverity::Warning,
                            started_at.elapsed().as_millis() as u64,
                            Some("The dispatched session turn was interrupted.".to_string()),
                        );
                    }
                    Ok(Ok(Event::Error {
                        session_id: Some(sid),
                        error,
                        ..
                    })) if sid == target_session_id => {
                        break (
                            NotificationStatus::Failed,
                            NotificationSeverity::Warning,
                            started_at.elapsed().as_millis() as u64,
                            Some(format!("{error:?}")),
                        );
                    }
                    Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    Ok(Err(broadcast::error::RecvError::Closed)) => return,
                    Err(_) => {
                        break (
                            NotificationStatus::TimedOut,
                            NotificationSeverity::Warning,
                            started_at.elapsed().as_millis() as u64,
                            Some("Dispatched session exceeded the background watch window.".to_string()),
                        );
                    }
                }
            };

            let human_taken_over = {
                let mut guard = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let taken = guard.is_human_taken_over(&target_session_id);
                guard.clear_dispatch(&target_session_id, &assignment_id);
                taken
            };

            if human_taken_over {
                let data_dir_asg = data_dir.clone();
                let asg_id = assignment_id.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(mut store) = Store::open(&data_dir_asg) {
                        let ended = now_ms();
                        let _ = store.transition_assignment(
                            &asg_id,
                            AssignmentStatus::Completed,
                            ended,
                            "Dispatched session taken over by user",
                            |asg| {
                                asg.summary = "Taken over by user".to_string();
                                asg.ended_at_ms = Some(ended);
                            },
                        );
                    }
                })
                .await;
                return;
            }

            if reply_text.trim().is_empty() {
                let guard = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let recent = guard.recent_session_messages(&target_session_id, 4);
                if let Some(last) = recent
                    .iter()
                    .rev()
                    .find(|m| m.get("role").and_then(Value::as_str) == Some("assistant"))
                    .and_then(|m| m.get("text").and_then(Value::as_str))
                {
                    reply_text = last.to_string();
                }
            }

            let data_dir_stats = data_dir.clone();
            let cwd_stats = target_cwd.clone();
            let (additions, deletions, changed_files, detected_branch, detected_repo_root) =
                tokio::task::spawn_blocking(move || {
                    inspect_session_diff_stats(&data_dir_stats, &cwd_stats)
                })
                .await
                .unwrap_or((None, None, None, None, None));

            let branch = initial_branch.or(detected_branch);
            let repo_root = initial_repo_root.or(detected_repo_root);
            let description = summarize_prompt_title(&prompt);
            let summary_preview = summarize_reply_preview(&reply_text, 400);

            let asg_status = match status {
                NotificationStatus::Completed => AssignmentStatus::Completed,
                NotificationStatus::Killed => AssignmentStatus::Cancelled,
                NotificationStatus::Failed
                | NotificationStatus::TimedOut
                | NotificationStatus::Lost => AssignmentStatus::Failed,
            };
            let data_dir_asg = data_dir.clone();
            let asg_id = assignment_id.clone();
            let asg_summary = summary_preview.clone();
            let asg_error = error_detail.clone();
            let participation = caller_bot_id.map(|bot_id| pig_protocol::BotParticipation {
                id: format!("{bot_id}:{target_session_id}:worktree_dispatch"),
                bot_id,
                session_id: target_session_id.clone(),
                session_title: if target_title.trim().is_empty() {
                    description.clone()
                } else {
                    target_title
                },
                cwd: target_cwd.display().to_string(),
                worktree_branch: branch.clone(),
                kind: "worktree_dispatch".to_string(),
                summary: if summary_preview.is_empty() {
                    description.clone()
                } else {
                    summarize_reply_preview(&summary_preview, 160)
                },
                updated_at_ms: now_ms(),
            });
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(mut store) = Store::open(&data_dir_asg) {
                    let ended = now_ms();
                    let _ = store.transition_assignment(
                        &asg_id,
                        asg_status,
                        ended,
                        "Dispatched session reached terminal state",
                        |asg| {
                            asg.summary = asg_summary;
                            asg.error = asg_error;
                            asg.ended_at_ms = Some(ended);
                        },
                    );
                    if let Some(entry) = participation {
                        let _ = store.upsert_bot_participation(&entry);
                    }
                }
            })
            .await;

            let title = match status {
                NotificationStatus::Completed => "Dispatched session completed".to_string(),
                NotificationStatus::Killed => "Dispatched session stopped".to_string(),
                NotificationStatus::TimedOut => "Dispatched session timed out".to_string(),
                NotificationStatus::Failed | NotificationStatus::Lost => {
                    "Dispatched session failed".to_string()
                }
            };
            let mut body_lines = Vec::new();
            if let Some(branch_name) = branch.as_deref() {
                body_lines.push(format!("Worktree branch: {branch_name}"));
            }
            if let (Some(files), Some(add), Some(del)) = (changed_files, additions, deletions) {
                body_lines.push(format!("Changes: {files} file(s) (+{add} -{del})"));
            }
            if let Some(err) = error_detail.as_deref() {
                body_lines.push(format!("Error: {err}"));
            }
            if !summary_preview.is_empty() {
                body_lines.push(format!("Summary: {summary_preview}"));
            }
            let output = (!reply_text.trim().is_empty()).then(|| {
                let preview = summarize_reply_preview(&reply_text, 4_000);
                let total_bytes = reply_text.len() as u64;
                NotificationOutput::Preview {
                    truncated: preview.len() < reply_text.len(),
                    text: preview,
                    total_bytes,
                }
            });

            let notification = SessionNotification {
                id: format!(
                    "dispatched:{caller_session_id}:{target_session_id}:{assignment_id}:{}",
                    status.as_str()
                ),
                source: NotificationSource::DispatchedSession {
                    target_session_id,
                    cwd: (!target_cwd.as_os_str().is_empty()).then_some(target_cwd),
                    worktree_branch: branch,
                    worktree_repo_root: repo_root,
                    additions,
                    deletions,
                    changed_files,
                },
                status,
                severity,
                description,
                title,
                body: body_lines.join("\n"),
                duration_ms: Some(duration_ms),
                output,
            };

            let _ = agent_ops
                .send(Op::EnqueueSessionNotification {
                    session_id: caller_session_id,
                    notification,
                    wake: true,
                })
                .await;
        });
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
        let (running, approvals, questions, dispatch_state, snapshot_items) = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let (running, approvals, questions) = guard.session_live_status(&session_id);
            let dispatch_state = guard.dispatch_session_state(&session_id);
            let items = guard.recent_session_messages(&session_id, limit.clamp(1, 100));
            (running, approvals, questions, dispatch_state, items)
        };
        Ok(json!({
            "device_id": self.relay.status().device_id.unwrap_or_else(|| "local".to_string()),
            "session_id": session_id,
            "running": running,
            "waiting_approval": !approvals.is_empty(),
            "waiting_question": !questions.is_empty(),
            "pending_approvals": approvals,
            "pending_questions": questions,
            "dispatch_state": dispatch_state,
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

    async fn load_session_meta(&self, session_id: &str) -> Option<pig_protocol::SessionMeta> {
        let data_dir = self.data_dir.clone();
        let sid = session_id.to_string();
        tokio::task::spawn_blocking(move || {
            Store::open(&data_dir)
                .ok()
                .and_then(|store| store.get_session(&sid))
        })
        .await
        .ok()
        .flatten()
    }

    pub async fn question_reply_json(
        &self,
        params: ControlPlaneQuestionReplyParams,
    ) -> Result<Value, String> {
        let ControlPlaneQuestionReplyParams {
            session_id,
            request_id,
            answers,
            caller_session_id: _,
            caller_bot_id,
        } = params;
        if let Some(meta) = self.load_session_meta(&session_id).await {
            let check_root = meta.worktree_repo_root.as_deref().unwrap_or(&meta.cwd);
            self.check_allowed_folders(caller_bot_id.as_deref(), check_root)
                .await?;
        }
        let recorded = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.record_bot_question_reply(&session_id, &request_id)?
        };
        if !recorded {
            return Ok(json!({
                "accepted": false,
                "already_resolved": true,
                "session_id": session_id,
                "request_id": request_id,
                "message": "Question was already answered (for example by the user directly).",
            }));
        }
        self.agent_ops
            .send(Op::QuestionReply {
                request_id: request_id.clone(),
                answers: Some(answers),
            })
            .await
            .map_err(|error| error.to_string())?;
        Ok(json!({
            "accepted": true,
            "session_id": session_id,
            "request_id": request_id,
        }))
    }

    pub async fn question_escalate_json(
        &self,
        params: ControlPlaneQuestionEscalateParams,
    ) -> Result<Value, String> {
        let ControlPlaneQuestionEscalateParams {
            session_id,
            request_id,
            reason,
            caller_session_id: _,
            caller_bot_id,
        } = params;
        if let Some(meta) = self.load_session_meta(&session_id).await {
            let check_root = meta.worktree_repo_root.as_deref().unwrap_or(&meta.cwd);
            self.check_allowed_folders(caller_bot_id.as_deref(), check_root)
                .await?;
        }
        let escalated = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.escalate_dispatched_question(&session_id, &request_id, reason.clone())
        };
        Ok(json!({
            "escalated": escalated,
            "already_resolved": !escalated,
            "session_id": session_id,
            "request_id": request_id,
            "reason": reason,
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
            capabilities: BotCapabilities::specialist(),
            skill_mode: pig_protocol::BotSkillMode::All,
            allowed_skills: Vec::new(),
            mcp_mode: pig_protocol::BotMcpMode::All,
            allowed_mcp_servers: Vec::new(),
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
        if let Some(flag) = obj.get("session_dispatch").and_then(Value::as_bool) {
            bot.capabilities.session_dispatch = flag;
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
        if let Some(flag) = obj.get("desktop").and_then(Value::as_bool) {
            bot.capabilities.desktop = flag;
        }
        if let Some(flag) = obj.get("subagents").and_then(Value::as_bool) {
            bot.capabilities.subagents = flag;
        }
        if let Some(mode) = obj.get("skill_mode").and_then(Value::as_str) {
            bot.skill_mode = match mode {
                "selected" => pig_protocol::BotSkillMode::Selected,
                "own_only" => pig_protocol::BotSkillMode::OwnOnly,
                _ => pig_protocol::BotSkillMode::All,
            };
        }
        if let Some(arr) = obj.get("allowed_skills").and_then(Value::as_array) {
            bot.allowed_skills = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
        }
        if let Some(mode) = obj.get("mcp_mode").and_then(Value::as_str) {
            bot.mcp_mode = match mode {
                "selected" => pig_protocol::BotMcpMode::Selected,
                _ => pig_protocol::BotMcpMode::All,
            };
        }
        if let Some(arr) = obj.get("allowed_mcp_servers").and_then(Value::as_array) {
            bot.allowed_mcp_servers = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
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

    fn worktrees_list(&self, repo_root: Option<String>) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.worktrees_list_json(repo_root).await })
    }

    fn sessions_list(&self, device_id: Option<String>) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.sessions_list_json(device_id).await })
    }

    fn session_search(
        &self,
        query: String,
        workspace: Option<String>,
        limit: usize,
    ) -> BoxFuture<'_, Result<Value, String>> {
        let data_dir = self.data_dir.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let store = std::sync::Arc::new(std::sync::Mutex::new(Store::open(&data_dir)?));
                let sessions_dir = data_dir.join("sessions");
                let _ = pig_core::store::backfill_session_search(&store, &sessions_dir);
                let store = store
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let mut search_query = pig_core::store::SessionSearchQuery::new(query);
                search_query.workspace = workspace.map(PathBuf::from);
                search_query.limit = limit.clamp(1, 30);
                let hits = store.search_sessions(&search_query)?;
                let rows: Vec<Value> = hits
                    .into_iter()
                    .map(|hit| {
                        let title = store
                            .get_session(&hit.session_id)
                            .map(|m| m.title)
                            .unwrap_or_default();
                        json!({
                            "session_id": hit.session_id,
                            "title": title,
                            "workspace": hit.workspace.display().to_string(),
                            "kind": hit.kind,
                            "record_offset": hit.record_offset,
                            "created_at_ms": hit.created_at_ms,
                            "snippet": format!("{}[{}]{}", hit.before, hit.hit, hit.after),
                        })
                    })
                    .collect();
                Ok(json!({ "hits": rows, "count": rows.len() }))
            })
            .await
            .map_err(|e| format!("session_search task failed: {e}"))?
        })
    }

    fn session_create(
        &self,
        params: ControlPlaneSessionCreateParams,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.session_create_json(params).await })
    }

    fn session_send(
        &self,
        params: ControlPlaneSessionSendParams,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.session_send_json(params).await })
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

    fn question_reply(
        &self,
        params: ControlPlaneQuestionReplyParams,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.question_reply_json(params).await })
    }

    fn question_escalate(
        &self,
        params: ControlPlaneQuestionEscalateParams,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move { self.question_escalate_json(params).await })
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
