//! Structured Task Board tools (`TaskList`, `TaskCreate`,
//! `TaskUpdate`, `TaskComment`) available across Project sessions,
//! single-Bot sessions, and Team Channel member sessions.
//!
//! All mutations persist directly to the SQLite task table with monotonic
//! per-scope `#N` numbering, DAG cycle validation, single-active session
//! claiming, and downstream dependency unlock detection.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use pig_protocol::{
    TeamSenderKind, Task, TaskComment, TaskExecutionMode, TaskStatus,
};
use serde_json::{Value, json};

use super::{Tool, ToolContext, ToolEffect};
use crate::control_plane::{BoxFuture, ControlPlaneHandle, TaskToolMutation};
use crate::store::{Store, newly_unlocked_tasks, task_unsatisfied_deps};

static TASK_ID_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_task_id(now_ms: u64) -> String {
    let seq = TASK_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("task_{now_ms:x}_{:x}_{seq:x}", std::process::id())
}

/// Active session binding for structured task-board tools.
#[derive(Clone)]
pub struct TaskToolScope {
    pub data_dir: PathBuf,
    /// Bound Team Channel ID, or `None` for project/standalone sessions.
    pub channel_id: Option<String>,
    pub bot_id: Option<String>,
    pub session_id: String,
    pub workspace_cwd: Option<String>,
    pub control_plane: Option<ControlPlaneHandle>,
}

struct TaskListTool(TaskToolScope);
struct TaskCreateTool(TaskToolScope);
struct TaskUpdateTool(TaskToolScope);
struct TaskCommentTool(TaskToolScope);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_status(raw: &str) -> Result<TaskStatus, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "todo" => Ok(TaskStatus::Todo),
        "in_progress" | "in-progress" => Ok(TaskStatus::InProgress),
        "in_review" | "in-review" | "review" => Ok(TaskStatus::InReview),
        "blocked" => Ok(TaskStatus::Blocked),
        "done" | "completed" => Ok(TaskStatus::Done),
        "cancelled" | "canceled" => Ok(TaskStatus::Cancelled),
        other => Err(format!(
            "invalid task status `{other}` — expected `todo`, `in_progress`, `in_review`, `blocked`, `done`, or `cancelled`"
        )),
    }
}

fn status_slug(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Todo => "todo",
        TaskStatus::InProgress => "in_progress",
        TaskStatus::InReview => "in_review",
        TaskStatus::Blocked => "blocked",
        TaskStatus::Done => "done",
        TaskStatus::Cancelled => "cancelled",
    }
}

fn parse_execution_mode(raw: &str) -> Result<TaskExecutionMode, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" => Ok(TaskExecutionMode::Local),
        "worktree" => Ok(TaskExecutionMode::Worktree),
        other => Err(format!(
            "invalid execution_mode `{other}` — expected `local` or `worktree`"
        )),
    }
}

fn format_json(value: Value) -> ToolEffect {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    ToolEffect::plain(text)
}

fn resolve_dep_refs(store: &Store, channel_id: &str, raw_refs: &[Value]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for val in raw_refs {
        let Some(raw) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let resolved = store
            .resolve_task(channel_id, raw)
            .ok_or_else(|| format!("prerequisite task `{raw}` was not found in scope `{channel_id}`"))?;
        if !out.contains(&resolved.task_id) {
            out.push(resolved.task_id);
        }
    }
    Ok(out)
}

fn resolve_task_for_scope(
    store: &Store,
    scope: &TaskToolScope,
    explicit_channel: Option<&str>,
    task_ref: &str,
) -> Result<Task, String> {
    let trimmed = task_ref.trim();
    if trimmed.is_empty() {
        return Err("missing required parameter `task`".to_string());
    }
    // 1. Direct task_id match works regardless of scope.
    if let Some(found) = store.get_task(trimmed) {
        return Ok(found);
    }
    // 2. Explicit channel_id or bound Team Channel scope.
    if let Some(cid) = explicit_channel.or(scope.channel_id.as_deref()) {
        return store
            .resolve_task(cid, trimmed)
            .ok_or_else(|| format!("task `{trimmed}` was not found in channel `{cid}`"));
    }
    // 3. Standalone / Project scope (`channel_id == ""`) first.
    if let Some(found) = store.resolve_task("", trimmed) {
        return Ok(found);
    }
    // 4. Fallback: search across all tasks for a unique `#N` match.
    let num_str = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if let Ok(num) = num_str.parse::<u32>()
        && num > 0
    {
        let matches: Vec<Task> = store
            .list_all_tasks()
            .into_iter()
            .filter(|t| t.number == num)
            .collect();
        if matches.len() == 1 {
            return Ok(matches.into_iter().next().expect("single match"));
        }
        if matches.len() > 1 {
            let hints: Vec<String> = matches
                .iter()
                .map(|t| {
                    let scope_label = if t.channel_id.is_empty() {
                        "standalone".to_string()
                    } else {
                        t.channel_id.clone()
                    };
                    format!("`{}` ({scope_label}: {})", t.task_id, t.title)
                })
                .collect();
            return Err(format!(
                "multiple tasks match `#{num}`; specify `task_id` or `channel_id`: {}",
                hints.join(", ")
            ));
        }
    }
    Err(format!("task `{trimmed}` was not found on the task board"))
}

fn serialize_task_summary(task: &Task, all: &[Task]) -> Value {
    let unsatisfied: Vec<Value> = task_unsatisfied_deps(task, all)
        .into_iter()
        .map(|dep| {
            json!({
                "task_id": dep.task_id,
                "number": dep.number,
                "title": dep.title,
                "status": dep.status,
            })
        })
        .collect();
    let waiting_on: Vec<String> = task_unsatisfied_deps(task, all)
        .into_iter()
        .map(|dep| {
            if dep.number > 0 {
                format!("#{}", dep.number)
            } else {
                dep.task_id
            }
        })
        .collect();
    json!({
        "task_id": task.task_id,
        "channel_id": task.channel_id,
        "number": task.number,
        "title": task.title,
        "description": task.description,
        "status": task.status,
        "assignee_bot_id": task.assignee_bot_id,
        "workspace_cwd": task.workspace_cwd,
        "active_session_id": task.active_session_id,
        "result_summary": task.result_summary,
        "depends_on": task.depends_on,
        "waiting_on": waiting_on,
        "unsatisfied_deps": unsatisfied,
        "ready": task.status == TaskStatus::Todo && unsatisfied.is_empty(),
        "parent_task_id": task.parent_task_id,
        "thread_id": task.thread_id,
        "execution_mode": task.execution_mode,
        "base_branch": task.base_branch,
        "worktree_id": task.worktree_id,
        "comment_count": task.comment_count,
    })
}

impl Tool for TaskListTool {
    fn name(&self) -> &str {
        "TaskList"
    }

    fn read_only(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "List persistent tasks on the Task Board (including `#number`, status, assignee, workspace, claimed session, prerequisites, and comments). Only call when the user asks about the task board or when working on a tracked task; use `TodoList` for ephemeral within-turn checklists.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "status": {
                            "type": "string",
                            "enum": ["all", "todo", "in_progress", "in_review", "blocked", "done", "cancelled"],
                            "description": "Optional status filter (default `all`)."
                        },
                        "channel_id": {
                            "type": "string",
                            "description": "Optional channel scope filter; pass empty string `\"\"` for standalone/project tasks only, or omit to use the current session's default scope."
                        },
                        "scope": {
                            "type": "string",
                            "enum": ["default", "all", "standalone"],
                            "description": "Optional scope selector (`default`, `all`, or `standalone`)."
                        }
                    },
                    "additionalProperties": false
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> BoxFuture<'a, Result<ToolEffect, String>> {
        Box::pin(async move {
            let filter = opt_str(&args, "status");
            let status_filter = match filter.as_deref() {
                None | Some("all") => None,
                Some(raw) => Some(parse_status(raw)?),
            };
            let store = Store::open(&self.0.data_dir)?;
            let scope_arg = opt_str(&args, "scope");
            let explicit_channel = args.get("channel_id").and_then(Value::as_str);

            let (resolved_scope, mut all) = if let Some(cid) = explicit_channel {
                (cid.to_string(), store.list_tasks(cid))
            } else if scope_arg.as_deref() == Some("standalone") {
                (String::new(), store.list_tasks(""))
            } else if scope_arg.as_deref() == Some("all") || self.0.channel_id.is_none() {
                ("all".to_string(), store.list_all_tasks())
            } else {
                let cid = self.0.channel_id.as_deref().unwrap_or("");
                (cid.to_string(), store.list_tasks(cid))
            };

            all.sort_by_key(|t| (t.channel_id.clone(), t.number, t.created_at_ms));
            let rows: Vec<Value> = all
                .iter()
                .filter(|t| status_filter.is_none_or(|s| t.status == s))
                .map(|t| serialize_task_summary(t, &all))
                .collect();
            Ok(format_json(json!({
                "action": "list",
                "channel_id": resolved_scope,
                "count": rows.len(),
                "tasks": rows,
            })))
        })
    }
}

impl Tool for TaskCreateTool {
    fn name(&self) -> &str {
        "TaskCreate"
    }

    fn read_only(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Create a persistent task on the Task Board with automatic `#number`, optional assignee, optional `depends_on` prerequisites (`#N` or `task_id`), optional `parent_task_id`, and optional `claim: true`. In Team Channels, keep quick Q&A, reading, discussion, or 1-2 read-only commands directly in chat, and proactively create a task (with `status: \"in_progress\"`, `assignee_bot_id`, and `execution_mode: \"worktree\"` for Git repo edits) when work involves: (1) editing repository code files, (2) running builds or tests, (3) deliverables needing human Diff review/acceptance, or (4) multi-round heavy tool work — unless the user explicitly asks to make a small edit directly in chat. Creating a channel task in `in_progress` automatically dispatches a dedicated background execution session so you should NOT duplicate the implementation in group chat. Use `TodoList` for ephemeral within-turn checklists.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "title": {
                            "type": "string",
                            "description": "Short imperative task title."
                        },
                        "description": {
                            "type": "string",
                            "description": "Optional detailed specification or acceptance criteria."
                        },
                        "channel_id": {
                            "type": "string",
                            "description": "Optional target Team Channel ID (omit for current channel or standalone/project task)."
                        },
                        "assignee_bot_id": {
                            "type": "string",
                            "description": "Optional Bot ID to assign this task to (e.g. `pig-coder`)."
                        },
                        "status": {
                            "type": "string",
                            "enum": ["todo", "in_progress", "in_review", "blocked"],
                            "description": "Initial status (default `todo`, or `in_progress` when `claim` is true)."
                        },
                        "claim": {
                            "type": "boolean",
                            "description": "When true, binds this session as `active_session_id` on the newly created task."
                        },
                        "depends_on": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional prerequisite tasks (`#1` or `task_id`) that must reach `in_review` or `done` first."
                        },
                        "parent_task_id": {
                            "type": "string",
                            "description": "Optional parent task (`#1` or `task_id`) when breaking a large feature into subtasks."
                        },
                        "execution_mode": {
                            "type": "string",
                            "enum": ["local", "worktree"],
                            "description": "Whether this task runs directly in the workspace (`local`, default) or in an isolated Git worktree (`worktree`)."
                        },
                        "base_branch": {
                            "type": "string",
                            "description": "Optional base git branch/ref when `execution_mode` is `worktree` (defaults to unmerged prerequisite branch or HEAD)."
                        }
                    },
                    "required": ["title"],
                    "additionalProperties": false
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> BoxFuture<'a, Result<ToolEffect, String>> {
        Box::pin(async move {
            let title = opt_str(&args, "title")
                .ok_or_else(|| "missing required parameter `title`".to_string())?;
            let description = opt_str(&args, "description").unwrap_or_default();
            let mut assignee_bot_id = opt_str(&args, "assignee_bot_id");
            let execution_mode = match opt_str(&args, "execution_mode").as_deref() {
                Some(raw) => parse_execution_mode(raw)?,
                None => TaskExecutionMode::Local,
            };
            let base_branch = opt_str(&args, "base_branch");
            let claim = args.get("claim").and_then(Value::as_bool).unwrap_or(false);
            let status = match opt_str(&args, "status").as_deref() {
                Some(raw) => parse_status(raw)?,
                None if claim => TaskStatus::InProgress,
                None => TaskStatus::Todo,
            };
            let target_channel_id = args
                .get("channel_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .map(str::to_string)
                .or_else(|| self.0.channel_id.clone())
                .unwrap_or_default();

            let (mut saved, mut all, is_channel_chat_session) = {
                let store = Store::open(&self.0.data_dir)?;
                let is_channel_chat = !target_channel_id.is_empty()
                    && !self.0.session_id.is_empty()
                    && store.is_team_member_session(&self.0.session_id);
                if is_channel_chat && claim && assignee_bot_id.is_none() {
                    assignee_bot_id = self.0.bot_id.clone();
                }
                let depends_on = match args.get("depends_on").and_then(Value::as_array) {
                    Some(arr) => resolve_dep_refs(&store, &target_channel_id, arr)?,
                    None => Vec::new(),
                };
                let parent_task_id = match opt_str(&args, "parent_task_id") {
                    Some(raw) => {
                        let parent = store
                            .resolve_task(&target_channel_id, &raw)
                            .ok_or_else(|| format!("parent task `{raw}` was not found in scope `{target_channel_id}`"))?;
                        Some(parent.task_id)
                    }
                    None => None,
                };

                let now = now_ms();
                let task = Task {
                    task_id: next_task_id(now),
                    channel_id: target_channel_id.clone(),
                    number: 0,
                    title,
                    description,
                    assignee_bot_id,
                    status,
                    result_summary: None,
                    assignment_id: None,
                    depends_on,
                    parent_task_id,
                    thread_id: None,
                    execution_mode,
                    base_branch,
                    worktree_id: None,
                    workspace_cwd: if target_channel_id.is_empty() {
                        self.0.workspace_cwd.clone()
                    } else {
                        None
                    },
                    // Never bind a group-chat member session as a channel task's dedicated
                    // execution session; daemon auto-dispatch spawns an isolated session.
                    active_session_id: if claim && !is_channel_chat && !self.0.session_id.is_empty() {
                        Some(self.0.session_id.clone())
                    } else {
                        None
                    },
                    attachments: Vec::new(),
                    creator_name: self.0.bot_id.clone().or_else(|| Some("Agent".to_string())),
                    comment_count: 0,
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                let saved = store.upsert_task(&task)?;
                let all = store.list_tasks(&target_channel_id);
                (saved, all, is_channel_chat)
            };

            let mut dispatch_meta: Option<Value> = None;
            if let Some(provider) = self.0.control_plane.as_ref().and_then(ControlPlaneHandle::get) {
                let auto_dispatch = !target_channel_id.is_empty()
                    && is_channel_chat_session
                    && saved.status == TaskStatus::InProgress;
                match provider
                    .on_task_tool_mutation(TaskToolMutation {
                        task_id: saved.task_id.clone(),
                        channel_id: target_channel_id.clone(),
                        caller_session_id: self.0.session_id.clone(),
                        caller_bot_id: self.0.bot_id.clone(),
                        created: true,
                        prev_status: None,
                        new_status: saved.status,
                        auto_dispatch,
                        force_dispatch: false,
                        unlocked_task_ids: Vec::new(),
                    })
                    .await
                {
                    Ok(meta) => {
                        dispatch_meta = meta;
                        if let Ok(store) = Store::open(&self.0.data_dir) {
                            if let Some(refreshed) = store.get_task(&saved.task_id) {
                                saved = refreshed;
                            }
                            all = store.list_tasks(&target_channel_id);
                        }
                    }
                    Err(err) => {
                        dispatch_meta = Some(json!({
                            "dispatched": false,
                            "error": err,
                        }));
                    }
                }
            }

            let mut payload = json!({
                "action": "create",
                "channel_id": target_channel_id,
                "task": serialize_task_summary(&saved, &all),
            });
            if let Some(meta) = dispatch_meta
                && let Some(obj) = payload.as_object_mut()
            {
                obj.insert("dispatch".to_string(), meta);
            }
            Ok(format_json(payload))
        })
    }
}

impl Tool for TaskUpdateTool {
    fn name(&self) -> &str {
        "TaskUpdate"
    }

    fn read_only(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Claim or update an existing task on the Task Board (by `#number` or `task_id`). Pass `claim: true` to claim the task for the current session; move tasks through `todo`, `in_progress`, `in_review`, `blocked`, `done`, or `cancelled`, record `result_summary`, and report newly unlocked downstream tasks.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task": {
                            "type": "string",
                            "description": "Target task reference: `#N` (e.g. `#2`), `N`, or full `task_id`."
                        },
                        "channel_id": {
                            "type": "string",
                            "description": "Optional channel ID to disambiguate `#N` when multiple channels exist."
                        },
                        "claim": {
                            "type": "boolean",
                            "description": "Set true to claim this task for the current session (sets `active_session_id` and moves `todo` -> `in_progress`)."
                        },
                        "force": {
                            "type": "boolean",
                            "description": "When `claim` is true, allow taking over a task currently claimed by another session."
                        },
                        "status": {
                            "type": "string",
                            "enum": ["todo", "in_progress", "in_review", "blocked", "done", "cancelled"],
                            "description": "New task status. Use `in_review` when implementation is ready for user/lead review, or `done` once verified."
                        },
                        "result_summary": {
                            "type": "string",
                            "description": "Concise deliverable summary, verification output, or blocker reason."
                        },
                        "title": {
                            "type": "string",
                            "description": "Optional updated title."
                        },
                        "description": {
                            "type": "string",
                            "description": "Optional updated description."
                        },
                        "assignee_bot_id": {
                            "type": "string",
                            "description": "Optional new assignee Bot ID, or empty string to unassign."
                        },
                        "depends_on": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional replacement list of prerequisite tasks (`#N` or `task_id`)."
                        },
                        "execution_mode": {
                            "type": "string",
                            "enum": ["local", "worktree"],
                            "description": "Optional execution mode (`local` or `worktree`)."
                        },
                        "base_branch": {
                            "type": "string",
                            "description": "Optional base git branch/ref for worktree mode, or empty string to clear."
                        },
                        "status_note": {
                            "type": "string",
                            "description": "Optional short note/reason recorded alongside a status change in the task activity timeline."
                        }
                    },
                    "required": ["task"],
                    "additionalProperties": false
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> BoxFuture<'a, Result<ToolEffect, String>> {
        Box::pin(async move {
            let task_ref = opt_str(&args, "task")
                .or_else(|| opt_str(&args, "task_id"))
                .ok_or_else(|| "missing required parameter `task`".to_string())?;
            let explicit_channel = args.get("channel_id").and_then(Value::as_str);
            let claim = args.get("claim").and_then(Value::as_bool).unwrap_or(false);
            let force = args.get("force").and_then(Value::as_bool).unwrap_or(false);

            let (
                mut saved,
                mut after,
                unlocked,
                unlocked_ids,
                claimed_now,
                prev_status,
                task_channel_id,
                is_channel_chat_session,
                is_own_task_session,
            ) = {
                let store = Store::open(&self.0.data_dir)?;
                let mut task = resolve_task_for_scope(&store, &self.0, explicit_channel, &task_ref)?;
                let prev_status = task.status;
                let prev_assignee = task.assignee_bot_id.clone();
                let task_channel_id = task.channel_id.clone();
                let before = store.list_tasks(&task_channel_id);
                let is_channel_chat = !task_channel_id.is_empty()
                    && !self.0.session_id.is_empty()
                    && store.is_team_member_session(&self.0.session_id);
                let is_own_task = !self.0.session_id.is_empty()
                    && task.active_session_id.as_deref() == Some(self.0.session_id.as_str());

                let mut claimed_now = false;

                if claim && !self.0.session_id.is_empty() {
                    if is_channel_chat {
                        // In a Team Channel group chat, claiming assigns this Bot and transitions
                        // the task to `in_progress`, letting the daemon auto-dispatch an isolated
                        // task execution session instead of binding the group-chat session.
                        if args.get("assignee_bot_id").is_none() && self.0.bot_id.is_some() {
                            task.assignee_bot_id = self.0.bot_id.clone();
                        }
                        if args.get("status").is_none()
                            && matches!(task.status, TaskStatus::Todo | TaskStatus::Blocked)
                        {
                            task.status = TaskStatus::InProgress;
                        }
                        claimed_now = true;
                    } else {
                        if let Some(prev_sid) = task.active_session_id.as_deref()
                            && !prev_sid.is_empty()
                            && prev_sid != self.0.session_id
                            && !force
                            && matches!(task.status, TaskStatus::InProgress)
                        {
                            return Err(format!(
                                "task `{}` is already claimed and in progress in session `{prev_sid}`; pass `force: true` only if the user explicitly asked to take over",
                                task.task_id
                            ));
                        }
                        if task.active_session_id.as_deref() != Some(self.0.session_id.as_str()) {
                            claimed_now = true;
                        }
                        task.active_session_id = Some(self.0.session_id.clone());
                        if args.get("status").is_none() && task.status == TaskStatus::Todo {
                            task.status = TaskStatus::InProgress;
                        }
                        if task.workspace_cwd.is_none() && task.channel_id.is_empty() {
                            task.workspace_cwd = self.0.workspace_cwd.clone();
                        }
                    }
                }

                if let Some(raw_status) = opt_str(&args, "status") {
                    task.status = parse_status(&raw_status)?;
                    if task.status == TaskStatus::InProgress
                        && task.active_session_id.is_none()
                        && !is_channel_chat
                        && !self.0.session_id.is_empty()
                    {
                        task.active_session_id = Some(self.0.session_id.clone());
                    }
                }
                if let Some(title) = opt_str(&args, "title") {
                    task.title = title;
                }
                if let Some(desc) = args.get("description").and_then(Value::as_str) {
                    task.description = desc.trim().to_string();
                }
                if let Some(summary) = args.get("result_summary").and_then(Value::as_str) {
                    let clean = summary.trim().to_string();
                    task.result_summary = (!clean.is_empty()).then_some(clean);
                }
                if let Some(assignee) = args.get("assignee_bot_id").and_then(Value::as_str) {
                    let clean = assignee.trim().to_string();
                    task.assignee_bot_id = (!clean.is_empty()).then_some(clean);
                }
                if let Some(arr) = args.get("depends_on").and_then(Value::as_array) {
                    task.depends_on = resolve_dep_refs(&store, &task_channel_id, arr)?;
                }
                if let Some(raw_mode) = opt_str(&args, "execution_mode") {
                    task.execution_mode = parse_execution_mode(&raw_mode)?;
                }
                if let Some(raw_base) = args.get("base_branch").and_then(Value::as_str) {
                    let clean = raw_base.trim().to_string();
                    task.base_branch = (!clean.is_empty()).then_some(clean);
                }
                let explicit_status_note = opt_str(&args, "status_note");
                let now = now_ms();
                task.updated_at_ms = now;

                let mut saved = store.upsert_task(&task)?;
                let mut added_system_entry = false;
                if claimed_now && !is_channel_chat {
                    let claim_note = match self.0.bot_id.as_deref() {
                        Some(b) => format!("Claimed by @{b} (session `{}`)", self.0.session_id),
                        None => format!("Claimed by session `{}`", self.0.session_id),
                    };
                    let _ = store.add_task_comment(&TaskComment {
                        comment_id: format!(
                            "tcmt_{now:x}_{:x}_{:x}",
                            std::process::id(),
                            TASK_ID_SEQ.fetch_add(1, Ordering::Relaxed)
                        ),
                        task_id: saved.task_id.clone(),
                        channel_id: saved.channel_id.clone(),
                        author_kind: TeamSenderKind::System,
                        author_id: "system".to_string(),
                        author_name: "System".to_string(),
                        content: claim_note,
                        attachments: Vec::new(),
                        created_at_ms: now,
                    });
                    added_system_entry = true;
                }
                if prev_status != saved.status {
                    let note = explicit_status_note.or_else(|| {
                        if args.get("result_summary").is_some() {
                            saved
                                .result_summary
                                .as_deref()
                                .map(|s| s.chars().take(240).collect::<String>())
                        } else {
                            None
                        }
                    });
                    let content = match note.as_deref() {
                        Some(n) if !n.is_empty() => format!(
                            "Status changed: {} -> {} — {n}",
                            status_slug(prev_status),
                            status_slug(saved.status)
                        ),
                        _ => format!(
                            "Status changed: {} -> {}",
                            status_slug(prev_status),
                            status_slug(saved.status)
                        ),
                    };
                    let _ = store.add_task_comment(&TaskComment {
                        comment_id: format!(
                            "tcmt_{now:x}_{:x}_{:x}",
                            std::process::id(),
                            TASK_ID_SEQ.fetch_add(1, Ordering::Relaxed)
                        ),
                        task_id: saved.task_id.clone(),
                        channel_id: saved.channel_id.clone(),
                        author_kind: TeamSenderKind::System,
                        author_id: "system".to_string(),
                        author_name: "System".to_string(),
                        content,
                        attachments: Vec::new(),
                        created_at_ms: now.saturating_add(1),
                    });
                    added_system_entry = true;
                } else if let Some(note) = explicit_status_note.as_deref() {
                    let _ = store.add_task_comment(&TaskComment {
                        comment_id: format!(
                            "tcmt_{now:x}_{:x}_{:x}",
                            std::process::id(),
                            TASK_ID_SEQ.fetch_add(1, Ordering::Relaxed)
                        ),
                        task_id: saved.task_id.clone(),
                        channel_id: saved.channel_id.clone(),
                        author_kind: TeamSenderKind::System,
                        author_id: "system".to_string(),
                        author_name: "System".to_string(),
                        content: format!("Status note ({}): {note}", status_slug(saved.status)),
                        attachments: Vec::new(),
                        created_at_ms: now.saturating_add(1),
                    });
                    added_system_entry = true;
                }
                if prev_assignee != saved.assignee_bot_id {
                    let target = match saved.assignee_bot_id.as_deref() {
                        Some(b) if !b.trim().is_empty() => format!("@{b}"),
                        _ => "default".to_string(),
                    };
                    let _ = store.add_task_comment(&TaskComment {
                        comment_id: format!(
                            "tcmt_{now:x}_{:x}_{:x}",
                            std::process::id(),
                            TASK_ID_SEQ.fetch_add(1, Ordering::Relaxed)
                        ),
                        task_id: saved.task_id.clone(),
                        channel_id: saved.channel_id.clone(),
                        author_kind: TeamSenderKind::System,
                        author_id: "system".to_string(),
                        author_name: "System".to_string(),
                        content: format!("Assignee changed: {target}"),
                        attachments: Vec::new(),
                        created_at_ms: now.saturating_add(2),
                    });
                    added_system_entry = true;
                }
                if added_system_entry
                    && let Some(refreshed) = store.get_task(&saved.task_id)
                {
                    saved = refreshed;
                }
                let after = store.list_tasks(&task_channel_id);
                let unlocked_tasks = newly_unlocked_tasks(&before, &after, &saved.task_id);
                let unlocked_ids: Vec<String> =
                    unlocked_tasks.iter().map(|t| t.task_id.clone()).collect();
                let unlocked: Vec<Value> = unlocked_tasks
                    .into_iter()
                    .map(|t| {
                        json!({
                            "task_id": t.task_id,
                            "number": t.number,
                            "title": t.title,
                            "assignee_bot_id": t.assignee_bot_id,
                        })
                    })
                    .collect();
                (
                    saved,
                    after,
                    unlocked,
                    unlocked_ids,
                    claimed_now,
                    prev_status,
                    task_channel_id,
                    is_channel_chat,
                    is_own_task,
                )
            };

            let mut dispatch_meta: Option<Value> = None;
            if let Some(provider) = self.0.control_plane.as_ref().and_then(ControlPlaneHandle::get) {
                let auto_dispatch = !task_channel_id.is_empty()
                    && !is_own_task_session
                    && saved.status == TaskStatus::InProgress
                    && (is_channel_chat_session || saved.active_session_id.is_none());
                match provider
                    .on_task_tool_mutation(TaskToolMutation {
                        task_id: saved.task_id.clone(),
                        channel_id: task_channel_id.clone(),
                        caller_session_id: self.0.session_id.clone(),
                        caller_bot_id: self.0.bot_id.clone(),
                        created: false,
                        prev_status: Some(prev_status),
                        new_status: saved.status,
                        auto_dispatch,
                        force_dispatch: force,
                        unlocked_task_ids: unlocked_ids,
                    })
                    .await
                {
                    Ok(meta) => {
                        dispatch_meta = meta;
                        if let Ok(store) = Store::open(&self.0.data_dir) {
                            if let Some(refreshed) = store.get_task(&saved.task_id) {
                                saved = refreshed;
                            }
                            after = store.list_tasks(&task_channel_id);
                        }
                    }
                    Err(err) => {
                        dispatch_meta = Some(json!({
                            "dispatched": false,
                            "error": err,
                        }));
                    }
                }
            }

            let mut payload = json!({
                "action": "update",
                "channel_id": task_channel_id,
                "claimed": claimed_now,
                "task": serialize_task_summary(&saved, &after),
                "unlocked_tasks": unlocked,
            });
            if let Some(meta) = dispatch_meta
                && let Some(obj) = payload.as_object_mut()
            {
                obj.insert("dispatch".to_string(), meta);
            }
            Ok(format_json(payload))
        })
    }
}

impl Tool for TaskCommentTool {
    fn name(&self) -> &str {
        "TaskComment"
    }

    fn read_only(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Post a Markdown progress note, finding, or review comment on a Task Board item (by `#number` or `task_id`).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task": {
                            "type": "string",
                            "description": "Target task reference: `#N` (e.g. `#2`), `N`, or full `task_id`."
                        },
                        "channel_id": {
                            "type": "string",
                            "description": "Optional channel ID to disambiguate `#N`."
                        },
                        "content": {
                            "type": "string",
                            "description": "Markdown comment content."
                        }
                    },
                    "required": ["task", "content"],
                    "additionalProperties": false
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> BoxFuture<'a, Result<ToolEffect, String>> {
        Box::pin(async move {
            let task_ref = opt_str(&args, "task")
                .or_else(|| opt_str(&args, "task_id"))
                .ok_or_else(|| "missing required parameter `task`".to_string())?;
            let content = opt_str(&args, "content")
                .ok_or_else(|| "missing required parameter `content`".to_string())?;
            let explicit_channel = args.get("channel_id").and_then(Value::as_str);
            let store = Store::open(&self.0.data_dir)?;
            let task = resolve_task_for_scope(&store, &self.0, explicit_channel, &task_ref)?;
            let now = now_ms();
            let author_id = self
                .0
                .bot_id
                .clone()
                .unwrap_or_else(|| self.0.session_id.clone());
            let author_name = self
                .0
                .bot_id
                .as_deref()
                .and_then(|bid| {
                    store
                        .list_bots()
                        .into_iter()
                        .find(|b| b.bot_id == bid)
                        .map(|b| b.name)
                })
                .unwrap_or_else(|| "Agent".to_string());
            let comment = TaskComment {
                comment_id: format!(
                    "tcmt_{now:x}_{:x}_{:x}",
                    std::process::id(),
                    TASK_ID_SEQ.fetch_add(1, Ordering::Relaxed)
                ),
                task_id: task.task_id.clone(),
                channel_id: task.channel_id.clone(),
                author_kind: TeamSenderKind::Bot,
                author_id,
                author_name,
                content,
                attachments: Vec::new(),
                created_at_ms: now,
            };
            let saved = store.add_task_comment(&comment)?;
            let all = store.list_tasks(&task.channel_id);
            let updated_task = store.get_task(&task.task_id).unwrap_or(task);
            Ok(format_json(json!({
                "action": "comment",
                "channel_id": updated_task.channel_id,
                "task": serialize_task_summary(&updated_task, &all),
                "comment": saved,
            })))
        })
    }
}

/// Build the structured Task Board tools bound to `scope`.
pub fn task_tools(scope: TaskToolScope) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(TaskListTool(scope.clone())),
        Box::new(TaskCreateTool(scope.clone())),
        Box::new(TaskUpdateTool(scope.clone())),
        Box::new(TaskCommentTool(scope)),
    ]
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::job::SessionToolState;
    use crate::tool::{ChangeTracker, ToolContext};

    fn make_ctx<'a>(
        tracker: &'a mut ChangeTracker,
        state: &'a SessionToolState,
    ) -> ToolContext<'a> {
        ToolContext {
            cwd: Path::new(""),
            tracker,
            state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: Default::default(),
            additional_permissions: Default::default(),
        }
    }

    #[tokio::test]
    async fn team_task_tools_number_detect_cycles_and_unlock_dependents() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!(
            "pig-team-task-tools-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&data_dir).expect("data_dir");

        let scope = TaskToolScope {
            data_dir: data_dir.clone(),
            channel_id: Some("ch-plan".to_string()),
            bot_id: Some("pig-coder".to_string()),
            session_id: "sess-ch-1".to_string(),
            workspace_cwd: None,
            control_plane: None,
        };
        let list_tool = TaskListTool(scope.clone());
        let create_tool = TaskCreateTool(scope.clone());
        let update_tool = TaskUpdateTool(scope);

        let state = SessionToolState::for_test();
        let mut tracker = ChangeTracker::default();

        let created1 = create_tool
            .execute(
                json!({
                    "title": "Design schema",
                    "assignee_bot_id": "pig-architect"
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("create #1");
        let v1: Value = serde_json::from_str(&created1.output).expect("json #1");
        assert_eq!(v1["task"]["number"], 1);

        let created2 = create_tool
            .execute(
                json!({
                    "title": "Implement migration",
                    "assignee_bot_id": "pig-coder",
                    "depends_on": ["#1"]
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("create #2");
        let v2: Value = serde_json::from_str(&created2.output).expect("json #2");
        assert_eq!(v2["task"]["number"], 2);
        assert_eq!(v2["task"]["unsatisfied_deps"].as_array().unwrap().len(), 1);

        // Cycle detection: #1 cannot depend on #2.
        let cycle_err = update_tool
            .execute(
                json!({
                    "task": "#1",
                    "depends_on": ["#2"]
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .err()
            .expect("cycle must fail");
        assert!(cycle_err.contains("cyclic"));

        // Moving #1 to in_review unlocks #2.
        let updated1 = update_tool
            .execute(
                json!({
                    "task": "#1",
                    "status": "in_review",
                    "result_summary": "Schema RFC ready for review"
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("update #1");
        let u1: Value = serde_json::from_str(&updated1.output).expect("json update #1");
        let unlocked = u1["unlocked_tasks"].as_array().expect("unlocked array");
        assert_eq!(unlocked.len(), 1);
        assert_eq!(unlocked[0]["number"], 2);

        // List returns both tasks in order.
        let listed = list_tool
            .execute(json!({}), make_ctx(&mut tracker, &state))
            .await
            .expect("list");
        let lv: Value = serde_json::from_str(&listed.output).expect("json list");
        assert_eq!(lv["count"], 2);

        // Standalone project session can create, list all, claim, and guard against stealing.
        let proj_scope_a = TaskToolScope {
            data_dir: data_dir.clone(),
            channel_id: None,
            bot_id: None,
            session_id: "sess-proj-a".to_string(),
            workspace_cwd: Some("/repo/app".to_string()),
            control_plane: None,
        };
        let proj_scope_b = TaskToolScope {
            data_dir: data_dir.clone(),
            channel_id: None,
            bot_id: Some("pig-reviewer".to_string()),
            session_id: "sess-bot-b".to_string(),
            workspace_cwd: Some("/repo/app".to_string()),
            control_plane: None,
        };
        let proj_create = TaskCreateTool(proj_scope_a.clone());
        let proj_update_a = TaskUpdateTool(proj_scope_a);
        let proj_update_b = TaskUpdateTool(proj_scope_b);

        let p1 = proj_create
            .execute(json!({ "title": "Fix login race" }), make_ctx(&mut tracker, &state))
            .await
            .expect("create project task");
        let pv1: Value = serde_json::from_str(&p1.output).expect("json p1");
        assert_eq!(pv1["task"]["channel_id"], "");
        assert_eq!(pv1["task"]["workspace_cwd"], "/repo/app");

        let claimed = proj_update_a
            .execute(
                json!({ "task": "#1", "claim": true }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("claim #1");
        let cv: Value = serde_json::from_str(&claimed.output).expect("json claim");
        assert_eq!(cv["claimed"], true);
        assert_eq!(cv["task"]["status"], "in_progress");
        assert_eq!(cv["task"]["active_session_id"], "sess-proj-a");

        // Second session cannot silently steal an actively claimed in_progress task without force.
        let steal_err = proj_update_b
            .execute(
                json!({ "task": "#1", "claim": true }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .err()
            .expect("steal without force must fail");
        assert!(steal_err.contains("sess-proj-a"));

        // Explicit force takeover succeeds.
        let taken = proj_update_b
            .execute(
                json!({ "task": "#1", "claim": true, "force": true }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("force claim");
        let tv: Value = serde_json::from_str(&taken.output).expect("json force claim");
        assert_eq!(tv["task"]["active_session_id"], "sess-bot-b");

        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
