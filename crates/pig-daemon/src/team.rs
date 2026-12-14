use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pig_core::control_plane::{
    StallGuard, closes_mention_ring, is_external_side_effect, parse_bot_mentions,
    parse_human_mentions, parse_task_updates, strip_task_updates,
};
use pig_core::store::Store;
use pig_protocol::{
    ApprovalDecision, Assignment, AssignmentEvent, AssignmentKind, AssignmentStatus, BotProfile,
    ControlPlaneLimits, DaemonMessage, Event, ExecMode, MessageDelivery, Op, PendingImage,
    PermissionSettings, Task, TaskAttachment, TaskExecutionMode, TaskStatus, TeamActivityStep,
    TeamChannel, TeamMessage, TeamMessageSearchHit, TeamSendOutcome, TeamSenderKind, TeamStepKind,
    TeamStepStatus, TeamStreamUpdate, TeamTaskCardEvent, TeamTaskCardMeta, TeamThread,
};
use tokio::sync::{broadcast, mpsc, oneshot};

const SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(15);
const MEMBER_APPROVAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MEMBER_TURN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const STREAM_THROTTLE_MS: u64 = 80;
const MAX_AUTO_HANDOFFS_WITHOUT_HUMAN: u32 = 2;
const MAX_TEAM_STEPS: usize = 64;
const MAX_REASONING_CHARS: usize = 8_000;
const MAX_TOOL_SUMMARY_CHARS: usize = 240;
const MAX_TOOL_DETAIL_CHARS: usize = 1_500;
const MAX_TOOL_OUTPUT_CHARS: usize = 4_000;

struct MemberTurnOutput {
    assignment: Assignment,
    reply: Option<String>,
    steps: Vec<TeamActivityStep>,
    duration_ms: Option<u64>,
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

fn append_capped(target: &mut String, delta: &str, max_chars: usize) {
    let current = target.chars().count();
    if current >= max_chars {
        return;
    }
    let remaining = max_chars - current;
    let mut chars = delta.chars();
    for ch in chars.by_ref().take(remaining) {
        target.push(ch);
    }
    if chars.next().is_some() {
        target.push('…');
    }
}

fn active_tool_status(steps: &[TeamActivityStep]) -> Option<String> {
    steps
        .iter()
        .rev()
        .find(|s| s.kind == TeamStepKind::Tool && s.status == TeamStepStatus::Running)
        .map(|s| {
            if s.approval_pending {
                format!("Waiting for approval: {}", s.tool)
            } else {
                let raw = if !s.summary.trim().is_empty() {
                    s.summary.trim()
                } else {
                    s.detail.trim()
                };
                if raw.is_empty() {
                    s.tool.clone()
                } else {
                    format!("{} · {}", s.tool, truncate_chars(raw, 60))
                }
            }
        })
}

fn finalize_active_reasoning(
    steps: &mut [TeamActivityStep],
    active_reasoning_id: &mut Option<String>,
    step_starts: &HashMap<String, Instant>,
) {
    let Some(rid) = active_reasoning_id.take() else {
        return;
    };
    if let Some(step) = steps.iter_mut().rev().find(|s| s.id == rid)
        && step.status == TeamStepStatus::Running
    {
        step.status = TeamStepStatus::Done;
        if step.duration_ms.is_none() {
            step.duration_ms = step_starts
                .get(&rid)
                .map(|started| started.elapsed().as_millis() as u64);
        }
    }
}

fn redact_activity_steps(steps: &mut [TeamActivityStep]) {
    for step in steps {
        if !step.summary.is_empty() {
            let (clean, _) = pig_utils::redact::redact_memory_secrets(&step.summary);
            step.summary = clean;
        }
        if !step.detail.is_empty() {
            let (clean, _) = pig_utils::redact::redact_memory_secrets(&step.detail);
            step.detail = clean;
        }
        if !step.output.is_empty() {
            let (clean, _) = pig_utils::redact::redact_memory_secrets(&step.output);
            step.output = clean;
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn is_stop_command(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "stop" | "/stop" | "停止" | "停" | "停下"
    )
}

fn message_asks_question(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.ends_with('?')
        || trimmed.ends_with('？')
        || trimmed
            .lines()
            .rev()
            .take(3)
            .any(|line| line.contains('?') || line.contains('？'))
}

fn room_key(channel_id: &str, thread_id: Option<&str>) -> String {
    format!("{channel_id}::{}", thread_id.unwrap_or(""))
}

fn auto_thread_title(content: &str) -> String {
    let first = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut title: String = first.chars().take(48).collect();
    if first.chars().count() > 48 {
        title.push('…');
    }
    title
}

struct ChannelTrigger {
    thread_id: Option<String>,
    human_message: TeamMessage,
    targets: Vec<String>,
    images: Vec<PendingImage>,
    done_tx: Option<oneshot::Sender<Result<TeamSendOutcome, String>>>,
}

struct ChannelRunnerHandle {
    cancel: Arc<AtomicBool>,
    active_session_id: Arc<Mutex<Option<String>>>,
    tx: mpsc::UnboundedSender<ChannelTrigger>,
}

#[derive(Clone, Debug)]
pub struct TaskDispatchOptions {
    pub task_id: String,
    pub force_handoff: bool,
    pub resume_existing_session: bool,
    pub feedback_note: Option<String>,
    pub attachments: Vec<TaskAttachment>,
    pub keep_status: bool,
    pub steer_if_running: bool,
    pub repo_path: Option<String>,
    pub fallback_bot_id: Option<String>,
    pub permissions: Option<PermissionSettings>,
}

struct TaskDispatchGuard {
    set: Arc<Mutex<HashSet<String>>>,
    task_id: String,
}

impl Drop for TaskDispatchGuard {
    fn drop(&mut self) {
        self.set
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.task_id);
    }
}

#[derive(Clone)]
pub struct TeamManager {
    data_dir: PathBuf,
    agent_ops: async_channel::Sender<Op>,
    events: broadcast::Sender<Event>,
    creating_session: Arc<tokio::sync::Mutex<()>>,
    limits: ControlPlaneLimits,
    broadcast: Option<Arc<dyn Fn(DaemonMessage) + Send + Sync>>,
    runners: Arc<Mutex<HashMap<String, Arc<ChannelRunnerHandle>>>>,
    task_tool_items: Arc<Mutex<HashSet<String>>>,
    running_sessions: Arc<Mutex<HashSet<String>>>,
    dispatching_tasks: Arc<Mutex<HashSet<String>>>,
}

impl TeamManager {
    pub fn new(data_dir: PathBuf, agent_ops: async_channel::Sender<Op>) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            data_dir,
            agent_ops,
            events,
            creating_session: Arc::new(tokio::sync::Mutex::new(())),
            limits: ControlPlaneLimits::default(),
            broadcast: None,
            runners: Arc::new(Mutex::new(HashMap::new())),
            task_tool_items: Arc::new(Mutex::new(HashSet::new())),
            running_sessions: Arc::new(Mutex::new(HashSet::new())),
            dispatching_tasks: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn with_broadcast(
        mut self,
        broadcast: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
    ) -> Self {
        self.broadcast = Some(broadcast);
        self
    }

    fn notify_updated(&self, channel_id: Option<String>) {
        if let Some(broadcast) = &self.broadcast {
            broadcast(DaemonMessage::TeamUpdated { channel_id });
        }
    }

    fn emit_stream(&self, update: TeamStreamUpdate) {
        if let Some(broadcast) = &self.broadcast {
            broadcast(DaemonMessage::TeamStream(update));
        }
    }

    pub fn handle_core_event(&self, event: &Event) {
        match event {
            Event::TurnStarted { session_id, .. } => {
                self.running_sessions
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(session_id.clone());
            }
            Event::TurnComplete { session_id, .. } | Event::TurnAborted { session_id, .. } => {
                self.running_sessions
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(session_id);
            }
            Event::Error {
                session_id: Some(session_id),
                ..
            } => {
                self.running_sessions
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(session_id);
            }
            Event::ToolCallBegin { item_id, tool, .. }
                if matches!(
                    tool.as_str(),
                    "TaskCreate" | "TaskUpdate" | "TaskComment"
                ) =>
            {
                self.task_tool_items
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
                let was_task_tool = self
                    .task_tool_items
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(item_id);
                if was_task_tool && !*is_error && !*stopped {
                    self.notify_updated(None);
                }
            }
            _ => {}
        }
        let _ = self.events.send(event.clone());
    }

    fn is_session_running(&self, session_id: &str) -> bool {
        self.running_sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(session_id)
    }

    /// Startup recovery: mark any interrupted assignments from a previous crash/restart
    /// as Failed (never auto-replaying turns with external side effects).
    pub fn start(&self) {
        let data_dir = self.data_dir.clone();
        if let Ok(mut store) = Store::open(&data_dir) {
            let recovered = store.recover_interrupted_assignments(now_ms());
            if !recovered.is_empty() {
                tracing::info!(
                    count = recovered.len(),
                    "recovered interrupted orchestration/team assignments on daemon startup"
                );
            }
        }
    }

    pub async fn list_channels(&self) -> Result<Vec<TeamChannel>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_team_channels())
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn upsert_channel(&self, mut channel: TeamChannel) -> Result<TeamChannel, String> {
        let now = now_ms();
        if channel.channel_id.trim().is_empty() {
            channel.channel_id = format!("ch_{}", uuid::Uuid::new_v4().simple());
        }
        if channel.shared_memory_scope.trim().is_empty() {
            channel.shared_memory_scope = format!("team-{}", channel.channel_id);
        }
        if channel.max_mention_hops == 0 {
            channel.max_mention_hops = self.limits.max_mention_hops;
        }
        if channel.max_turns_per_trigger == 0 {
            channel.max_turns_per_trigger = self.limits.max_channel_turns;
        }
        if channel.created_at_ms == 0 {
            channel.created_at_ms = now;
        }
        channel.updated_at_ms = now;

        // Validate, normalize, deduplicate, and cap bound channel workspaces.
        let mut clean_workspaces = Vec::new();
        for ws in channel.workspaces {
            let remote = ws
                .device_id
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty() && *d != "local")
                .map(str::to_string);
            let normalized = pig_core::bots::validate_channel_workspace_path(
                &self.data_dir,
                &ws.cwd,
                remote.as_deref(),
            )?;
            let exists = clean_workspaces.iter().any(|existing: &pig_protocol::TeamWorkspaceBinding| {
                existing.cwd == normalized && existing.device_id == remote
            });
            if !exists {
                if clean_workspaces.len() >= pig_core::bots::MAX_CHANNEL_WORKSPACES {
                    return Err(format!(
                        "a team channel can bind at most {} workspaces",
                        pig_core::bots::MAX_CHANNEL_WORKSPACES
                    ));
                }
                clean_workspaces.push(pig_protocol::TeamWorkspaceBinding {
                    device_id: remote,
                    cwd: normalized,
                });
            }
        }
        channel.workspaces = clean_workspaces;

        // Normalize lead_bot_id: keep only if it is a valid channel member; otherwise
        // seed from first control_plane member or first member.
        let data_dir = self.data_dir.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            let valid_lead = channel
                .lead_bot_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty() && channel.member_bot_ids.iter().any(|m| m == id))
                .map(str::to_string);
            channel.lead_bot_id = valid_lead.or_else(|| {
                let bots = store.list_bots();
                channel
                    .member_bot_ids
                    .iter()
                    .find(|id| {
                        bots.iter()
                            .any(|b| &b.bot_id == *id && b.capabilities.control_plane)
                    })
                    .or_else(|| channel.member_bot_ids.first())
                    .cloned()
            });
            pig_core::memory::ensure_shared_initialized(&data_dir, &channel.shared_memory_scope);
            store.upsert_team_channel(&channel)
        })
        .await
        .map_err(|error| error.to_string())??;
        self.notify_updated(Some(saved.channel_id.clone()));
        Ok(saved)
    }

    pub async fn delete_channel(&self, channel_id: String) -> Result<bool, String> {
        let _ = self.stop_all_channel_threads(&channel_id).await;
        let data_dir = self.data_dir.clone();
        let cid = channel_id.clone();
        let deleted = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.delete_team_channel(&cid)
        })
        .await
        .map_err(|error| error.to_string())??;
        if deleted {
            self.notify_updated(Some(channel_id));
        }
        Ok(deleted)
    }

    pub async fn list_threads(&self, channel_id: String) -> Result<Vec<TeamThread>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_team_threads(&channel_id))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn create_thread(
        &self,
        channel_id: String,
        title: Option<String>,
    ) -> Result<TeamThread, String> {
        let now = now_ms();
        let thread = TeamThread {
            thread_id: format!("tthr_{}", uuid::Uuid::new_v4().simple()),
            channel_id: channel_id.clone(),
            title: title.unwrap_or_default().trim().chars().take(80).collect(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        let data_dir = self.data_dir.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            if store.get_team_channel(&thread.channel_id).is_none() {
                return Err(format!("team channel `{}` not found", thread.channel_id));
            }
            store.upsert_team_thread(&thread)
        })
        .await
        .map_err(|error| error.to_string())??;
        self.notify_updated(Some(channel_id));
        Ok(saved)
    }

    pub async fn rename_thread(
        &self,
        thread_id: String,
        title: String,
    ) -> Result<TeamThread, String> {
        let clean: String = title.trim().chars().take(80).collect();
        let data_dir = self.data_dir.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            let mut thread = store
                .get_team_thread(&thread_id)
                .ok_or_else(|| format!("team thread `{thread_id}` not found"))?;
            thread.title = clean;
            thread.updated_at_ms = now_ms();
            store.upsert_team_thread(&thread)
        })
        .await
        .map_err(|error| error.to_string())??;
        self.notify_updated(Some(saved.channel_id.clone()));
        Ok(saved)
    }

    pub async fn delete_thread(&self, thread_id: String) -> Result<bool, String> {
        let data_dir = self.data_dir.clone();
        let tid = thread_id.clone();
        let existing_channel = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir).ok()?;
            store.get_team_thread(&tid).map(|t| t.channel_id)
        })
        .await
        .ok()
        .flatten();
        if let Some(cid) = &existing_channel {
            let _ = self
                .stop_channel_thread(cid.clone(), Some(thread_id.clone()))
                .await;
        }
        let data_dir = self.data_dir.clone();
        let deleted_channel = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.delete_team_thread(&thread_id)
        })
        .await
        .map_err(|error| error.to_string())??;
        if let Some(cid) = deleted_channel {
            self.notify_updated(Some(cid));
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub async fn list_messages(
        &self,
        channel_id: String,
        limit: usize,
    ) -> Result<Vec<TeamMessage>, String> {
        self.list_messages_in_thread(channel_id, None, limit).await
    }

    pub async fn search_messages(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Vec<TeamMessageSearchHit>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.search_team_messages(&query, limit))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn list_messages_in_thread(
        &self,
        channel_id: String,
        thread_id: Option<String>,
        limit: usize,
    ) -> Result<Vec<TeamMessage>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_team_messages_in_thread(&channel_id, thread_id.as_deref(), limit))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn list_tasks(&self, channel_id: String) -> Result<Vec<Task>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_tasks(&channel_id))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn list_all_tasks(&self) -> Result<Vec<Task>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_all_tasks())
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn upsert_task(&self, task: Task) -> Result<Task, String> {
        self.upsert_task_with_note(task, None).await
    }

    pub async fn upsert_task_with_note(
        &self,
        mut task: Task,
        status_note: Option<String>,
    ) -> Result<Task, String> {
        let now = now_ms();
        if task.task_id.trim().is_empty() {
            task.task_id = format!("task_{}", uuid::Uuid::new_v4().simple());
        }
        if task.created_at_ms == 0 {
            task.created_at_ms = now;
        }
        task.updated_at_ms = now;
        let clean_note = status_note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let data_dir = self.data_dir.clone();
        let (saved, unlocked, created, prev_status) = tokio::task::spawn_blocking(
            move || -> Result<(Task, Vec<Task>, bool, Option<TaskStatus>), String> {
                let store = Store::open(&data_dir)?;
                let previous = store.get_task(&task.task_id);
                let created = previous.is_none();
                let prev_status = previous.as_ref().map(|p| p.status);
                let before = store.list_tasks(&task.channel_id);
                let mut saved = store.upsert_task(&task)?;

                let mut added_system_entry = false;
                if let Some(prev) = previous {
                    // Eta-style safe worktree release on Done: remove directory ONLY if clean,
                    // always retaining the Git branch (never auto-merging).
                    if prev.status != pig_protocol::TaskStatus::Done
                        && saved.status == pig_protocol::TaskStatus::Done
                        && let Some(wt_id) = saved.worktree_id.clone()
                        && let Some(wt) = store.get_worktree(&wt_id)
                        && pig_core::worktree::cleanup_clean_worktree(&wt).unwrap_or(false)
                    {
                        let _ = store.delete_worktree(&wt_id);
                        saved.worktree_id = None;
                        let _ = store.upsert_task(&saved);
                        let _ = store.add_task_comment(&pig_protocol::TaskComment {
                            comment_id: format!("tcmt_{}", uuid::Uuid::new_v4().simple()),
                            task_id: saved.task_id.clone(),
                            channel_id: saved.channel_id.clone(),
                            author_kind: TeamSenderKind::System,
                            author_id: "system".to_string(),
                            author_name: "System".to_string(),
                            content: format!(
                                "Accepted as done. Clean worktree removed; branch `{}` retained.",
                                wt.branch
                            ),
                            attachments: Vec::new(),
                            created_at_ms: now.saturating_add(2),
                        });
                        added_system_entry = true;
                    }
                    if prev.status != saved.status {
                        let from_slug = team_task_status_label(prev.status);
                        let to_slug = team_task_status_label(saved.status);
                        let content = match clean_note.as_deref() {
                            Some(note) => format!("Status changed: {from_slug} -> {to_slug} — {note}"),
                            None => format!("Status changed: {from_slug} -> {to_slug}"),
                        };
                        let _ = store.add_task_comment(&pig_protocol::TaskComment {
                            comment_id: format!("tcmt_{}", uuid::Uuid::new_v4().simple()),
                            task_id: saved.task_id.clone(),
                            channel_id: saved.channel_id.clone(),
                            author_kind: TeamSenderKind::System,
                            author_id: "system".to_string(),
                            author_name: "System".to_string(),
                            content,
                            attachments: Vec::new(),
                            created_at_ms: now,
                        });
                        added_system_entry = true;
                    } else if let Some(note) = clean_note.as_deref() {
                        let cur_slug = team_task_status_label(saved.status);
                        let _ = store.add_task_comment(&pig_protocol::TaskComment {
                            comment_id: format!("tcmt_{}", uuid::Uuid::new_v4().simple()),
                            task_id: saved.task_id.clone(),
                            channel_id: saved.channel_id.clone(),
                            author_kind: TeamSenderKind::System,
                            author_id: "system".to_string(),
                            author_name: "System".to_string(),
                            content: format!("Status note ({cur_slug}): {note}"),
                            attachments: Vec::new(),
                            created_at_ms: now,
                        });
                        added_system_entry = true;
                    }

                    if prev.assignee_bot_id != saved.assignee_bot_id {
                        let target = match saved.assignee_bot_id.as_deref() {
                            Some(bot_id) if !bot_id.trim().is_empty() => format!("@{bot_id}"),
                            _ => "default".to_string(),
                        };
                        let _ = store.add_task_comment(&pig_protocol::TaskComment {
                            comment_id: format!("tcmt_{}", uuid::Uuid::new_v4().simple()),
                            task_id: saved.task_id.clone(),
                            channel_id: saved.channel_id.clone(),
                            author_kind: TeamSenderKind::System,
                            author_id: "system".to_string(),
                            author_name: "System".to_string(),
                            content: format!("Assignee changed: {target}"),
                            attachments: Vec::new(),
                            created_at_ms: now.saturating_add(1),
                        });
                        added_system_entry = true;
                    }
                }

                if added_system_entry
                    && let Some(refreshed) = store.get_task(&saved.task_id)
                {
                    saved = refreshed;
                }
                let after = store.list_tasks(&saved.channel_id);
                let unlocked =
                    pig_core::store::newly_unlocked_tasks(&before, &after, &saved.task_id);
                Ok((saved, unlocked, created, prev_status))
            },
        )
        .await
        .map_err(|error| error.to_string())??;
        let notify_cid = (!saved.channel_id.is_empty()).then(|| saved.channel_id.clone());
        self.notify_updated(notify_cid);
        self.emit_task_milestone_if_needed(prev_status, created, &saved)
            .await;
        if !unlocked.is_empty() && !saved.channel_id.is_empty() {
            let notice = format_unlocked_tasks_notice(&saved, &unlocked);
            self.append_system_notice(&saved.channel_id, saved.thread_id.as_deref(), &notice, 0)
                .await;
        }
        Ok(saved)
    }

    pub async fn delete_task(&self, task_id: String) -> Result<bool, String> {
        let data_dir = self.data_dir.clone();
        let deleted = tokio::task::spawn_blocking(move || -> Result<bool, String> {
            let store = Store::open(&data_dir)?;
            if let Some(existing) = store.get_task(&task_id)
                && let Some(wt_id) = existing.worktree_id.as_deref()
                && let Some(wt) = store.get_worktree(wt_id)
                && pig_core::worktree::cleanup_clean_worktree(&wt).unwrap_or(false)
            {
                let _ = store.delete_worktree(wt_id);
            }
            store.delete_task(&task_id)
        })
        .await
        .map_err(|error| error.to_string())??;
        if deleted {
            self.notify_updated(None);
        }
        Ok(deleted)
    }

    /// Prepare or reuse a task-scoped Git worktree (`pig/task-#N`) for the given task.
    ///
    /// If neither `base_ref` nor `task.base_branch` is specified, derives the base branch
    /// from an unmerged prerequisite task's worktree branch (Eta-style stacked branches),
    /// falling back to the repository's current `HEAD`.
    pub async fn prepare_task_worktree(
        &self,
        task_id: String,
        repo_path: Option<String>,
        base_ref: Option<String>,
        session_id: Option<String>,
        bot_id: Option<String>,
    ) -> Result<serde_json::Value, String> {
        let data_dir = self.data_dir.clone();
        let (saved_task, status, cwd, derived_base, reused) = tokio::task::spawn_blocking(
            move || -> Result<
                (
                    Task,
                    pig_protocol::WorktreeStatus,
                    String,
                    Option<String>,
                    bool,
                ),
                String,
            > {
                let store = Store::open(&data_dir)?;
                let mut task = store
                    .get_task(&task_id)
                    .ok_or_else(|| format!("task `{task_id}` not found"))?;

                let resolved_repo = repo_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| {
                        task.workspace_cwd
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(PathBuf::from)
                    })
                    .or_else(|| {
                        if task.channel_id.is_empty() {
                            None
                        } else {
                            store
                                .get_team_channel(&task.channel_id)
                                .and_then(|ch| ch.workspaces.into_iter().next())
                                .map(|ws| PathBuf::from(ws.cwd))
                        }
                    })
                    .ok_or_else(|| {
                        "Worktree mode requires a Git repository directory; bind a project workspace to this task first."
                            .to_string()
                    })?;

                let existing_wt = task
                    .worktree_id
                    .as_deref()
                    .and_then(|id| store.get_worktree(id));

                let explicit_base = base_ref
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        task.base_branch
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    });

                let mut derived_base: Option<String> = None;
                let effective_base = if let Some(explicit) = explicit_base {
                    Some(explicit)
                } else {
                    // Derive from a prerequisite task's unmerged worktree branch if available.
                    let mut candidate: Option<String> = None;
                    for dep_id in &task.depends_on {
                        if let Some(dep_task) = store.get_task(dep_id)
                            && dep_task.status != pig_protocol::TaskStatus::Done
                            && let Some(dep_wt_id) = dep_task.worktree_id.as_deref()
                            && let Some(dep_wt) = store.get_worktree(dep_wt_id)
                        {
                            candidate = Some(dep_wt.branch);
                            break;
                        }
                    }
                    derived_base = candidate.clone();
                    candidate
                };

                let prepared = pig_core::worktree::prepare_task_worktree(
                    &data_dir,
                    &resolved_repo,
                    task.number,
                    &task.task_id,
                    existing_wt.as_ref(),
                    effective_base.as_deref(),
                    session_id.as_deref().or(task.active_session_id.as_deref()),
                    bot_id.as_deref().or(task.assignee_bot_id.as_deref()),
                )?;
                store.insert_worktree(&prepared.worktree)?;
                let status = pig_core::worktree::inspect_worktree(&prepared.worktree);

                task.execution_mode = pig_protocol::TaskExecutionMode::Worktree;
                task.worktree_id = Some(prepared.worktree.id.clone());
                if task.workspace_cwd.is_none() {
                    task.workspace_cwd = Some(resolved_repo.to_string_lossy().to_string());
                }
                task.updated_at_ms = now_ms();
                let saved = store.upsert_task(&task)?;

                Ok((
                    saved,
                    status,
                    prepared.cwd.to_string_lossy().to_string(),
                    derived_base,
                    prepared.reused,
                ))
            },
        )
        .await
        .map_err(|error| error.to_string())??;

        let notify_cid = (!saved_task.channel_id.is_empty()).then(|| saved_task.channel_id.clone());
        self.notify_updated(notify_cid);
        Ok(serde_json::json!({
            "task": saved_task,
            "status": status,
            "cwd": cwd,
            "derived_base": derived_base,
            "reused": reused,
        }))
    }

    /// Inspect live Git status (branch, commits ahead, dirty files, changed files) for a task's worktree.
    pub async fn get_task_worktree_status(
        &self,
        task_id: String,
    ) -> Result<Option<pig_protocol::WorktreeStatus>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || -> Result<Option<pig_protocol::WorktreeStatus>, String> {
            let store = Store::open(&data_dir)?;
            let Some(task) = store.get_task(&task_id) else {
                return Ok(None);
            };
            let Some(wt_id) = task.worktree_id.as_deref() else {
                return Ok(None);
            };
            let Some(wt) = store.get_worktree(wt_id) else {
                return Ok(None);
            };
            Ok(Some(pig_core::worktree::inspect_worktree(&wt)))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// Read the single-file diff payload inside a task's managed worktree relative to `base_sha`.
    pub async fn get_task_worktree_diff(
        &self,
        task_id: String,
        path: String,
    ) -> Result<pig_protocol::WorktreeFileDiff, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || -> Result<pig_protocol::WorktreeFileDiff, String> {
            let store = Store::open(&data_dir)?;
            let task = store
                .get_task(&task_id)
                .ok_or_else(|| format!("task `{task_id}` not found"))?;
            let wt_id = task
                .worktree_id
                .as_deref()
                .ok_or_else(|| format!("task `{task_id}` does not have an active worktree"))?;
            let wt = store
                .get_worktree(wt_id)
                .ok_or_else(|| format!("worktree `{wt_id}` not found"))?;
            pig_core::worktree::read_worktree_file_diff(&wt, &path)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    /// Accept a task in review: optionally merge and clean up its worktree, or mark done while
    /// keeping the branch (safely removing only a clean worktree directory).
    pub async fn accept_task_review(
        &self,
        task_id: String,
        action: String,
        commit_message: Option<String>,
    ) -> Result<serde_json::Value, String> {
        let data_dir = self.data_dir.clone();
        let action_norm = action.trim().to_ascii_lowercase();
        let (
            saved,
            prev_status,
            unlocked,
            merge_result,
            worktree_removed,
            branch_retained,
            kept_dirty_worktree,
        ) = tokio::task::spawn_blocking(
            move || -> Result<
                (
                    Task,
                    TaskStatus,
                    Vec<Task>,
                    Option<pig_protocol::WorktreeMergeResult>,
                    bool,
                    bool,
                    bool,
                ),
                String,
            > {
                    let store = Store::open(&data_dir)?;
                    let mut task = store
                        .get_task(&task_id)
                        .ok_or_else(|| format!("task `{task_id}` not found"))?;
                    let prev_status = task.status;
                    let before = store.list_tasks(&task.channel_id);

                    let mut merge_result: Option<pig_protocol::WorktreeMergeResult> = None;
                    let mut worktree_removed = false;
                    let mut branch_retained = false;
                    let mut kept_dirty_worktree = false;
                    let system_note: String;

                    let linked_wt = task
                        .worktree_id
                        .as_deref()
                        .and_then(|id| store.get_worktree(id));

                    match action_norm.as_str() {
                        "merge_and_cleanup" => {
                            let wt = linked_wt.ok_or_else(|| {
                                "This task does not have an active managed worktree to merge."
                                    .to_string()
                            })?;
                            let default_msg = if task.number > 0 {
                                format!("feat(task-#{}): {}", task.number, task.title)
                            } else {
                                format!("feat: {}", task.title)
                            };
                            let msg = commit_message
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(&default_msg);
                            let merged = pig_core::worktree::merge_worktree(&wt, Some(msg), true)?;
                            if merged.removed_worktree {
                                let _ = store.delete_worktree(&wt.id);
                                task.worktree_id = None;
                                worktree_removed = true;
                            }
                            system_note = format!(
                                "Accepted & merged branch `{}` into `{}` (worktree cleaned up).",
                                merged.merged_branch, merged.target_branch
                            );
                            merge_result = Some(merged);
                        }
                        "keep_branch" => {
                            if let Some(wt) = linked_wt {
                                branch_retained = true;
                                if pig_core::worktree::cleanup_clean_worktree(&wt)? {
                                    let _ = store.delete_worktree(&wt.id);
                                    task.worktree_id = None;
                                    worktree_removed = true;
                                    system_note = format!(
                                        "Accepted as done. Clean worktree removed; branch `{}` retained.",
                                        wt.branch
                                    );
                                } else {
                                    kept_dirty_worktree = true;
                                    system_note = format!(
                                        "Accepted as done. Worktree has uncommitted files so directory and branch `{}` were kept.",
                                        wt.branch
                                    );
                                }
                            } else {
                                system_note = "Accepted as done.".to_string();
                            }
                        }
                        "done_only" | "" => {
                            if let Some(wt) = &linked_wt {
                                branch_retained = true;
                                system_note = format!(
                                    "Accepted as done (worktree & branch `{}` left intact).",
                                    wt.branch
                                );
                            } else {
                                system_note = "Accepted as done.".to_string();
                            }
                        }
                        other => {
                            return Err(format!(
                                "invalid review action `{other}` — expected `merge_and_cleanup`, `keep_branch`, or `done_only`"
                            ));
                        }
                    }

                    let now = now_ms();
                    task.status = pig_protocol::TaskStatus::Done;
                    task.updated_at_ms = now;
                    let saved = store.upsert_task(&task)?;
                    let after = store.list_tasks(&saved.channel_id);
                    let unlocked =
                        pig_core::store::newly_unlocked_tasks(&before, &after, &saved.task_id);

                    if !system_note.is_empty() {
                        let _ = store.add_task_comment(&pig_protocol::TaskComment {
                            comment_id: format!("tcmt_{}", uuid::Uuid::new_v4().simple()),
                            task_id: saved.task_id.clone(),
                            channel_id: saved.channel_id.clone(),
                            author_kind: TeamSenderKind::System,
                            author_id: "system".to_string(),
                            author_name: "System".to_string(),
                            content: system_note,
                            attachments: Vec::new(),
                            created_at_ms: now,
                        });
                    }

                    Ok((
                        saved,
                        prev_status,
                        unlocked,
                        merge_result,
                        worktree_removed,
                        branch_retained,
                        kept_dirty_worktree,
                    ))
                },
            )
            .await
            .map_err(|error| error.to_string())??;

        let notify_cid = (!saved.channel_id.is_empty()).then(|| saved.channel_id.clone());
        self.notify_updated(notify_cid);
        self.emit_task_milestone_if_needed(Some(prev_status), false, &saved)
            .await;
        if !unlocked.is_empty() && !saved.channel_id.is_empty() {
            let notice = format_unlocked_tasks_notice(&saved, &unlocked);
            self.append_system_notice(&saved.channel_id, saved.thread_id.as_deref(), &notice, 0)
                .await;
        }

        Ok(serde_json::json!({
            "task": saved,
            "merge_result": merge_result,
            "worktree_removed": worktree_removed,
            "branch_retained": branch_retained,
            "kept_dirty_worktree": kept_dirty_worktree,
        }))
    }

    async fn emit_task_milestone_if_needed(
        &self,
        prev_status: Option<TaskStatus>,
        created: bool,
        task: &Task,
    ) {
        if task.channel_id.is_empty() {
            return;
        }
        let event = if created {
            Some(TeamTaskCardEvent::Created)
        } else if prev_status != Some(task.status) {
            match task.status {
                TaskStatus::InReview => Some(TeamTaskCardEvent::InReview),
                TaskStatus::Blocked => Some(TeamTaskCardEvent::Blocked),
                TaskStatus::Done => Some(TeamTaskCardEvent::Done),
                TaskStatus::Todo | TaskStatus::InProgress | TaskStatus::Cancelled => None,
            }
        } else {
            None
        };
        if let Some(ev) = event {
            self.append_task_milestone_card(task, ev).await;
        }
    }

    async fn append_task_milestone_card(&self, task: &Task, event: TeamTaskCardEvent) {
        if task.channel_id.is_empty() {
            return;
        }
        let ref_label = if task.number > 0 {
            format!("#{}", task.number)
        } else {
            task.task_id.clone()
        };
        let event_label = match event {
            TeamTaskCardEvent::Created => "created",
            TeamTaskCardEvent::InReview => "ready for review",
            TeamTaskCardEvent::Blocked => "blocked",
            TeamTaskCardEvent::Done => "done",
        };
        let summary = task
            .result_summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| truncate_chars(s, 220));
        let content = match summary.as_deref() {
            Some(s) => format!("Task {ref_label} ({}) — {event_label}: {s}", task.title),
            None => format!("Task {ref_label} ({}) — {event_label}", task.title),
        };
        let card = TeamTaskCardMeta {
            task_id: task.task_id.clone(),
            number: task.number,
            title: task.title.clone(),
            status: task.status,
            event,
            assignee_bot_id: task.assignee_bot_id.clone(),
            summary,
        };
        let msg = TeamMessage {
            message_id: format!("tmsg_{}", uuid::Uuid::new_v4().simple()),
            channel_id: task.channel_id.clone(),
            thread_id: task.thread_id.clone(),
            sender_kind: TeamSenderKind::System,
            sender_id: "system".to_string(),
            sender_name: "Task Board".to_string(),
            content,
            mentions: Vec::new(),
            reply_to_message_id: None,
            images: Vec::new(),
            assignment_id: None,
            hop: 0,
            steps: Vec::new(),
            duration_ms: None,
            task_card: Some(card),
            created_at_ms: now_ms(),
        };
        let data_dir = self.data_dir.clone();
        let channel_id = task.channel_id.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(store) = Store::open(&data_dir) {
                let _ = store.append_team_message(&msg);
            }
        })
        .await;
        self.notify_updated(Some(channel_id));
    }

    /// Unified backend task dispatch: prepares/reuses a task worktree (when enabled),
    /// creates or resumes a dedicated execution session isolated from any Team Channel
    /// group chat, binds `task.active_session_id`, and enqueues/steers the task prompt.
    pub async fn dispatch_task(
        &self,
        opts: TaskDispatchOptions,
    ) -> Result<serde_json::Value, String> {
        // Prevent concurrent double-dispatch of the same task.
        {
            let mut guard = self
                .dispatching_tasks
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !guard.insert(opts.task_id.clone()) {
                return Ok(serde_json::json!({
                    "dispatched": false,
                    "conflict": true,
                    "active_label": opts.task_id,
                }));
            }
        }
        let _dispatch_guard = TaskDispatchGuard {
            set: self.dispatching_tasks.clone(),
            task_id: opts.task_id.clone(),
        };

        // Load task, optional channel, bots, and existing active session metadata.
        let data_dir = self.data_dir.clone();
        let tid = opts.task_id.clone();
        let fallback_bot_id = opts.fallback_bot_id.clone();
        let (mut task, channel, resolved_bot, existing_session_meta, existing_is_member) =
            tokio::task::spawn_blocking(
                move || -> Result<
                    (
                        Task,
                        Option<TeamChannel>,
                        Option<BotProfile>,
                        Option<pig_protocol::SessionMeta>,
                        bool,
                    ),
                    String,
                > {
                    let store = Store::open(&data_dir)?;
                    let task = store
                        .get_task(&tid)
                        .ok_or_else(|| format!("task `{tid}` not found"))?;
                    let channel = if task.channel_id.is_empty() {
                        None
                    } else {
                        store.get_team_channel(&task.channel_id)
                    };
                    let desired_bot_id = task
                        .assignee_bot_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .or_else(|| {
                            fallback_bot_id
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                        })
                        .or_else(|| {
                            channel.as_ref().and_then(|ch| {
                                ch.lead_bot_id
                                    .clone()
                                    .or_else(|| ch.member_bot_ids.first().cloned())
                            })
                        });
                    let bots = store.list_bots();
                    let resolved_bot = desired_bot_id.as_deref().and_then(|bid| {
                        bots.iter().find(|b| b.bot_id == bid).cloned()
                    });
                    let (meta, is_member) = match task.active_session_id.as_deref() {
                        Some(sid) if !sid.trim().is_empty() => (
                            store.get_session(sid),
                            store.is_team_member_session(sid),
                        ),
                        _ => (None, false),
                    };
                    Ok((task, channel, resolved_bot, meta, is_member))
                },
            )
            .await
            .map_err(|error| error.to_string())??;

        let resolved_bot_id = resolved_bot
            .as_ref()
            .map(|b| b.bot_id.clone())
            .or_else(|| task.assignee_bot_id.clone());

        let existing_sid = existing_session_meta
            .as_ref()
            .filter(|m| !m.archived && !existing_is_member)
            .map(|m| m.id.clone());
        let prev_running = existing_sid
            .as_deref()
            .is_some_and(|sid| self.is_session_running(sid));

        if prev_running && !opts.steer_if_running && !opts.force_handoff {
            let active_label = existing_session_meta
                .as_ref()
                .map(|m| m.title.trim().to_string())
                .filter(|t| !t.is_empty())
                .or_else(|| existing_sid.clone())
                .unwrap_or_else(|| task.task_id.clone());
            return Ok(serde_json::json!({
                "dispatched": false,
                "conflict": true,
                "active_session_id": existing_sid,
                "active_label": active_label,
            }));
        }

        if prev_running && opts.force_handoff
            && let Some(sid) = existing_sid.as_deref()
        {
            let _ = self
                .agent_ops
                .send(Op::Interrupt {
                    session_id: sid.to_string(),
                })
                .await;
        }

        // Prepare or reuse task Git worktree when execution_mode == Worktree.
        let mut prepared_cwd: Option<String> = None;
        let mut worktree_status: Option<pig_protocol::WorktreeStatus> = None;
        let mut derived_base: Option<String> = None;
        if task.execution_mode == TaskExecutionMode::Worktree {
            let repo_candidate = task
                .workspace_cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    channel
                        .as_ref()
                        .and_then(|ch| ch.workspaces.first())
                        .map(|w| w.cwd.clone())
                })
                .or_else(|| opts.repo_path.clone());
            let prepared = self
                .prepare_task_worktree(
                    task.task_id.clone(),
                    repo_candidate,
                    task.base_branch.clone(),
                    existing_sid.clone(),
                    resolved_bot_id.clone(),
                )
                .await?;
            if let Ok(updated_task) = serde_json::from_value::<Task>(prepared["task"].clone()) {
                task = updated_task;
            }
            if let Ok(st) =
                serde_json::from_value::<pig_protocol::WorktreeStatus>(prepared["status"].clone())
            {
                worktree_status = Some(st);
            }
            prepared_cwd = prepared["cwd"].as_str().map(str::to_string);
            derived_base = prepared["derived_base"].as_str().map(str::to_string);
        }

        let channel_ws = channel
            .as_ref()
            .and_then(|ch| ch.workspaces.iter().find(|w| !w.cwd.trim().is_empty()));
        let (target_cwd, target_remote): (PathBuf, Option<String>) = if let Some(wt_cwd) =
            prepared_cwd.as_deref()
        {
            (PathBuf::from(wt_cwd), None)
        } else if let Some(ws) = task
            .workspace_cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            (PathBuf::from(ws), None)
        } else if let Some(ws) = channel_ws {
            let remote = ws
                .device_id
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty() && *d != "local")
                .map(str::to_string);
            (PathBuf::from(&ws.cwd), remote)
        } else if let Some(repo) = opts
            .repo_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            (PathBuf::from(repo), None)
        } else {
            (PathBuf::new(), None)
        };

        let can_reuse = opts.resume_existing_session
            && existing_sid.is_some()
            && existing_session_meta
                .as_ref()
                .is_some_and(|m| m.bot_id == resolved_bot_id);

        let permissions = opts
            .permissions
            .unwrap_or_else(|| ExecMode::Auto.permissions());
        let expected_channel_id = (!task.channel_id.is_empty()).then(|| task.channel_id.clone());

        let (session_id, reused_session) = if can_reuse {
            let sid = existing_sid.expect("checked above");
            let mut rx = self.events.subscribe();
            let _ = self
                .agent_ops
                .send(Op::OpenSession {
                    session_id: sid.clone(),
                })
                .await;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Ok(Event::SessionConfigured {
                        session_id: configured,
                        ..
                    })) if configured == sid => break,
                    Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    _ => break,
                }
            }
            if !target_cwd.as_os_str().is_empty() {
                let norm_target = pig_utils::paths::normalize_workspace_path_for(
                    &target_cwd,
                    target_remote.as_deref(),
                );
                let current_differs = existing_session_meta
                    .as_ref()
                    .is_some_and(|m| m.cwd != norm_target || m.remote_device_id != target_remote);
                if current_differs {
                    let _ = self
                        .agent_ops
                        .send(Op::BindSessionWorkspace {
                            session_id: sid.clone(),
                            cwd: Some(norm_target),
                            remote_device_id: target_remote.clone(),
                        })
                        .await;
                }
            }
            (sid, true)
        } else {
            let sid = {
                let _guard = self.creating_session.lock().await;
                let mut rx = self.events.subscribe();
                let global = resolved_bot.is_none() && target_cwd.as_os_str().is_empty();
                self.agent_ops
                    .send(Op::NewSession {
                        cwd: target_cwd.clone(),
                        provider_id: resolved_bot.as_ref().and_then(|b| b.provider_id.clone()),
                        model_id: resolved_bot.as_ref().and_then(|b| b.model_id.clone()),
                        reasoning_level: resolved_bot
                            .as_ref()
                            .and_then(|b| b.reasoning_level.clone()),
                        permissions: Some(permissions),
                        plan_enabled: Some(false),
                        bot_id: resolved_bot_id.clone(),
                        global,
                        remote_device_id: target_remote.clone(),
                        worktree: false,
                        channel_id: expected_channel_id.clone(),
                    })
                    .await
                    .map_err(|error| error.to_string())?;
                let deadline = tokio::time::Instant::now() + SESSION_CREATE_TIMEOUT;
                loop {
                    let remaining =
                        deadline.saturating_duration_since(tokio::time::Instant::now());
                    if remaining.is_zero() {
                        return Err("timed out creating dedicated task execution session".to_string());
                    }
                    match tokio::time::timeout(remaining, rx.recv()).await {
                        Ok(Ok(Event::SessionConfigured {
                            session_id,
                            channel_id,
                            bot_id,
                            ..
                        })) if channel_id == expected_channel_id && bot_id == resolved_bot_id => {
                            break session_id;
                        }
                        Ok(Ok(Event::Error {
                            session_id: None,
                            error,
                            ..
                        })) => {
                            return Err(format!("failed to create task execution session: {error:?}"));
                        }
                        Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                        Ok(Err(broadcast::error::RecvError::Closed)) => {
                            return Err("daemon event stream closed".to_string());
                        }
                        Err(_) => {
                            return Err(
                                "timed out creating dedicated task execution session".to_string()
                            );
                        }
                    }
                }
            };
            let ref_label = if task.number > 0 {
                format!("#{}", task.number)
            } else {
                format!("[task:{}]", task.task_id)
            };
            let session_title = truncate_chars(&format!("{ref_label} {}", task.title), 80);
            let _ = self
                .agent_ops
                .send(Op::UpdateSessionMeta {
                    session_id: sid.clone(),
                    pinned: None,
                    archived: None,
                    title: Some(session_title),
                })
                .await;
            (sid, false)
        };

        // Persist updated task metadata (`active_session_id`, `assignee_bot_id`, status)
        // and gather recent comments for context.
        let data_dir = self.data_dir.clone();
        let sid_copy = session_id.clone();
        let resolved_bot_id_copy = resolved_bot_id.clone();
        let resolved_bot_name = resolved_bot
            .as_ref()
            .map(|b| b.name.clone())
            .or_else(|| resolved_bot_id.clone());
        let wt_branch_copy = worktree_status
            .as_ref()
            .map(|s| s.worktree.branch.clone());
        let keep_status = opts.keep_status;
        let is_feedback = opts.feedback_note.is_some();
        let task_id_copy = task.task_id.clone();
        let (saved_task, recent_comments) = tokio::task::spawn_blocking(
            move || -> Result<(Task, Vec<pig_protocol::TaskComment>), String> {
                let store = Store::open(&data_dir)?;
                let mut current = store
                    .get_task(&task_id_copy)
                    .ok_or_else(|| format!("task `{task_id_copy}` not found"))?;
                current.active_session_id = Some(sid_copy.clone());
                if current.assignee_bot_id.is_none() && resolved_bot_id_copy.is_some() {
                    current.assignee_bot_id = resolved_bot_id_copy.clone();
                }
                if !keep_status
                    && !matches!(current.status, TaskStatus::Done | TaskStatus::Cancelled)
                {
                    current.status = TaskStatus::InProgress;
                }
                current.updated_at_ms = now_ms();
                let saved = store.upsert_task(&current)?;
                if !is_feedback {
                    let target_label = resolved_bot_name
                        .as_deref()
                        .map(|n| format!("@{n}"))
                        .unwrap_or_else(|| "default session".to_string());
                    let note = match wt_branch_copy.as_deref() {
                        Some(branch) => format!(
                            "Dispatched to {target_label} in isolated worktree branch `{branch}` (session `{sid_copy}`)"
                        ),
                        None => format!("Dispatched to {target_label} (session `{sid_copy}`)"),
                    };
                    let _ = store.add_task_comment(&pig_protocol::TaskComment {
                        comment_id: format!("tcmt_{}", uuid::Uuid::new_v4().simple()),
                        task_id: saved.task_id.clone(),
                        channel_id: saved.channel_id.clone(),
                        author_kind: TeamSenderKind::System,
                        author_id: "system".to_string(),
                        author_name: "System".to_string(),
                        content: note,
                        attachments: Vec::new(),
                        created_at_ms: now_ms(),
                    });
                }
                let comments = store.list_task_comments(&saved.task_id);
                let recent: Vec<pig_protocol::TaskComment> = comments
                    .into_iter()
                    .rev()
                    .take(5)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                let refreshed = store.get_task(&saved.task_id).unwrap_or(saved);
                Ok((refreshed, recent))
            },
        )
        .await
        .map_err(|error| error.to_string())??;

        let ref_label = if saved_task.number > 0 {
            format!("#{}", saved_task.number)
        } else {
            format!("[task:{}]", saved_task.task_id)
        };
        let mut ctx_parts: Vec<String> = Vec::new();
        if is_feedback {
            ctx_parts.push(format!(
                "Follow-up / review feedback for task {ref_label}: {}",
                saved_task.title
            ));
        } else {
            ctx_parts.push(format!(
                "Execute task {ref_label}: {}",
                saved_task.title
            ));
        }
        if let Some(ch) = &channel {
            ctx_parts.push(format!(
                "Origin Team Channel: {} (`{}`). You are running in a dedicated background task session isolated from the group chat — do NOT post intermediate progress to the channel.",
                ch.name, ch.channel_id
            ));
        }
        if !is_feedback
            && let Some(summary) = saved_task
                .result_summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            ctx_parts.push(format!("Current result summary: {summary}"));
        }
        if let Some(wt) = &worktree_status {
            let base_info = match derived_base.as_deref() {
                Some(b) => format!(" (branched from prerequisite `{b}`)"),
                None => format!(" (base: `{}`)", wt.worktree.base_branch),
            };
            ctx_parts.push(format!(
                "Isolated Git Worktree: branch `{}`{base_info}\nWorking directory: `{}`",
                wt.worktree.branch,
                prepared_cwd
                    .as_deref()
                    .unwrap_or(&wt.worktree.worktree_path.to_string_lossy()),
            ));
        }
        if !is_feedback && !recent_comments.is_empty() {
            let lines: Vec<String> = recent_comments
                .iter()
                .filter(|c| !c.content.trim().is_empty())
                .map(|c| format!("- [{}]: {}", c.author_name, truncate_chars(c.content.trim(), 240)))
                .collect();
            if !lines.is_empty() {
                ctx_parts.push(format!("Recent task notes:\n{}", lines.join("\n")));
            }
        }
        let att_list = if is_feedback {
            &opts.attachments
        } else {
            &saved_task.attachments
        };
        if !att_list.is_empty() {
            let lines: Vec<String> = att_list
                .iter()
                .map(|a| format!("- {} ({}): `{}`", a.name, a.mime, a.path))
                .collect();
            ctx_parts.push(format!("Attachments:\n{}", lines.join("\n")));
        }
        ctx_parts.push(format!(
            "When you finish or hit a blocker, call TaskUpdate (task=\"{}\", status=\"in_review\" or \"blocked\", result_summary=\"...\") and optionally TaskComment. The system will automatically post a milestone card back to the channel.",
            saved_task.task_id
        ));

        let visible_body = opts
            .feedback_note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let desc = saved_task.description.trim();
                if desc.is_empty() {
                    saved_task.title.clone()
                } else {
                    desc.to_string()
                }
            });
        let prompt = format_task_message_envelope(
            if is_feedback { "comment" } else { "dispatch" },
            &saved_task.task_id,
            &ref_label,
            &saved_task.title,
            &visible_body,
            &ctx_parts.join("\n\n"),
        );

        let steered = reused_session && opts.steer_if_running && prev_running;
        let delivery = if steered {
            MessageDelivery::Steer
        } else {
            MessageDelivery::Queue
        };
        self.agent_ops
            .send(Op::SendMessage {
                session_id: session_id.clone(),
                content: prompt,
                files: Vec::new(),
                skills: Vec::new(),
                images: Vec::new(),
                permissions,
                delivery,
            })
            .await
            .map_err(|error| error.to_string())?;

        let notify_cid = (!saved_task.channel_id.is_empty()).then(|| saved_task.channel_id.clone());
        self.notify_updated(notify_cid);
        let _ = self.agent_ops.try_send(Op::ListSessions);

        let branch = worktree_status.as_ref().map(|s| s.worktree.branch.clone());
        let cwd_str = prepared_cwd.or_else(|| {
            (!target_cwd.as_os_str().is_empty())
                .then(|| target_cwd.to_string_lossy().to_string())
        });
        Ok(serde_json::json!({
            "dispatched": true,
            "task": saved_task,
            "session_id": session_id,
            "reused_session": reused_session,
            "steered": steered,
            "cwd": cwd_str,
            "branch": branch,
            "worktree_status": worktree_status,
        }))
    }

    /// Post-mutation hook invoked by `TaskCreate` / `TaskUpdate` tools: handles safe
    /// worktree cleanup on `Done`, emits channel milestone cards, posts downstream
    /// unlock notices, and auto-dispatches a dedicated background task session when a
    /// channel group-chat Bot creates or claims an `in_progress` task.
    pub async fn handle_task_tool_mutation(
        &self,
        mutation: pig_core::control_plane::TaskToolMutation,
    ) -> Result<Option<serde_json::Value>, String> {
        let data_dir = self.data_dir.clone();
        let tid = mutation.task_id.clone();
        let unlocked_ids = mutation.unlocked_task_ids.clone();
        let prev_status = mutation.prev_status;
        let (mut task, unlocked) = tokio::task::spawn_blocking(
            move || -> Result<(Option<Task>, Vec<Task>), String> {
                let store = Store::open(&data_dir)?;
                let Some(mut task) = store.get_task(&tid) else {
                    return Ok((None, Vec::new()));
                };
                if prev_status != Some(TaskStatus::Done)
                    && task.status == TaskStatus::Done
                    && let Some(wt_id) = task.worktree_id.clone()
                    && let Some(wt) = store.get_worktree(&wt_id)
                    && pig_core::worktree::cleanup_clean_worktree(&wt).unwrap_or(false)
                {
                    let _ = store.delete_worktree(&wt_id);
                    task.worktree_id = None;
                    let _ = store.upsert_task(&task);
                    let _ = store.add_task_comment(&pig_protocol::TaskComment {
                        comment_id: format!("tcmt_{}", uuid::Uuid::new_v4().simple()),
                        task_id: task.task_id.clone(),
                        channel_id: task.channel_id.clone(),
                        author_kind: TeamSenderKind::System,
                        author_id: "system".to_string(),
                        author_name: "System".to_string(),
                        content: format!(
                            "Accepted as done. Clean worktree removed; branch `{}` retained.",
                            wt.branch
                        ),
                        attachments: Vec::new(),
                        created_at_ms: now_ms(),
                    });
                    if let Some(refreshed) = store.get_task(&task.task_id) {
                        task = refreshed;
                    }
                }
                let unlocked: Vec<Task> = unlocked_ids
                    .iter()
                    .filter_map(|id| store.get_task(id))
                    .collect();
                Ok((Some(task), unlocked))
            },
        )
        .await
        .map_err(|error| error.to_string())??;

        let Some(current_task) = task.take() else {
            return Ok(None);
        };

        let mut dispatch_result: Option<serde_json::Value> = None;
        let mut latest_task = current_task.clone();

        if mutation.auto_dispatch
            && !current_task.channel_id.is_empty()
            && current_task.status == TaskStatus::InProgress
            && current_task.active_session_id.as_deref()
                != Some(mutation.caller_session_id.as_str())
        {
            let already_running = current_task
                .active_session_id
                .as_deref()
                .is_some_and(|sid| self.is_session_running(sid));
            if already_running && !mutation.force_dispatch {
                dispatch_result = Some(serde_json::json!({
                    "dispatched": false,
                    "already_running": true,
                    "session_id": current_task.active_session_id,
                    "hint": "This task is already running in its dedicated background execution session. Do not duplicate the work in the group chat.",
                }));
            } else {
                let mut res = self
                    .dispatch_task(TaskDispatchOptions {
                        task_id: current_task.task_id.clone(),
                        force_handoff: mutation.force_dispatch,
                        resume_existing_session: true,
                        feedback_note: None,
                        attachments: Vec::new(),
                        keep_status: true,
                        steer_if_running: false,
                        repo_path: None,
                        fallback_bot_id: mutation.caller_bot_id.clone(),
                        permissions: None,
                    })
                    .await?;
                if let Ok(updated) = serde_json::from_value::<Task>(res["task"].clone()) {
                    latest_task = updated;
                }
                if let Some(obj) = res.as_object_mut() {
                    obj.remove("task");
                    obj.insert(
                        "hint".to_string(),
                        serde_json::Value::String(
                            "Task has been dispatched to a dedicated background execution session (isolated from this group chat). Do NOT duplicate the implementation here — reply briefly confirming dispatch; milestone cards will post back to this channel automatically when ready for review or blocked."
                                .to_string(),
                        ),
                    );
                }
                dispatch_result = Some(res);
            }
        }

        self.emit_task_milestone_if_needed(mutation.prev_status, mutation.created, &latest_task)
            .await;

        if !unlocked.is_empty() && !latest_task.channel_id.is_empty() {
            let notice = format_unlocked_tasks_notice(&latest_task, &unlocked);
            self.append_system_notice(
                &latest_task.channel_id,
                latest_task.thread_id.as_deref(),
                &notice,
                0,
            )
            .await;
        }

        let notify_cid = (!latest_task.channel_id.is_empty()).then(|| latest_task.channel_id.clone());
        self.notify_updated(notify_cid);
        Ok(dispatch_result)
    }

    pub async fn list_task_comments(
        &self,
        task_id: String,
    ) -> Result<Vec<pig_protocol::TaskComment>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_task_comments(&task_id))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn add_task_comment(
        &self,
        task_id: String,
        content: String,
        attachments: Vec<pig_protocol::TaskAttachment>,
        notify_channel: bool,
        author_kind: TeamSenderKind,
    ) -> Result<pig_protocol::TaskComment, String> {
        let trimmed = content.trim().to_string();
        if trimmed.is_empty() && attachments.is_empty() {
            return Err("comment content or attachments cannot be empty".to_string());
        }
        let now = now_ms();
        let data_dir = self.data_dir.clone();
        let tid = task_id.clone();
        let content_copy = trimmed.clone();
        let att_copy = attachments.clone();
        let (author_id, author_name) = match author_kind {
            TeamSenderKind::System => ("system".to_string(), "System".to_string()),
            TeamSenderKind::Bot => ("bot".to_string(), "Bot".to_string()),
            TeamSenderKind::Human => ("user".to_string(), "User".to_string()),
        };
        let (task, saved) = tokio::task::spawn_blocking(
            move || -> Result<(Task, pig_protocol::TaskComment), String> {
                let store = Store::open(&data_dir)?;
                let task = store
                    .get_task(&tid)
                    .ok_or_else(|| format!("team task `{tid}` not found"))?;
                let comment = pig_protocol::TaskComment {
                    comment_id: format!("tcmt_{}", uuid::Uuid::new_v4().simple()),
                    task_id: task.task_id.clone(),
                    channel_id: task.channel_id.clone(),
                    author_kind,
                    author_id,
                    author_name,
                    content: content_copy,
                    attachments: att_copy,
                    created_at_ms: now,
                };
                let saved = store.add_task_comment(&comment)?;
                Ok((task, saved))
            },
        )
        .await
        .map_err(|error| error.to_string())??;

        let notify_cid = (!task.channel_id.is_empty()).then(|| task.channel_id.clone());
        self.notify_updated(notify_cid);

        if !task.channel_id.is_empty()
            && author_kind != TeamSenderKind::System
            && (notify_channel || trimmed.contains('@'))
        {
            let task_ref = if task.number > 0 {
                format!("#{}", task.number)
            } else {
                task.task_id.clone()
            };
            let mut forward = format!("[Task {task_ref}: {}]\n{}", task.title, trimmed);
            let mut pending_images = Vec::new();
            let mut file_lines = Vec::new();
            for att in &attachments {
                if att.kind == pig_protocol::TeamTaskAttachmentKind::Image
                    && pending_images.len() < 8
                {
                    if let Ok(bytes) = self.read_task_attachment_bytes(&att.path) {
                        pending_images.push(PendingImage {
                            bytes,
                            mime: att.mime.clone(),
                        });
                    }
                } else {
                    file_lines.push(format!("- {} ({}): `{}`", att.name, att.mime, att.path));
                }
            }
            if !file_lines.is_empty() {
                forward.push_str("\nAttachments:\n");
                forward.push_str(&file_lines.join("\n"));
            }
            let _ = self
                .send_human_message_with_options(
                    task.channel_id.clone(),
                    task.thread_id.clone(),
                    forward,
                    None,
                    pending_images,
                    false,
                )
                .await;
        }

        Ok(saved)
    }

    pub async fn delete_task_comment(&self, comment_id: String) -> Result<bool, String> {
        let data_dir = self.data_dir.clone();
        let deleted = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            store.delete_task_comment(&comment_id)
        })
        .await
        .map_err(|error| error.to_string())??;
        if deleted.is_some() {
            self.notify_updated(None);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub async fn upload_task_attachment(
        &self,
        name: String,
        mime: String,
        data_base64: String,
    ) -> Result<pig_protocol::TaskAttachment, String> {
        const MAX_ATTACHMENT_BYTES: usize = 32 * 1024 * 1024;
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let bytes = pig_utils::image::base64_decode(&data_base64)?;
            if bytes.is_empty() {
                return Err("attachment file is empty".to_string());
            }
            if bytes.len() > MAX_ATTACHMENT_BYTES {
                return Err(format!(
                    "attachment exceeds the 32 MiB limit ({} bytes)",
                    bytes.len()
                ));
            }
            write_task_attachment_bytes(&data_dir, &name, &mime, &bytes)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn import_task_attachment_path(
        &self,
        source_path: String,
    ) -> Result<pig_protocol::TaskAttachment, String> {
        const MAX_ATTACHMENT_BYTES: u64 = 32 * 1024 * 1024;
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let path = PathBuf::from(source_path.trim());
            let meta = std::fs::metadata(&path)
                .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
            if !meta.is_file() {
                return Err(format!("`{}` is not a file", path.display()));
            }
            if meta.len() == 0 {
                return Err("attachment file is empty".to_string());
            }
            if meta.len() > MAX_ATTACHMENT_BYTES {
                return Err(format!(
                    "attachment exceeds the 32 MiB limit ({} bytes)",
                    meta.len()
                ));
            }
            let bytes = std::fs::read(&path)
                .map_err(|error| format!("failed to read `{}`: {error}", path.display()))?;
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("attachment")
                .to_string();
            write_task_attachment_bytes(&data_dir, &name, "", &bytes)
        })
        .await
        .map_err(|error| error.to_string())?
    }

    fn read_task_attachment_bytes(&self, path: &str) -> Result<Vec<u8>, String> {
        let base = self.data_dir.join("task-attachments");
        let base_norm = pig_utils::paths::normalize_workspace_path(&base);
        let candidate = PathBuf::from(path);
        let cand_norm = pig_utils::paths::normalize_workspace_path(&candidate);
        if !cand_norm.starts_with(&base_norm) {
            return Err("attachment path must reside within task-attachments".to_string());
        }
        std::fs::read(&cand_norm).map_err(|error| format!("failed to read attachment: {error}"))
    }

    pub async fn read_task_attachment_data_url(
        &self,
        path: String,
        mime: Option<String>,
    ) -> Result<String, String> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let bytes = this.read_task_attachment_bytes(&path)?;
            let name = PathBuf::from(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .to_string();
            let resolved_mime = infer_attachment_mime(&name, mime.as_deref().unwrap_or(""));
            Ok(format!(
                "data:{resolved_mime};base64,{}",
                pig_utils::image::base64_encode(&bytes)
            ))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn inspect_memory(
        &self,
        channel_id: String,
    ) -> Result<pig_protocol::BotMemoryInspection, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            let channel = store
                .get_team_channel(&channel_id)
                .ok_or_else(|| format!("team channel `{channel_id}` not found"))?;
            let today = pig_core::memory::today();
            Ok(pig_core::memory::inspect_shared_memory(
                &data_dir,
                &channel.shared_memory_scope,
                &today,
            ))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn save_memory(
        &self,
        channel_id: String,
        path: String,
        content: String,
    ) -> Result<pig_core::memory::MemoryMaintenanceReport, String> {
        let data_dir = self.data_dir.clone();
        let cid = channel_id.clone();
        let report = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            let channel = store
                .get_team_channel(&cid)
                .ok_or_else(|| format!("team channel `{cid}` not found"))?;
            let today = pig_core::memory::today();
            pig_core::memory::save_shared_memory_file(
                &data_dir,
                &channel.shared_memory_scope,
                &path,
                &content,
                &today,
            )
        })
        .await
        .map_err(|error| error.to_string())??;
        self.notify_updated(Some(channel_id));
        Ok(report)
    }

    pub async fn delete_memory(
        &self,
        channel_id: String,
        path: String,
    ) -> Result<bool, String> {
        let data_dir = self.data_dir.clone();
        let cid = channel_id.clone();
        let deleted = tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            let channel = store
                .get_team_channel(&cid)
                .ok_or_else(|| format!("team channel `{cid}` not found"))?;
            pig_core::memory::delete_shared_memory_file(
                &data_dir,
                &channel.shared_memory_scope,
                &path,
            )
        })
        .await
        .map_err(|error| error.to_string())??;
        if deleted {
            self.notify_updated(Some(channel_id));
        }
        Ok(deleted)
    }

    pub async fn list_assignments(
        &self,
        channel_id: Option<String>,
        limit: usize,
    ) -> Result<Vec<Assignment>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_assignments(channel_id.as_deref(), limit))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn list_assignment_events(
        &self,
        assignment_id: String,
    ) -> Result<Vec<AssignmentEvent>, String> {
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&data_dir)?;
            Ok(store.list_assignment_events(&assignment_id))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    async fn stop_all_channel_threads(&self, channel_id: &str) -> Result<(), String> {
        let prefix = format!("{channel_id}::");
        let handles: Vec<Arc<ChannelRunnerHandle>> = self
            .runners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, v)| v.clone())
            .collect();
        for handle in handles {
            handle.cancel.store(true, Ordering::SeqCst);
            let active_sid = handle
                .active_session_id
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if let Some(session_id) = active_sid {
                let _ = self.agent_ops.send(Op::Interrupt { session_id }).await;
            }
        }
        Ok(())
    }

    /// Stop any active Bot turn / cascade running inside `(channel_id, thread_id)`.
    pub async fn stop_channel(&self, channel_id: String) -> Result<bool, String> {
        self.stop_channel_thread(channel_id, None).await
    }

    pub async fn stop_channel_thread(
        &self,
        channel_id: String,
        thread_id: Option<String>,
    ) -> Result<bool, String> {
        let normalized_thread = thread_id
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let key = room_key(&channel_id, normalized_thread.as_deref());
        let handle = self
            .runners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key)
            .cloned();
        let Some(handle) = handle else {
            return Ok(false);
        };
        handle.cancel.store(true, Ordering::SeqCst);
        let active_sid = handle
            .active_session_id
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(session_id) = active_sid {
            let _ = self.agent_ops.send(Op::Interrupt { session_id }).await;
        }
        self.emit_stream(TeamStreamUpdate {
            channel_id: channel_id.clone(),
            thread_id: normalized_thread,
            bot_id: String::new(),
            bot_name: String::new(),
            session_id: None,
            running: false,
            text: String::new(),
            tool_status: None,
            steps: Vec::new(),
            started_at_ms: None,
            queued_bots: Vec::new(),
            hop: 0,
        });
        self.notify_updated(Some(channel_id));
        Ok(true)
    }

    /// Synchronous convenience wrapper used by tests and control-plane callers that
    /// want to wait for the full cascade outcome.
    pub async fn send_human_message(
        &self,
        channel_id: String,
        content: String,
    ) -> Result<TeamSendOutcome, String> {
        self.send_human_message_with_options(channel_id, None, content, None, Vec::new(), true)
            .await
    }

    /// Post a human message into a multi-Bot `TeamChannel` (main room or a specific topic thread).
    ///
    /// When `wait == false` (the default for the Desktop UI), the human message is
    /// persisted and broadcast immediately and this method returns at once with
    /// `queued: true` so the composer never locks while Bots collaborate.
    pub async fn send_human_message_with_options(
        &self,
        channel_id: String,
        thread_id: Option<String>,
        content: String,
        reply_to_message_id: Option<String>,
        images: Vec<PendingImage>,
        wait: bool,
    ) -> Result<TeamSendOutcome, String> {
        let trimmed = content.trim().to_string();
        if trimmed.is_empty() && images.is_empty() {
            return Err("message content cannot be empty".to_string());
        }
        let normalized_thread = thread_id
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        let data_dir = self.data_dir.clone();
        let cid = channel_id.clone();
        let tid_lookup = normalized_thread.clone();
        let reply_lookup = reply_to_message_id.clone();
        let (channel, members, reply_bot_id, last_bot_question_id) = tokio::task::spawn_blocking(
            move || -> Result<(TeamChannel, Vec<BotProfile>, Option<String>, Option<String>), String> {
                let store = Store::open(&data_dir)?;
                let channel = store
                    .get_team_channel(&cid)
                    .ok_or_else(|| format!("team channel `{cid}` not found"))?;
                if let Some(tid) = tid_lookup.as_deref() {
                    let Some(thread) = store.get_team_thread(tid) else {
                        return Err(format!("team thread `{tid}` not found"));
                    };
                    if thread.channel_id != cid {
                        return Err(format!("team thread `{tid}` does not belong to `{cid}`"));
                    }
                }
                let all_bots = store.list_bots();
                let members: Vec<BotProfile> = channel
                    .member_bot_ids
                    .iter()
                    .filter_map(|id| all_bots.iter().find(|b| &b.bot_id == id).cloned())
                    .collect();
                if members.is_empty() {
                    return Err("team channel has no valid member bots".to_string());
                }
                pig_core::memory::ensure_shared_initialized(
                    &data_dir,
                    &channel.shared_memory_scope,
                );
                let reply_bot_id = reply_lookup
                    .as_deref()
                    .and_then(|mid| store.get_team_message(mid))
                    .filter(|m| {
                        m.channel_id == cid
                            && m.sender_kind == TeamSenderKind::Bot
                            && members.iter().any(|b| b.bot_id == m.sender_id)
                    })
                    .map(|m| m.sender_id);
                let recent = store.list_team_messages_in_thread(&cid, tid_lookup.as_deref(), 4);
                let last_bot_question_id = recent
                    .iter()
                    .rev()
                    .find(|m| m.sender_kind != TeamSenderKind::System)
                    .filter(|m| {
                        m.sender_kind == TeamSenderKind::Bot
                            && members.iter().any(|b| b.bot_id == m.sender_id)
                            && message_asks_question(&m.content)
                    })
                    .map(|m| m.sender_id.clone());
                Ok((channel, members, reply_bot_id, last_bot_question_id))
            },
        )
        .await
        .map_err(|error| error.to_string())??;

        let initial_mentions = parse_human_mentions(&trimmed, &members);
        let human_message = TeamMessage {
            message_id: format!("tmsg_{}", uuid::Uuid::new_v4().simple()),
            channel_id: channel.channel_id.clone(),
            thread_id: normalized_thread.clone(),
            sender_kind: TeamSenderKind::Human,
            sender_id: "user".to_string(),
            sender_name: "User".to_string(),
            content: trimmed.clone(),
            mentions: initial_mentions.clone(),
            reply_to_message_id,
            images: images.clone(),
            assignment_id: None,
            hop: 0,
            steps: Vec::new(),
            duration_ms: None,
            task_card: None,
            created_at_ms: now_ms(),
        };
        let persist_dir = self.data_dir.clone();
        let hm = human_message.clone();
        let auto_title_candidate = auto_thread_title(&trimmed);
        tokio::task::spawn_blocking(move || {
            let store = Store::open(&persist_dir)?;
            store.append_team_message(&hm)?;
            if let Some(tid) = hm.thread_id.as_deref()
                && !auto_title_candidate.is_empty()
                && let Some(mut thread) = store.get_team_thread(tid)
                && thread.title.trim().is_empty()
            {
                thread.title = auto_title_candidate;
                thread.updated_at_ms = hm.created_at_ms;
                let _ = store.upsert_team_thread(&thread);
            }
            Ok::<_, String>(())
        })
        .await
        .map_err(|error| error.to_string())??;
        self.notify_updated(Some(channel.channel_id.clone()));

        // A bare "stop" / "停止" stops the active collaboration immediately.
        if images.is_empty() && is_stop_command(&trimmed) {
            let stopped = self
                .stop_channel_thread(channel.channel_id.clone(), normalized_thread.clone())
                .await?;
            if stopped {
                self.append_system_notice(
                    &channel.channel_id,
                    normalized_thread.as_deref(),
                    "Stopped the active channel collaboration.",
                    0,
                )
                .await;
            }
            return Ok(TeamSendOutcome {
                human_message,
                bot_messages: Vec::new(),
                assignments: Vec::new(),
                halted_reason: stopped.then(|| "Stopped by user".to_string()),
                queued: false,
            });
        }

        // Route order:
        // 1. Explicit `@mentions` (including `@all` / `@everyone`)
        // 2. Quoted reply to a specific Bot's message
        // 3. Continuity: last non-system message was a Bot asking a question
        // 4. Channel Lead (`lead_bot_id`) -> first `control_plane` member -> first member
        let targets = if !initial_mentions.is_empty() {
            initial_mentions
        } else if let Some(bot_id) = reply_bot_id {
            vec![bot_id]
        } else if let Some(bot_id) = last_bot_question_id {
            vec![bot_id]
        } else {
            let lead = channel
                .lead_bot_id
                .as_deref()
                .and_then(|id| members.iter().find(|b| b.bot_id == id))
                .or_else(|| members.iter().find(|b| b.capabilities.control_plane))
                .unwrap_or(&members[0]);
            vec![lead.bot_id.clone()]
        };

        let (done_tx, done_rx) = if wait {
            let (tx, rx) = oneshot::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };

        let trigger = ChannelTrigger {
            thread_id: normalized_thread.clone(),
            human_message: human_message.clone(),
            targets,
            images,
            done_tx,
        };
        self.enqueue_trigger(channel.channel_id.clone(), normalized_thread, trigger);

        if let Some(rx) = done_rx {
            rx.await
                .map_err(|_| "channel runner terminated before completing".to_string())?
        } else {
            Ok(TeamSendOutcome {
                human_message,
                bot_messages: Vec::new(),
                assignments: Vec::new(),
                halted_reason: None,
                queued: true,
            })
        }
    }

    fn enqueue_trigger(
        &self,
        channel_id: String,
        thread_id: Option<String>,
        mut trigger: ChannelTrigger,
    ) {
        let key = room_key(&channel_id, thread_id.as_deref());
        let mut runners = self.runners.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = runners.get(&key) {
            match existing.tx.send(trigger) {
                Ok(()) => return,
                Err(returned) => {
                    trigger = returned.0;
                    runners.remove(&key);
                }
            }
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let active_session_id = Arc::new(Mutex::new(None));
        let handle = Arc::new(ChannelRunnerHandle {
            cancel: cancel.clone(),
            active_session_id: active_session_id.clone(),
            tx: tx.clone(),
        });
        let _ = tx.send(trigger);
        runners.insert(key.clone(), handle);
        drop(runners);

        let manager = self.clone();
        tokio::spawn(async move {
            manager
                .run_channel_actor(key, channel_id, rx, cancel, active_session_id)
                .await;
        });
    }

    async fn run_channel_actor(
        self,
        key: String,
        channel_id: String,
        mut rx: mpsc::UnboundedReceiver<ChannelTrigger>,
        cancel: Arc<AtomicBool>,
        active_session_id: Arc<Mutex<Option<String>>>,
    ) {
        while let Some(trigger) = rx.recv().await {
            cancel.store(false, Ordering::SeqCst);
            let outcome = self
                .execute_trigger(
                    &channel_id,
                    trigger.thread_id.as_deref(),
                    trigger.human_message,
                    trigger.targets,
                    trigger.images,
                    &cancel,
                    &active_session_id,
                )
                .await;
            if let Some(done_tx) = trigger.done_tx {
                let _ = done_tx.send(outcome);
            }
        }
        self.runners
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&key);
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_trigger(
        &self,
        channel_id: &str,
        thread_id: Option<&str>,
        human_message: TeamMessage,
        initial_targets: Vec<String>,
        initial_images: Vec<PendingImage>,
        cancel: &Arc<AtomicBool>,
        active_session_id: &Arc<Mutex<Option<String>>>,
    ) -> Result<TeamSendOutcome, String> {
        let data_dir = self.data_dir.clone();
        let cid = channel_id.to_string();
        let (channel, members) = tokio::task::spawn_blocking(
            move || -> Result<(TeamChannel, Vec<BotProfile>), String> {
                let store = Store::open(&data_dir)?;
                let channel = store
                    .get_team_channel(&cid)
                    .ok_or_else(|| format!("team channel `{cid}` not found"))?;
                let all_bots = store.list_bots();
                let members: Vec<BotProfile> = channel
                    .member_bot_ids
                    .iter()
                    .filter_map(|id| all_bots.iter().find(|b| &b.bot_id == id).cloned())
                    .collect();
                if members.is_empty() {
                    return Err("team channel has no valid member bots".to_string());
                }
                Ok((channel, members))
            },
        )
        .await
        .map_err(|error| error.to_string())??;

        let mut queue: VecDeque<(String, u32, Option<String>)> = VecDeque::new();
        for target in initial_targets {
            queue.push_back((target, 0, None));
        }

        let mut bot_messages = Vec::new();
        let mut assignments = Vec::new();
        let mut halted_reason: Option<String> = None;
        let mut executed_turns = 0u32;
        let mut auto_handoffs = 0u32;
        let mut speakers_in_trigger: Vec<String> = Vec::new();
        let mut first_images = Some(initial_images);

        while let Some((bot_id, hop, parent_assignment_id)) = queue.pop_front() {
            if cancel.load(Ordering::SeqCst) {
                halted_reason = Some("Stopped by user.".to_string());
                break;
            }
            if hop > channel.max_mention_hops {
                let reason = format!(
                    "Mention hop limit ({}) reached; paused for your review.",
                    channel.max_mention_hops
                );
                halted_reason = Some(reason.clone());
                self.append_system_notice(&channel.channel_id, thread_id, &reason, hop)
                    .await;
                break;
            }
            if executed_turns >= channel.max_turns_per_trigger {
                let reason = format!(
                    "Channel turn budget ({}) reached for this message; paused for your input.",
                    channel.max_turns_per_trigger
                );
                halted_reason = Some(reason.clone());
                self.append_system_notice(&channel.channel_id, thread_id, &reason, hop)
                    .await;
                break;
            }
            if hop > 0 && auto_handoffs >= MAX_AUTO_HANDOFFS_WITHOUT_HUMAN {
                let reason = "Paused automatic Bot handoffs so you can review or add context before continuing.".to_string();
                halted_reason = Some(reason.clone());
                self.append_system_notice(&channel.channel_id, thread_id, &reason, hop)
                    .await;
                break;
            }
            if hop > 0 && closes_mention_ring(&speakers_in_trigger, &bot_id) {
                let reason = "Detected a Bot-to-Bot mention loop; paused for your input.".to_string();
                halted_reason = Some(reason.clone());
                self.append_system_notice(&channel.channel_id, thread_id, &reason, hop)
                    .await;
                break;
            }
            let Some(bot) = members.iter().find(|b| b.bot_id == bot_id).cloned() else {
                continue;
            };
            executed_turns += 1;
            if hop > 0 {
                auto_handoffs += 1;
            }

            let images_for_turn = if hop == 0 {
                first_images.take().unwrap_or_default()
            } else {
                Vec::new()
            };

            let queued_bots: Vec<String> = queue.iter().map(|(id, _, _)| id.clone()).collect();
            let turn_result = self
                .run_member_turn(
                    &channel,
                    thread_id,
                    &members,
                    &bot,
                    hop,
                    queued_bots,
                    parent_assignment_id,
                    images_for_turn,
                    cancel,
                    active_session_id,
                )
                .await;

            // Always clear live stream indicator once this Bot settles.
            self.emit_stream(TeamStreamUpdate {
                channel_id: channel.channel_id.clone(),
                thread_id: thread_id.map(str::to_string),
                bot_id: bot.bot_id.clone(),
                bot_name: bot.name.clone(),
                session_id: None,
                running: false,
                text: String::new(),
                tool_status: None,
                steps: Vec::new(),
                started_at_ms: None,
                queued_bots: Vec::new(),
                hop,
            });

            let turn_output = match turn_result {
                Ok(output) => output,
                Err(error) => {
                    self.append_system_notice(
                        &channel.channel_id,
                        thread_id,
                        &format!("{} failed: {error}", bot.name),
                        hop,
                    )
                    .await;
                    continue;
                }
            };
            let assignment = turn_output.assignment;
            let assignment_id = assignment.assignment_id.clone();
            assignments.push(assignment.clone());
            speakers_in_trigger.push(bot.bot_id.clone());

            if assignment.status == AssignmentStatus::Failed {
                let err_detail = assignment
                    .error
                    .clone()
                    .unwrap_or_else(|| "turn failed".to_string());
                self.append_system_notice(
                    &channel.channel_id,
                    thread_id,
                    &format!("{} encountered an error: {err_detail}", bot.name),
                    hop,
                )
                .await;
                continue;
            }
            if assignment.status == AssignmentStatus::Cancelled {
                halted_reason = Some("Stopped by user.".to_string());
                break;
            }

            if let Some(reply_text) = turn_output.reply {
                let (redacted_reply, _) = pig_utils::redact::redact_memory_secrets(&reply_text);
                let task_updates = parse_task_updates(&redacted_reply);
                let clean_reply = strip_task_updates(&redacted_reply);
                if clean_reply.is_empty() && task_updates.is_empty() {
                    continue;
                }
                let next_mentions =
                    parse_bot_mentions(&clean_reply, &members, Some(&bot.bot_id));
                let created_ms = now_ms();
                let bot_msg = TeamMessage {
                    message_id: format!("tmsg_{}", uuid::Uuid::new_v4().simple()),
                    channel_id: channel.channel_id.clone(),
                    thread_id: thread_id.map(str::to_string),
                    sender_kind: TeamSenderKind::Bot,
                    sender_id: bot.bot_id.clone(),
                    sender_name: bot.name.clone(),
                    content: if clean_reply.is_empty() {
                        "Updated shared task status.".to_string()
                    } else {
                        clean_reply.clone()
                    },
                    mentions: next_mentions.clone(),
                    reply_to_message_id: None,
                    images: Vec::new(),
                    assignment_id: Some(assignment_id.clone()),
                    hop,
                    steps: turn_output.steps,
                    duration_ms: turn_output.duration_ms,
                    task_card: None,
                    created_at_ms: created_ms,
                };
                let store_dir = self.data_dir.clone();
                let bm = bot_msg.clone();
                let cid_copy = channel.channel_id.clone();
                let tid_copy = thread_id.map(str::to_string);
                let bot_id_copy = bot.bot_id.clone();
                let session_id_copy = assignment.target_session_id.clone();
                let fallback_transitions = tokio::task::spawn_blocking(move || {
                    let mut transitions: Vec<(TaskStatus, Task)> = Vec::new();
                    if let Ok(store) = Store::open(&store_dir) {
                        let _ = store.append_team_message(&bm);
                        if let Some(sid) = session_id_copy {
                            let _ = store.upsert_team_member_session_in_thread(
                                &cid_copy,
                                tid_copy.as_deref(),
                                &bot_id_copy,
                                &sid,
                                created_ms,
                            );
                        }
                        if !task_updates.is_empty() {
                            for upd in task_updates {
                                if let Some(mut task) =
                                    store.resolve_task(&cid_copy, &upd.task_id)
                                {
                                    let prev = task.status;
                                    task.status = upd.status;
                                    if let Some(summary) = upd.summary {
                                        task.result_summary = Some(summary);
                                    }
                                    task.updated_at_ms = now_ms();
                                    if let Ok(saved) = store.upsert_task(&task) {
                                        transitions.push((prev, saved));
                                    }
                                }
                            }
                        }
                    }
                    transitions
                })
                .await
                .unwrap_or_default();
                for (prev, saved) in fallback_transitions {
                    self.emit_task_milestone_if_needed(Some(prev), false, &saved)
                        .await;
                }
                self.notify_updated(Some(channel.channel_id.clone()));
                bot_messages.push(bot_msg);

                // Do not auto-cascade if the Bot explicitly asked the human a blocking question
                // or if this turn was cancelled.
                if !cancel.load(Ordering::SeqCst) {
                    for next_bot in next_mentions {
                        if !queue.iter().any(|(id, _, _)| id == &next_bot) {
                            queue.push_back((next_bot, hop + 1, Some(assignment_id.clone())));
                        }
                    }
                }
            }
        }

        self.notify_updated(Some(channel.channel_id.clone()));
        Ok(TeamSendOutcome {
            human_message,
            bot_messages,
            assignments,
            halted_reason,
            queued: false,
        })
    }

    async fn append_system_notice(
        &self,
        channel_id: &str,
        thread_id: Option<&str>,
        text: &str,
        hop: u32,
    ) {
        let msg = TeamMessage {
            message_id: format!("tmsg_{}", uuid::Uuid::new_v4().simple()),
            channel_id: channel_id.to_string(),
            thread_id: thread_id.map(str::to_string),
            sender_kind: TeamSenderKind::System,
            sender_id: "system".to_string(),
            sender_name: "System".to_string(),
            content: text.to_string(),
            mentions: Vec::new(),
            reply_to_message_id: None,
            images: Vec::new(),
            assignment_id: None,
            hop,
            steps: Vec::new(),
            duration_ms: None,
            task_card: None,
            created_at_ms: now_ms(),
        };
        let data_dir = self.data_dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(store) = Store::open(&data_dir) {
                let _ = store.append_team_message(&msg);
            }
        })
        .await;
        self.notify_updated(Some(channel_id.to_string()));
    }

    /// Ensure a persistent, isolated `(channel_id, thread_id, bot_id)` session exists and return
    /// `(session_id, last_seen_ms)`.
    async fn ensure_member_session(
        &self,
        channel: &TeamChannel,
        thread_id: Option<&str>,
        bot: &BotProfile,
    ) -> Result<(String, u64), String> {
        let bound_ws = channel
            .workspaces
            .iter()
            .find(|w| !w.cwd.trim().is_empty())
            .cloned();
        let desired_cwd = bound_ws.as_ref().map(|w| PathBuf::from(&w.cwd));
        let desired_remote = bound_ws
            .as_ref()
            .and_then(|w| w.device_id.as_deref())
            .filter(|d| !d.is_empty() && *d != "local")
            .map(str::to_string);

        // Check if we already have a persistent session for this (channel, thread, bot) tuple.
        let existing = {
            let dir = self.data_dir.clone();
            let cid = channel.channel_id.clone();
            let tid = thread_id.map(str::to_string);
            let bid = bot.bot_id.clone();
            tokio::task::spawn_blocking(move || -> Option<(String, u64, PathBuf, Option<String>)> {
                let store = Store::open(&dir).ok()?;
                let (sid, last_seen_ms) =
                    store.get_team_member_session_in_thread(&cid, tid.as_deref(), &bid)?;
                let meta = store.get_session(&sid)?;
                if meta.archived {
                    return None;
                }
                Some((sid, last_seen_ms, meta.cwd, meta.remote_device_id))
            })
            .await
            .ok()
            .flatten()
        };

        if let Some((sid, last_seen_ms, current_cwd, current_remote)) = existing {
            // Re-open the session in core Manager in case daemon restarted since last turn.
            let mut rx = self.events.subscribe();
            let _ = self
                .agent_ops
                .send(Op::OpenSession {
                    session_id: sid.clone(),
                })
                .await;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Ok(Event::SessionConfigured { session_id, .. })) if session_id == sid => {
                        break;
                    }
                    Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    _ => break,
                }
            }
            // If the channel's bound workspace changed (including removing the last workspace),
            // dynamically update the member session binding.
            let (target_cwd, target_remote) = match &desired_cwd {
                Some(new_cwd) => (
                    pig_utils::paths::normalize_workspace_path_for(
                        new_cwd,
                        desired_remote.as_deref(),
                    ),
                    desired_remote.clone(),
                ),
                None => (
                    pig_core::bots::resolve_bot_default_cwd(&self.data_dir, bot),
                    None,
                ),
            };
            if current_cwd != target_cwd || current_remote != target_remote {
                let _ = self
                    .agent_ops
                    .send(Op::BindSessionWorkspace {
                        session_id: sid.clone(),
                        cwd: Some(target_cwd),
                        remote_device_id: target_remote,
                    })
                    .await;
            }
            return Ok((sid, last_seen_ms));
        }

        // Cold start: create a dedicated persistent session tagged with `channel_id`.
        let global = false;
        let session_id = {
            let _guard = self.creating_session.lock().await;
            let mut rx = self.events.subscribe();
            self.agent_ops
                .send(Op::NewSession {
                    cwd: desired_cwd.unwrap_or_default(),
                    provider_id: bot.provider_id.clone(),
                    model_id: bot.model_id.clone(),
                    reasoning_level: bot.reasoning_level.clone(),
                    permissions: Some(ExecMode::Auto.permissions()),
                    plan_enabled: Some(false),
                    bot_id: Some(bot.bot_id.clone()),
                    global,
                    remote_device_id: desired_remote,
                    worktree: false,
                    channel_id: Some(channel.channel_id.clone()),
                })
                .await
                .map_err(|error| error.to_string())?;
            let deadline = tokio::time::Instant::now() + SESSION_CREATE_TIMEOUT;
            loop {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err("timed out creating team member session".to_string());
                }
                match tokio::time::timeout(remaining, rx.recv()).await {
                    Ok(Ok(Event::SessionConfigured {
                        session_id,
                        channel_id: Some(cid),
                        ..
                    })) if cid == channel.channel_id => break session_id,
                    Ok(Ok(Event::SessionConfigured {
                        session_id,
                        channel_id: None,
                        bot_id: Some(bid),
                        ..
                    })) if bid == bot.bot_id => break session_id,
                    Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                    Ok(Err(broadcast::error::RecvError::Closed)) => {
                        return Err("daemon event stream closed".to_string());
                    }
                    Err(_) => return Err("timed out creating team member session".to_string()),
                }
            }
        };

        let dir = self.data_dir.clone();
        let cid = channel.channel_id.clone();
        let tid = thread_id.map(str::to_string);
        let bid = bot.bot_id.clone();
        let sid_copy = session_id.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(store) = Store::open(&dir) {
                let _ = store.upsert_team_member_session_in_thread(
                    &cid,
                    tid.as_deref(),
                    &bid,
                    &sid_copy,
                    0,
                );
            }
        })
        .await;

        Ok((session_id, 0))
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_member_turn(
        &self,
        channel: &TeamChannel,
        thread_id: Option<&str>,
        members: &[BotProfile],
        bot: &BotProfile,
        hop: u32,
        queued_bots: Vec<String>,
        parent_assignment_id: Option<String>,
        images: Vec<PendingImage>,
        cancel: &Arc<AtomicBool>,
        active_session_id: &Arc<Mutex<Option<String>>>,
    ) -> Result<MemberTurnOutput, String> {
        let now = now_ms();
        let assignment_id = format!("asg_{}", uuid::Uuid::new_v4().simple());

        let (session_id, last_seen_ms) = self.ensure_member_session(channel, thread_id, bot).await?;

        // Gather either the cold-start window (last 25 messages) or incremental delta
        // since this Bot's last turn in this topic room.
        let (messages_for_prompt, tasks, latest_msg_ms, is_delta) = {
            let data_dir = self.data_dir.clone();
            let cid = channel.channel_id.clone();
            let tid = thread_id.map(str::to_string);
            let bid = bot.bot_id.clone();
            tokio::task::spawn_blocking(move || {
                let Ok(store) = Store::open(&data_dir) else {
                    return (Vec::new(), Vec::new(), 0u64, false);
                };
                let all_recent = store.list_team_messages_in_thread(&cid, tid.as_deref(), 30);
                let latest = all_recent.last().map(|m| m.created_at_ms).unwrap_or(0);
                let tasks = store.list_tasks(&cid);
                if last_seen_ms == 0 {
                    let window: Vec<TeamMessage> = all_recent
                        .into_iter()
                        .rev()
                        .take(25)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    (window, tasks, latest, false)
                } else {
                    let delta: Vec<TeamMessage> = all_recent
                        .into_iter()
                        .filter(|m| {
                            m.created_at_ms > last_seen_ms
                                && !(m.sender_kind == TeamSenderKind::Bot && m.sender_id == bid)
                        })
                        .collect();
                    (delta, tasks, latest, true)
                }
            })
            .await
            .unwrap_or_default()
        };

        let prompt = build_channel_member_prompt(
            channel,
            members,
            bot,
            hop,
            &messages_for_prompt,
            &tasks,
            &pig_core::memory::shared_memory_dir(&self.data_dir, &channel.shared_memory_scope),
            is_delta,
        );

        let initial = Assignment {
            assignment_id: assignment_id.clone(),
            kind: AssignmentKind::ChannelMemberTurn,
            parent_assignment_id,
            channel_id: Some(channel.channel_id.clone()),
            device_id: None,
            target_session_id: Some(session_id.clone()),
            source_bot_id: None,
            target_bot_id: Some(bot.bot_id.clone()),
            prompt: prompt.clone(),
            status: AssignmentStatus::Queued,
            depth: 0,
            hop,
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
        {
            let dir = self.data_dir.clone();
            let init = initial.clone();
            let aid = assignment_id.clone();
            let sid = session_id.clone();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let mut store = Store::open(&dir)?;
                store.create_assignment(&init, "Queued channel member turn")?;
                let _ = store.transition_assignment(
                    &aid,
                    AssignmentStatus::Running,
                    now_ms(),
                    "Started channel member turn",
                    |a| a.target_session_id = Some(sid),
                );
                Ok(())
            })
            .await
            .map_err(|error| error.to_string())??;
        }

        *active_session_id.lock().unwrap_or_else(|p| p.into_inner()) = Some(session_id.clone());
        let stream_thread_id = thread_id.map(str::to_string);
        let turn_started = Instant::now();
        let turn_started_ms = now_ms();
        let make_stream = |text: String,
                           tool_status: Option<String>,
                           steps: Vec<TeamActivityStep>| TeamStreamUpdate {
            channel_id: channel.channel_id.clone(),
            thread_id: stream_thread_id.clone(),
            bot_id: bot.bot_id.clone(),
            bot_name: bot.name.clone(),
            session_id: Some(session_id.clone()),
            running: true,
            text,
            tool_status,
            steps,
            started_at_ms: Some(turn_started_ms),
            queued_bots: queued_bots.clone(),
            hop,
        };
        self.emit_stream(make_stream(String::new(), None, Vec::new()));

        let mut rx = self.events.subscribe();
        self.agent_ops
            .send(Op::SendMessage {
                session_id: session_id.clone(),
                content: prompt,
                files: Vec::new(),
                skills: Vec::new(),
                images,
                permissions: ExecMode::Auto.permissions(),
                delivery: MessageDelivery::Queue,
            })
            .await
            .map_err(|error| error.to_string())?;

        let mut stall_guard = StallGuard::new(self.limits);
        let turn_deadline = tokio::time::Instant::now() + MEMBER_TURN_TIMEOUT;
        let mut pending_approval: Option<(String, tokio::time::Instant)> = None;
        let mut reply_text = String::new();
        let mut live_text = String::new();
        let mut steps: Vec<TeamActivityStep> = Vec::new();
        let mut step_starts: HashMap<String, Instant> = HashMap::new();
        let mut active_reasoning_id: Option<String> = None;
        let mut current_tool: Option<String> = None;
        let mut last_stream_emit = Instant::now() - Duration::from_secs(1);
        let final_status: AssignmentStatus;
        let mut final_error: Option<String> = None;
        let mut turn_duration_ms: Option<u64> = None;

        loop {
            if cancel.load(Ordering::SeqCst) {
                let _ = self
                    .agent_ops
                    .send(Op::Interrupt {
                        session_id: session_id.clone(),
                    })
                    .await;
                final_status = AssignmentStatus::Cancelled;
                break;
            }
            let next_deadline = match &pending_approval {
                Some((_, appr_dl)) => (*appr_dl).min(turn_deadline),
                None => turn_deadline,
            };
            let sleep = tokio::time::sleep_until(next_deadline);
            tokio::pin!(sleep);
            tokio::select! {
                _ = &mut sleep => {
                    if let Some((request_id, _)) = pending_approval.take() {
                        let _ = self.agent_ops.send(Op::ApprovalReply {
                            request_id,
                            decision: ApprovalDecision::Reject,
                            feedback: Some("Team member approval timed out without human confirmation.".to_string()),
                        }).await;
                        final_error = Some("Approval timed out without human confirmation".to_string());
                    } else {
                        final_error = Some("Channel member turn timed out".to_string());
                    }
                    let _ = self.agent_ops.send(Op::Interrupt { session_id: session_id.clone() }).await;
                    final_status = AssignmentStatus::Failed;
                    break;
                }
                recv = rx.recv() => {
                    let event = match recv {
                        Ok(ev) => ev,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            final_status = AssignmentStatus::Failed;
                            final_error = Some("Daemon event stream closed".to_string());
                            break;
                        }
                    };
                    match event {
                        Event::ReasoningDelta { session_id: sid, item_id, delta } if sid == session_id => {
                            let is_new = active_reasoning_id.as_deref() != Some(item_id.as_str());
                            if is_new {
                                finalize_active_reasoning(&mut steps, &mut active_reasoning_id, &step_starts);
                                if steps.len() < MAX_TEAM_STEPS {
                                    step_starts.insert(item_id.clone(), Instant::now());
                                    steps.push(TeamActivityStep {
                                        id: item_id.clone(),
                                        kind: TeamStepKind::Reasoning,
                                        tool: String::new(),
                                        summary: String::new(),
                                        detail: String::new(),
                                        output: String::new(),
                                        status: TeamStepStatus::Running,
                                        duration_ms: None,
                                        approval_pending: false,
                                    });
                                    active_reasoning_id = Some(item_id.clone());
                                }
                            }
                            if let Some(step) = steps.iter_mut().rev().find(|s| s.id == item_id) {
                                append_capped(&mut step.detail, &delta, MAX_REASONING_CHARS);
                            }
                            if is_new || last_stream_emit.elapsed() >= Duration::from_millis(STREAM_THROTTLE_MS) {
                                last_stream_emit = Instant::now();
                                self.emit_stream(make_stream(
                                    live_text.clone(),
                                    current_tool.clone(),
                                    steps.clone(),
                                ));
                            }
                        }
                        Event::TextDelta { session_id: sid, delta, .. } if sid == session_id => {
                            finalize_active_reasoning(&mut steps, &mut active_reasoning_id, &step_starts);
                            live_text.push_str(&delta);
                            if last_stream_emit.elapsed() >= Duration::from_millis(STREAM_THROTTLE_MS) {
                                last_stream_emit = Instant::now();
                                self.emit_stream(make_stream(
                                    live_text.clone(),
                                    current_tool.clone(),
                                    steps.clone(),
                                ));
                            }
                        }
                        Event::ToolCallBegin { session_id: sid, item_id, tool, input_summary, detail } if sid == session_id => {
                            finalize_active_reasoning(&mut steps, &mut active_reasoning_id, &step_starts);
                            let clean_summary = truncate_chars(input_summary.trim(), MAX_TOOL_SUMMARY_CHARS);
                            let clean_detail = truncate_chars(detail.trim(), MAX_TOOL_DETAIL_CHARS);
                            if let Some(existing) = steps.iter_mut().rev().find(|s| s.id == item_id) {
                                existing.tool = tool.clone();
                                existing.summary = clean_summary;
                                existing.detail = clean_detail;
                                existing.status = TeamStepStatus::Running;
                            } else if steps.len() < MAX_TEAM_STEPS {
                                step_starts.insert(item_id.clone(), Instant::now());
                                steps.push(TeamActivityStep {
                                    id: item_id,
                                    kind: TeamStepKind::Tool,
                                    tool: tool.clone(),
                                    summary: clean_summary,
                                    detail: clean_detail,
                                    output: String::new(),
                                    status: TeamStepStatus::Running,
                                    duration_ms: None,
                                    approval_pending: false,
                                });
                            }
                            current_tool = active_tool_status(&steps);
                            last_stream_emit = Instant::now();
                            self.emit_stream(make_stream(
                                live_text.clone(),
                                current_tool.clone(),
                                steps.clone(),
                            ));
                            if is_external_side_effect(&tool, &detail) {
                                let dir = self.data_dir.clone();
                                let aid = assignment_id.clone();
                                let note = format!("{tool}: {detail}");
                                let _ = tokio::task::spawn_blocking(move || {
                                    if let Ok(mut store) = Store::open(&dir) {
                                        let _ = store.mark_assignment_external_side_effect(&aid, now_ms(), &note);
                                    }
                                }).await;
                            }
                        }
                        Event::ToolOutputDelta { session_id: sid, item_id, delta } if sid == session_id => {
                            if let Some(step) = steps.iter_mut().rev().find(|s| s.id == item_id) {
                                append_capped(&mut step.output, &delta, MAX_TOOL_OUTPUT_CHARS);
                                if last_stream_emit.elapsed() >= Duration::from_millis(STREAM_THROTTLE_MS) {
                                    last_stream_emit = Instant::now();
                                    self.emit_stream(make_stream(
                                        live_text.clone(),
                                        current_tool.clone(),
                                        steps.clone(),
                                    ));
                                }
                            }
                        }
                        Event::ToolCallEnd { session_id: sid, item_id, is_error, stopped, output, .. } if sid == session_id => {
                            let mut finished_tool = String::new();
                            if let Some(step) = steps.iter_mut().rev().find(|s| s.id == item_id) {
                                finished_tool = step.tool.clone();
                                step.status = if is_error || stopped {
                                    TeamStepStatus::Error
                                } else {
                                    TeamStepStatus::Done
                                };
                                step.approval_pending = false;
                                step.duration_ms = step_starts
                                    .get(&item_id)
                                    .map(|started| started.elapsed().as_millis() as u64);
                                step.output = truncate_chars(output.trim_end(), MAX_TOOL_OUTPUT_CHARS);
                            }
                            current_tool = active_tool_status(&steps);
                            last_stream_emit = Instant::now();
                            self.emit_stream(make_stream(
                                live_text.clone(),
                                current_tool.clone(),
                                steps.clone(),
                            ));
                            if !is_error
                                && !stopped
                                && matches!(
                                    finished_tool.as_str(),
                                    "TaskCreate" | "TaskUpdate" | "TaskComment"
                                )
                            {
                                self.notify_updated(Some(channel.channel_id.clone()));
                            }
                            if is_error {
                                if let Err(reason) = stall_guard.record_tool_error("tool", &output) {
                                    let _ = self.agent_ops.send(Op::Interrupt { session_id: session_id.clone() }).await;
                                    final_status = AssignmentStatus::Failed;
                                    final_error = Some(reason);
                                    break;
                                }
                            } else {
                                stall_guard.record_tool_success();
                            }
                        }
                        Event::ApprovalRequested { session_id: sid, request_id, tool, .. } if sid == session_id => {
                            pending_approval = Some((request_id, tokio::time::Instant::now() + MEMBER_APPROVAL_TIMEOUT));
                            if let Some(step) = steps
                                .iter_mut()
                                .rev()
                                .find(|s| s.kind == TeamStepKind::Tool && s.status == TeamStepStatus::Running && s.tool == tool)
                            {
                                step.approval_pending = true;
                            }
                            current_tool = active_tool_status(&steps).or_else(|| Some(format!("Waiting for approval: {tool}")));
                            last_stream_emit = Instant::now();
                            self.emit_stream(make_stream(
                                live_text.clone(),
                                current_tool.clone(),
                                steps.clone(),
                            ));
                            let dir = self.data_dir.clone();
                            let aid = assignment_id.clone();
                            let detail = format!("Waiting for human approval on tool `{tool}`");
                            let _ = tokio::task::spawn_blocking(move || {
                                if let Ok(mut store) = Store::open(&dir) {
                                    let _ = store.transition_assignment(&aid, AssignmentStatus::NeedsInput, now_ms(), &detail, |_| {});
                                }
                            }).await;
                        }
                        Event::ApprovalResolved { session_id: sid, request_id } if sid == session_id => {
                            if pending_approval.as_ref().is_some_and(|(id, _)| id == &request_id) {
                                pending_approval = None;
                                for step in steps.iter_mut() {
                                    step.approval_pending = false;
                                }
                                current_tool = active_tool_status(&steps);
                                last_stream_emit = Instant::now();
                                self.emit_stream(make_stream(
                                    live_text.clone(),
                                    current_tool.clone(),
                                    steps.clone(),
                                ));
                                let dir = self.data_dir.clone();
                                let aid = assignment_id.clone();
                                let _ = tokio::task::spawn_blocking(move || {
                                    if let Ok(mut store) = Store::open(&dir) {
                                        let _ = store.transition_assignment(&aid, AssignmentStatus::Running, now_ms(), "Approval resolved by user", |_| {});
                                    }
                                }).await;
                            }
                        }
                        Event::TextDone { session_id: sid, full_text, .. } if sid == session_id => {
                            finalize_active_reasoning(&mut steps, &mut active_reasoning_id, &step_starts);
                            if !reply_text.is_empty() {
                                reply_text.push('\n');
                            }
                            reply_text.push_str(&full_text);
                            live_text = reply_text.clone();
                        }
                        Event::TurnComplete { session_id: sid, duration_ms, .. } if sid == session_id => {
                            finalize_active_reasoning(&mut steps, &mut active_reasoning_id, &step_starts);
                            let elapsed = turn_started.elapsed().as_millis() as u64;
                            turn_duration_ms = Some(if duration_ms > 0 { duration_ms } else { elapsed });
                            final_status = AssignmentStatus::Completed;
                            break;
                        }
                        Event::TurnAborted { session_id: sid, .. } if sid == session_id => {
                            finalize_active_reasoning(&mut steps, &mut active_reasoning_id, &step_starts);
                            final_status = AssignmentStatus::Cancelled;
                            break;
                        }
                        Event::Error { session_id: Some(sid), error, .. } if sid == session_id => {
                            finalize_active_reasoning(&mut steps, &mut active_reasoning_id, &step_starts);
                            final_status = AssignmentStatus::Failed;
                            final_error = Some(format!("{error:?}"));
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        // Settle any unfinished steps cleanly before persisting.
        finalize_active_reasoning(&mut steps, &mut active_reasoning_id, &step_starts);
        for step in steps.iter_mut() {
            if step.status == TeamStepStatus::Running {
                step.status = if final_status == AssignmentStatus::Completed {
                    TeamStepStatus::Done
                } else {
                    TeamStepStatus::Error
                };
                step.approval_pending = false;
                if step.duration_ms.is_none() {
                    step.duration_ms = step_starts
                        .get(&step.id)
                        .map(|started| started.elapsed().as_millis() as u64);
                }
            }
        }
        redact_activity_steps(&mut steps);
        let resolved_duration = turn_duration_ms.or_else(|| {
            let elapsed = turn_started.elapsed().as_millis() as u64;
            (elapsed > 0).then_some(elapsed)
        });

        *active_session_id.lock().unwrap_or_else(|p| p.into_inner()) = None;

        // Update delta cursor so even an empty/error turn does not re-inject old messages.
        if latest_msg_ms > last_seen_ms {
            let dir = self.data_dir.clone();
            let cid = channel.channel_id.clone();
            let tid = thread_id.map(str::to_string);
            let bid = bot.bot_id.clone();
            let sid = session_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(store) = Store::open(&dir) {
                    let _ = store.upsert_team_member_session_in_thread(
                        &cid,
                        tid.as_deref(),
                        &bid,
                        &sid,
                        latest_msg_ms,
                    );
                }
            })
            .await;
        }

        let dir = self.data_dir.clone();
        let aid = assignment_id.clone();
        let summary_copy: String = reply_text.chars().take(1000).collect();
        let err_copy = final_error.clone();
        let final_assignment = tokio::task::spawn_blocking(move || -> Result<Assignment, String> {
            let mut store = Store::open(&dir)?;
            let detail = err_copy
                .clone()
                .unwrap_or_else(|| format!("Turn finished ({final_status:?})"));
            store.transition_assignment(&aid, final_status, now_ms(), &detail, |a| {
                a.summary = summary_copy;
                a.error = err_copy;
            })
        })
        .await
        .map_err(|error| error.to_string())??;

        let reply_opt = (final_status == AssignmentStatus::Completed && !reply_text.trim().is_empty())
            .then_some(reply_text);
        Ok(MemberTurnOutput {
            assignment: final_assignment,
            reply: reply_opt,
            steps,
            duration_ms: resolved_duration,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn build_channel_member_prompt(
    channel: &TeamChannel,
    members: &[BotProfile],
    bot: &BotProfile,
    hop: u32,
    messages: &[TeamMessage],
    tasks: &[Task],
    shared_memory_path: &std::path::Path,
    is_delta: bool,
) -> String {
    let lead_id = channel.lead_bot_id.as_deref().unwrap_or("");
    let roster: Vec<String> = members
        .iter()
        .map(|m| {
            if m.bot_id == lead_id {
                format!("{} (id: {}, Lead)", m.name, m.bot_id)
            } else {
                format!("{} (id: {})", m.name, m.bot_id)
            }
        })
        .collect();
    let workspaces_line = if channel.workspaces.is_empty() {
        "none bound yet".to_string()
    } else {
        channel
            .workspaces
            .iter()
            .map(|w| w.cwd.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };

    let mut out = format!(
        "[Team Channel: {} (`{}`) | You are: {} (id: `{}`) | Handoff hop: {}/{}]\n\
         Members: {}\n\
         Channel workspaces: {}\n\
         Shared team memory dir: `{}` (use `MemoryUpdate` / `MemorySearch` with `scope=\"shared\"` to record durable cross-bot decisions)\n\
         Collaboration rules:\n\
         - Reply concisely in Markdown directly to the channel.\n\
         - IMPORTANT about `@mentions`: writing `@bot_id` or `@Name` immediately wakes that teammate for another turn. When you merely reference a colleague in prose (e.g. 'as Architect noted'), write their plain name WITHOUT `@`.\n\
         - Only write `@bot_id` when you are explicitly handing off an immediate, actionable next step to them right now (never mention yourself).\n\
         - If you are blocked waiting for information or a decision from the user (e.g. missing repo path or confirmation), ask the user directly and DO NOT `@mention` any colleague.\n\
         - Shared Task Board tools: use `TaskList`, `TaskCreate`, `TaskUpdate`, and `TaskComment` to inspect, create, claim/assign, link prerequisites (`depends_on`), post comments, and update channel tasks by `#number` or `task_id`.\n\
         - Group Chat vs Task Board routing (self-check before starting work):\n\
           * Keep directly in group chat: reading files, answering questions, design discussion, decisions, or 1-2 quick read-only checks.\n\
           * Route to a background Task Session (call `TaskCreate` with `status=\"in_progress\"`, `assignee_bot_id`, and `execution_mode=\"worktree\"` for Git repo edits; or claim an existing task via `TaskUpdate(..., claim=true)` / `status=\"in_progress\"`) whenever ANY of these holds:\n\
             1. Modifying repository code files;\n\
             2. Running builds or tests;\n\
             3. Deliverables require human Diff review or acceptance;\n\
             4. Multi-round tool work that would clutter the group chat.\n\
           * Exception: if the user explicitly asks for a quick small edit directly in chat without creating a task, respect their request.\n\
           * When `TaskCreate` / `TaskUpdate` returns `\"dispatched\": true`, a dedicated background task session is already running — DO NOT duplicate the implementation here in group chat; simply reply briefly confirming dispatch. Milestone cards will automatically post back to this channel on `created`, `in_review`, `blocked`, and `done`.\n\
         - When an implementation task is finished and ready for user/lead verification, mark it `in_review` with a concise `result_summary` (use `done` once verified).\n\
         - Fallback (if tools are unavailable): standalone line `[TASK_UPDATE: id=<#N or task_id> status=<todo|in_progress|in_review|blocked|done|cancelled> summary=<brief result>]`.\n",
        channel.name,
        channel.channel_id,
        bot.name,
        bot.bot_id,
        hop,
        channel.max_mention_hops,
        roster.join(", "),
        workspaces_line,
        shared_memory_path.display(),
    );

    if !tasks.is_empty() {
        out.push_str("\n## Shared Task Board\n");
        for task in tasks.iter().take(25) {
            let num = if task.number > 0 {
                format!("#{} ", task.number)
            } else {
                String::new()
            };
            let deps_str = if task.depends_on.is_empty() {
                String::new()
            } else {
                let labels: Vec<String> = task
                    .depends_on
                    .iter()
                    .map(|dep_id| {
                        tasks
                            .iter()
                            .find(|t| t.task_id == *dep_id)
                            .map(|t| {
                                if t.number > 0 {
                                    format!("#{}", t.number)
                                } else {
                                    t.task_id.clone()
                                }
                            })
                            .unwrap_or_else(|| dep_id.clone())
                    })
                    .collect();
                format!(" | depends_on: {}", labels.join(", "))
            };
            out.push_str(&format!(
                "- [{}] {}`{}`: {} (assignee: {}{})\n",
                team_task_status_label(task.status),
                num,
                task.task_id,
                task.title,
                task.assignee_bot_id.as_deref().unwrap_or("unassigned"),
                deps_str,
            ));
        }
    }

    if is_delta {
        out.push_str("\n## New Channel Messages Since Your Last Turn\n");
    } else {
        out.push_str("\n## Recent Channel Messages\n");
    }
    if messages.is_empty() {
        out.push_str("(No new messages since your last turn.)\n");
    } else {
        for msg in messages {
            out.push_str(&format!("[{}]: {}\n", msg.sender_name, msg.content));
        }
    }
    out.push_str("\nPlease contribute your response now.");
    out
}

fn team_task_status_label(status: pig_protocol::TaskStatus) -> &'static str {
    match status {
        pig_protocol::TaskStatus::Todo => "todo",
        pig_protocol::TaskStatus::InProgress => "in_progress",
        pig_protocol::TaskStatus::InReview => "in_review",
        pig_protocol::TaskStatus::Blocked => "blocked",
        pig_protocol::TaskStatus::Done => "done",
        pig_protocol::TaskStatus::Cancelled => "cancelled",
    }
}

fn format_unlocked_tasks_notice(source: &Task, unlocked: &[Task]) -> String {
    let source_ref = if source.number > 0 {
        format!("#{}", source.number)
    } else {
        source.task_id.clone()
    };
    let status_label = team_task_status_label(source.status);
    let items: Vec<String> = unlocked
        .iter()
        .map(|t| {
            let num = if t.number > 0 {
                format!("#{}", t.number)
            } else {
                t.task_id.clone()
            };
            match t.assignee_bot_id.as_deref() {
                Some(bot_id) if !bot_id.is_empty() => format!("{num} {} (@{bot_id})", t.title),
                _ => format!("{num} {}", t.title),
            }
        })
        .collect();
    format!(
        "Task {source_ref} ({}) reached `{status_label}` — unlocked ready task(s): {}",
        source.title,
        items.join(", ")
    )
}

fn escape_xml_attr(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn format_task_message_envelope(
    kind: &str,
    task_id: &str,
    ref_label: &str,
    title: &str,
    content: &str,
    context: &str,
) -> String {
    let open_tag = format!(
        "<task-message kind=\"{}\" task_id=\"{}\" ref=\"{}\" title=\"{}\">",
        escape_xml_attr(kind),
        escape_xml_attr(task_id),
        escape_xml_attr(ref_label),
        escape_xml_attr(title),
    );
    let mut parts = vec![open_tag, format!("<content>\n{}\n</content>", content.trim())];
    let ctx = context.trim();
    if !ctx.is_empty() {
        parts.push(format!("<task-context>\n{ctx}\n</task-context>"));
    }
    parts.push("</task-message>".to_string());
    parts.join("\n")
}

fn write_task_attachment_bytes(
    data_dir: &std::path::Path,
    name: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<pig_protocol::TaskAttachment, String> {
    let clean_name = sanitize_attachment_filename(name);
    let attachment_id = format!("tatt_{}", uuid::Uuid::new_v4().simple());
    let dir = data_dir.join("task-attachments");
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("failed to create task-attachments dir: {error}"))?;
    let file_path = dir.join(format!("{attachment_id}_{clean_name}"));
    std::fs::write(&file_path, bytes)
        .map_err(|error| format!("failed to write attachment: {error}"))?;
    let resolved_mime = infer_attachment_mime(&clean_name, mime);
    let kind = classify_attachment_kind(&resolved_mime, &clean_name);
    Ok(pig_protocol::TaskAttachment {
        attachment_id,
        name: clean_name,
        mime: resolved_mime,
        kind,
        path: file_path.to_string_lossy().to_string(),
        size_bytes: bytes.len() as u64,
        created_at_ms: now_ms(),
    })
}

fn sanitize_attachment_filename(raw: &str) -> String {
    let base = std::path::Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    if cleaned.trim_matches('.').is_empty() {
        "attachment".to_string()
    } else {
        cleaned
    }
}

fn infer_attachment_mime(name: &str, provided: &str) -> String {
    let trimmed = provided.trim();
    if !trimmed.is_empty() && trimmed != "application/octet-stream" {
        return trimmed.to_string();
    }
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        "md" => "text/markdown",
        "txt" | "log" => "text/plain",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn classify_attachment_kind(mime: &str, name: &str) -> pig_protocol::TeamTaskAttachmentKind {
    let lower_mime = mime.to_ascii_lowercase();
    if lower_mime.starts_with("image/") {
        return pig_protocol::TeamTaskAttachmentKind::Image;
    }
    if lower_mime.starts_with("video/") {
        return pig_protocol::TeamTaskAttachmentKind::Video;
    }
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp") {
        pig_protocol::TeamTaskAttachmentKind::Image
    } else if matches!(ext.as_str(), "mp4" | "m4v" | "webm" | "mov" | "mkv") {
        pig_protocol::TeamTaskAttachmentKind::Video
    } else {
        pig_protocol::TeamTaskAttachmentKind::File
    }
}

