//! Orchestrator control-plane meta-tools, `@mention` routing, external side-effect
//! detection, and loop/stall guards for Issue #14.
//!
//! `pig-core` stays pure (zero `pig-daemon` or `pig-relay` crate dependencies) via
//! dependency inversion: `pig-daemon` attaches a concrete `ControlPlaneProvider` onto
//! `AgentHandle::set_control_plane(...)`, and `Session` exposes the 8 `ControlPlane*`
//! tools ONLY to Bots whose `BotCapabilities::control_plane == true`.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use pig_protocol::{BotProfile, ControlPlaneLimits, TaskStatus};
use serde_json::{Value, json};

use crate::tool::{Tool, ToolContext, ToolEffect};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Structured notification emitted by `TaskCreate` / `TaskUpdate` tools after persisting
/// a task mutation so `pig-daemon` can post channel milestone cards, unlock dependents,
/// and auto-dispatch dedicated background task execution sessions.
#[derive(Clone, Debug)]
pub struct TaskToolMutation {
    pub task_id: String,
    pub channel_id: String,
    pub caller_session_id: String,
    pub caller_bot_id: Option<String>,
    pub created: bool,
    pub prev_status: Option<TaskStatus>,
    pub new_status: TaskStatus,
    pub auto_dispatch: bool,
    pub force_dispatch: bool,
    pub unlocked_task_ids: Vec<String>,
}

/// Structured parameters for `ControlPlaneProvider::session_create`.
#[derive(Clone, Debug, Default)]
pub struct ControlPlaneSessionCreateParams {
    pub device_id: Option<String>,
    pub cwd: String,
    pub bot_id: Option<String>,
    pub global: bool,
    pub worktree: bool,
    pub branch_name: Option<String>,
    pub base_branch: Option<String>,
    pub caller_session_id: Option<String>,
    pub caller_bot_id: Option<String>,
}

/// Structured parameters for `ControlPlaneProvider::session_send`.
#[derive(Clone, Debug, Default)]
pub struct ControlPlaneSessionSendParams {
    pub device_id: Option<String>,
    pub session_id: String,
    pub content: String,
    pub delivery: String,
    pub depth: u32,
    pub notify_on_complete: bool,
    pub caller_session_id: Option<String>,
    pub caller_bot_id: Option<String>,
}

/// Structured parameters for `ControlPlaneProvider::question_reply`.
#[derive(Clone, Debug, Default)]
pub struct ControlPlaneQuestionReplyParams {
    pub session_id: String,
    pub request_id: String,
    pub answers: Vec<Vec<String>>,
    pub caller_session_id: Option<String>,
    pub caller_bot_id: Option<String>,
}

/// Structured parameters for `ControlPlaneProvider::question_escalate`.
#[derive(Clone, Debug, Default)]
pub struct ControlPlaneQuestionEscalateParams {
    pub session_id: String,
    pub request_id: String,
    pub reason: Option<String>,
    pub caller_session_id: Option<String>,
    pub caller_bot_id: Option<String>,
}

/// Caller identity bound to ControlPlane* tools inside an active session.
#[derive(Clone, Default)]
pub struct ControlPlaneToolScope {
    pub handle: ControlPlaneHandle,
    pub caller_session_id: Option<String>,
    pub caller_bot_id: Option<String>,
}

/// Dependency-inverted host interface implemented by `pig-daemon` (routing across
/// both local sessions and remote `pig-relay` devices).
pub trait ControlPlaneProvider: Send + Sync {
    fn devices_list(&self) -> BoxFuture<'_, Result<Value, String>>;
    fn workspaces_list(&self, device_id: Option<String>) -> BoxFuture<'_, Result<Value, String>>;
    fn worktrees_list(&self, _repo_root: Option<String>) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneWorktreesList is not supported by this runtime".into()) })
    }
    fn sessions_list(&self, device_id: Option<String>) -> BoxFuture<'_, Result<Value, String>>;
    fn session_search(
        &self,
        _query: String,
        _workspace: Option<String>,
        _limit: usize,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneSessionSearch is not supported by this runtime".into()) })
    }
    fn session_create(
        &self,
        params: ControlPlaneSessionCreateParams,
    ) -> BoxFuture<'_, Result<Value, String>>;
    fn session_send(
        &self,
        params: ControlPlaneSessionSendParams,
    ) -> BoxFuture<'_, Result<Value, String>>;
    fn session_read(
        &self,
        device_id: Option<String>,
        session_id: String,
        limit: usize,
    ) -> BoxFuture<'_, Result<Value, String>>;
    fn session_wait(
        &self,
        device_id: Option<String>,
        session_id: String,
        timeout_secs: u64,
    ) -> BoxFuture<'_, Result<Value, String>>;
    fn session_stop(
        &self,
        device_id: Option<String>,
        session_id: String,
    ) -> BoxFuture<'_, Result<Value, String>>;
    fn question_reply(
        &self,
        _params: ControlPlaneQuestionReplyParams,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async {
            Err("ControlPlaneQuestionReply is not supported by this runtime".into())
        })
    }
    fn question_escalate(
        &self,
        _params: ControlPlaneQuestionEscalateParams,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async {
            Err("ControlPlaneQuestionEscalate is not supported by this runtime".into())
        })
    }

    fn bots_list(&self) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneBotsList is not supported by this runtime".into()) })
    }
    fn bot_upsert(&self, _input: Value) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneBotUpsert is not supported by this runtime".into()) })
    }
    fn bot_delete(&self, _bot_id: String) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneBotDelete is not supported by this runtime".into()) })
    }
    fn channels_list(&self) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneChannelsList is not supported by this runtime".into()) })
    }
    fn channel_upsert(&self, _input: Value) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneChannelUpsert is not supported by this runtime".into()) })
    }
    fn channel_delete(&self, _channel_id: String) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneChannelDelete is not supported by this runtime".into()) })
    }
    fn channel_messages(
        &self,
        _channel_id: String,
        _limit: usize,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async {
            Err("ControlPlaneChannelMessages is not supported by this runtime".into())
        })
    }
    fn channel_send(
        &self,
        _channel_id: String,
        _content: String,
    ) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneChannelSend is not supported by this runtime".into()) })
    }
    fn channel_tasks(&self, _channel_id: String) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async { Err("ControlPlaneChannelTasks is not supported by this runtime".into()) })
    }
    fn on_task_tool_mutation(
        &self,
        _mutation: TaskToolMutation,
    ) -> BoxFuture<'_, Result<Option<Value>, String>> {
        Box::pin(async { Ok(None) })
    }
}

/// Shared late-bound handle so `pig-daemon` can bind its live `ControlPlaneService`
/// immediately after spawning `AgentHandle`.
#[derive(Clone, Default)]
pub struct ControlPlaneHandle {
    inner: Arc<OnceLock<Arc<dyn ControlPlaneProvider>>>,
}

impl ControlPlaneHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, provider: Arc<dyn ControlPlaneProvider>) -> Result<(), String> {
        self.inner
            .set(provider)
            .map_err(|_| "control plane provider already registered".to_string())
    }

    pub fn get(&self) -> Option<Arc<dyn ControlPlaneProvider>> {
        self.inner.get().cloned()
    }
}

fn require_provider(handle: &ControlPlaneHandle) -> Result<Arc<dyn ControlPlaneProvider>, String> {
    handle.get().ok_or_else(|| {
        "Control plane service is unavailable in this runtime (start via pig-daemon).".to_string()
    })
}

fn format_json_result(value: Value) -> ToolEffect {
    ToolEffect::plain(serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string()))
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn req_str(args: &Value, key: &str) -> Result<String, String> {
    opt_str(args, key).ok_or_else(|| format!("missing required string argument `{key}`"))
}

struct ControlPlaneDevicesList(ControlPlaneHandle);
struct ControlPlaneWorkspacesList(ControlPlaneHandle);
struct ControlPlaneWorktreesList(ControlPlaneHandle);
struct ControlPlaneSessionsList(ControlPlaneHandle);
struct ControlPlaneSessionSearch(ControlPlaneHandle);
struct ControlPlaneSessionCreate(ControlPlaneToolScope);
struct ControlPlaneSessionSend(ControlPlaneToolScope);
struct ControlPlaneSessionRead(ControlPlaneHandle);
struct ControlPlaneSessionWait(ControlPlaneHandle);
struct ControlPlaneSessionStop(ControlPlaneHandle);
struct ControlPlaneBotsList(ControlPlaneHandle);
struct ControlPlaneBotUpsert(ControlPlaneHandle);
struct ControlPlaneBotDelete(ControlPlaneHandle);
struct ControlPlaneChannelsList(ControlPlaneHandle);
struct ControlPlaneChannelUpsert(ControlPlaneHandle);
struct ControlPlaneChannelDelete(ControlPlaneHandle);
struct ControlPlaneChannelMessages(ControlPlaneHandle);
struct ControlPlaneChannelSend(ControlPlaneHandle);
struct ControlPlaneChannelTasks(ControlPlaneHandle);

impl Tool for ControlPlaneDevicesList {
    fn name(&self) -> &str {
        "ControlPlaneDevicesList"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "List this local device and all paired account devices (online status, OS, arch, workspaces).",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            }
        })
    }
    fn execute<'a>(
        &'a self,
        _args: Value,
        _ctx: ToolContext<'a>,
    ) -> BoxFuture<'a, Result<ToolEffect, String>> {
        Box::pin(async move {
            let provider = require_provider(&self.0)?;
            Ok(format_json_result(provider.devices_list().await?))
        })
    }
}

impl Tool for ControlPlaneWorkspacesList {
    fn name(&self) -> &str {
        "ControlPlaneWorkspacesList"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "List registered project workspaces on the local device or a target remote device_id.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string", "description": "Optional remote device_id; omit or pass 'local' for this device." }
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
            let provider = require_provider(&self.0)?;
            let device_id = opt_str(&args, "device_id");
            Ok(format_json_result(provider.workspaces_list(device_id).await?))
        })
    }
}

impl Tool for ControlPlaneWorktreesList {
    fn name(&self) -> &str {
        "ControlPlaneWorktreesList"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "List daemon-managed Git worktrees on this device with branch, linked session_id, live running status, commits ahead, and dirty diff stats. Use this to decide whether to reuse an idle worktree session or spawn a fresh isolated worktree.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "repo_root": { "type": "string", "description": "Optional repository path to filter worktrees for a single project." }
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
            let provider = require_provider(&self.0)?;
            let repo_root = opt_str(&args, "repo_root");
            Ok(format_json_result(provider.worktrees_list(repo_root).await?))
        })
    }
}

impl Tool for ControlPlaneSessionsList {
    fn name(&self) -> &str {
        "ControlPlaneSessionsList"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "List active and recent sessions on the local device or a remote device, including running/pending-approval status.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string", "description": "Optional remote device_id; omit or pass 'local' for this device." }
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
            let provider = require_provider(&self.0)?;
            let device_id = opt_str(&args, "device_id");
            Ok(format_json_result(provider.sessions_list(device_id).await?))
        })
    }
}

impl Tool for ControlPlaneSessionSearch {
    fn name(&self) -> &str {
        "ControlPlaneSessionSearch"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Full-text search across past and active local sessions (titles, user prompts, assistant replies) using the SQLite FTS5 index. Follow up with ControlPlaneSessionRead on a matched session_id to inspect full context.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Keywords or literal phrase to search for (supports English and CJK)." },
                        "workspace": { "type": "string", "description": "Optional workspace path filter; omit to search across all workspaces." },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 30, "description": "Maximum number of hits to return (default 15)." }
                    },
                    "required": ["query"],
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
            let provider = require_provider(&self.0)?;
            let query = req_str(&args, "query")?;
            let workspace = opt_str(&args, "workspace");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(15)
                .clamp(1, 30) as usize;
            Ok(format_json_result(
                provider.session_search(query, workspace, limit).await?,
            ))
        })
    }
}

impl Tool for ControlPlaneSessionCreate {
    fn name(&self) -> &str {
        "ControlPlaneSessionCreate"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Create a new session on a local or remote device under standard Auto sandbox permissions (never FullAccess). Set worktree=true for isolated parallel coding inside a local Git repository (recommended when dispatching project work so the user's primary checkout stays clean).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string", "description": "Optional remote device_id; omit for local device." },
                        "cwd": { "type": "string", "description": "Workspace directory path on the target device (empty for global session)." },
                        "bot_id": { "type": "string", "description": "Optional Bot ID to run the session as; omit for a standard project coding session." },
                        "global": { "type": "boolean", "description": "Set true for a workspace-free global session." },
                        "worktree": { "type": "boolean", "description": "Set true to spawn the session inside a fresh daemon-managed Git worktree branched off cwd (local Git repositories only)." },
                        "branch_name": { "type": "string", "description": "Optional short task/branch slug hint when worktree=true (e.g. 'fix-oauth-refresh')." },
                        "base_branch": { "type": "string", "description": "Optional base git branch or ref to branch from when worktree=true (defaults to HEAD)." }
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
            let provider = require_provider(&self.0.handle)?;
            let device_id = opt_str(&args, "device_id");
            let cwd = opt_str(&args, "cwd").unwrap_or_default();
            let bot_id = opt_str(&args, "bot_id");
            let global = args
                .get("global")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| cwd.is_empty());
            let worktree = args
                .get("worktree")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let branch_name = opt_str(&args, "branch_name");
            let base_branch = opt_str(&args, "base_branch");
            Ok(format_json_result(
                provider
                    .session_create(ControlPlaneSessionCreateParams {
                        device_id,
                        cwd,
                        bot_id,
                        global,
                        worktree,
                        branch_name,
                        base_branch,
                        caller_session_id: self.0.caller_session_id.clone(),
                        caller_bot_id: self.0.caller_bot_id.clone(),
                    })
                    .await?,
            ))
        })
    }
}

impl Tool for ControlPlaneSessionSend {
    fn name(&self) -> &str {
        "ControlPlaneSessionSend"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Dispatch a task message or steer an in-flight session on a local or remote device. Enforces max dispatch depth, allowed_folders guardrails, and target sandbox approvals. With notify_on_complete=true (the default), you do NOT need to block on ControlPlaneSessionWait: your session will automatically receive a structured completion notification (with diff stats and summary) when the target session finishes.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string", "description": "Optional remote device_id; omit for local device." },
                        "session_id": { "type": "string", "description": "Target session_id." },
                        "content": { "type": "string", "description": "Instruction or steer message to deliver." },
                        "delivery": { "type": "string", "enum": ["queue", "steer"], "description": "Delivery mode: queue (default) or steer." },
                        "depth": { "type": "integer", "description": "Current orchestration nesting depth (starts at 1)." },
                        "notify_on_complete": { "type": "boolean", "description": "Automatically push a completion notification back to this session when the target turn finishes (default true). Set false for pure handoff with no callback." }
                    },
                    "required": ["session_id", "content"],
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
            let provider = require_provider(&self.0.handle)?;
            let device_id = opt_str(&args, "device_id");
            let session_id = req_str(&args, "session_id")?;
            let content = req_str(&args, "content")?;
            let delivery = opt_str(&args, "delivery").unwrap_or_else(|| "queue".to_string());
            let depth = args.get("depth").and_then(Value::as_u64).unwrap_or(1) as u32;
            let notify_on_complete = args
                .get("notify_on_complete")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| self.0.caller_session_id.is_some());
            Ok(format_json_result(
                provider
                    .session_send(ControlPlaneSessionSendParams {
                        device_id,
                        session_id,
                        content,
                        delivery,
                        depth,
                        notify_on_complete,
                        caller_session_id: self.0.caller_session_id.clone(),
                        caller_bot_id: self.0.caller_bot_id.clone(),
                    })
                    .await?,
            ))
        })
    }
}

impl Tool for ControlPlaneSessionRead {
    fn name(&self) -> &str {
        "ControlPlaneSessionRead"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Read recent messages, running state, and pending human approvals/questions from a target session.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string", "description": "Optional remote device_id; omit for local device." },
                        "session_id": { "type": "string", "description": "Target session_id." },
                        "limit": { "type": "integer", "description": "Max recent conversation items to return (default 20)." }
                    },
                    "required": ["session_id"],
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
            let provider = require_provider(&self.0)?;
            let device_id = opt_str(&args, "device_id");
            let session_id = req_str(&args, "session_id")?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
            Ok(format_json_result(
                provider.session_read(device_id, session_id, limit).await?,
            ))
        })
    }
}

impl Tool for ControlPlaneSessionWait {
    fn name(&self) -> &str {
        "ControlPlaneSessionWait"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Wait for a target session to finish its active turn, pause for human approval/question (returns needs_input without ever auto-approving), or reach timeout_secs.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string", "description": "Optional remote device_id; omit for local device." },
                        "session_id": { "type": "string", "description": "Target session_id." },
                        "timeout_secs": { "type": "integer", "description": "Max seconds to wait (default 60, max 300)." }
                    },
                    "required": ["session_id"],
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
            let provider = require_provider(&self.0)?;
            let device_id = opt_str(&args, "device_id");
            let session_id = req_str(&args, "session_id")?;
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(60)
                .clamp(1, 300);
            Ok(format_json_result(
                provider
                    .session_wait(device_id, session_id, timeout_secs)
                    .await?,
            ))
        })
    }
}

impl Tool for ControlPlaneSessionStop {
    fn name(&self) -> &str {
        "ControlPlaneSessionStop"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Interrupt a running or runaway session on a local or remote device.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "device_id": { "type": "string", "description": "Optional remote device_id; omit for local device." },
                        "session_id": { "type": "string", "description": "Target session_id to stop." }
                    },
                    "required": ["session_id"],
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
            let provider = require_provider(&self.0)?;
            let device_id = opt_str(&args, "device_id");
            let session_id = req_str(&args, "session_id")?;
            Ok(format_json_result(
                provider.session_stop(device_id, session_id).await?,
            ))
        })
    }
}

impl Tool for ControlPlaneBotsList {
    fn name(&self) -> &str {
        "ControlPlaneBotsList"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "List all configured Bots (builtin and custom), including their bot_id, name, description, default model, and capability flags.",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            }
        })
    }
    fn execute<'a>(
        &'a self,
        _args: Value,
        _ctx: ToolContext<'a>,
    ) -> BoxFuture<'a, Result<ToolEffect, String>> {
        Box::pin(async move {
            let provider = require_provider(&self.0)?;
            Ok(format_json_result(provider.bots_list().await?))
        })
    }
}

impl Tool for ControlPlaneBotUpsert {
    fn name(&self) -> &str {
        "ControlPlaneBotUpsert"
    }
    fn read_only(&self) -> bool {
        false
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Create a new Bot or update an existing Bot profile (name, description, system_prompt, model, and capability flags).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "bot_id": { "type": "string", "description": "Optional stable bot_id slug (lowercase letters, digits, '-' or '_'). Omit when creating to derive from name." },
                        "name": { "type": "string", "description": "Display name of the Bot." },
                        "description": { "type": "string", "description": "Short summary of the Bot's role." },
                        "system_prompt": { "type": "string", "description": "Persona and instructions for the Bot." },
                        "avatar": { "type": "string", "description": "Optional icon/avatar identifier." },
                        "provider_id": { "type": "string", "description": "Optional default provider ID." },
                        "model_id": { "type": "string", "description": "Optional default model ID." },
                        "reasoning_level": { "type": "string", "description": "Optional default reasoning level." },
                        "allowed_folders": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional exclusive workspace allowlist. Empty allows dispatching to any workspace; non-empty restricts this Bot to those folders."
                        },
                        "session_dispatch": { "type": "boolean", "description": "Allow cross-session task dispatch to workspace coding sessions (default true)." },
                        "control_plane": { "type": "boolean", "description": "Allow ControlPlane* orchestration tools (default false)." },
                        "mcp": { "type": "boolean", "description": "Allow MCP tools (default true)." },
                        "skills": { "type": "boolean", "description": "Allow Skill tool (default true)." },
                        "network": { "type": "boolean", "description": "Allow FetchURL tool (default true)." },
                        "browser": { "type": "boolean", "description": "Allow interactive headless CDP Browser tool (default true)." },
                        "desktop": { "type": "boolean", "description": "Allow desktop automation tools (default false)." },
                        "subagents": { "type": "boolean", "description": "Allow Agent/AgentSwarm subagents (default true)." }
                    },
                    "required": ["name"],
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
            let provider = require_provider(&self.0)?;
            Ok(format_json_result(provider.bot_upsert(args).await?))
        })
    }
}

impl Tool for ControlPlaneBotDelete {
    fn name(&self) -> &str {
        "ControlPlaneBotDelete"
    }
    fn read_only(&self) -> bool {
        false
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Delete a custom (non-builtin) Bot by bot_id.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "bot_id": { "type": "string", "description": "Target custom bot_id to delete." }
                    },
                    "required": ["bot_id"],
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
            let provider = require_provider(&self.0)?;
            let bot_id = req_str(&args, "bot_id")?;
            Ok(format_json_result(provider.bot_delete(bot_id).await?))
        })
    }
}

impl Tool for ControlPlaneChannelsList {
    fn name(&self) -> &str {
        "ControlPlaneChannelsList"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "List all multi-Bot team collaboration channels (group chats), including channel_id, name, member_bot_ids, and workspaces.",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }
            }
        })
    }
    fn execute<'a>(
        &'a self,
        _args: Value,
        _ctx: ToolContext<'a>,
    ) -> BoxFuture<'a, Result<ToolEffect, String>> {
        Box::pin(async move {
            let provider = require_provider(&self.0)?;
            Ok(format_json_result(provider.channels_list().await?))
        })
    }
}

impl Tool for ControlPlaneChannelUpsert {
    fn name(&self) -> &str {
        "ControlPlaneChannelUpsert"
    }
    fn read_only(&self) -> bool {
        false
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Create or update a multi-Bot team collaboration channel (group chat) with member_bot_ids and optional bound workspaces.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "channel_id": { "type": "string", "description": "Optional existing channel_id to update; omit to create a new channel." },
                        "name": { "type": "string", "description": "Channel display name." },
                        "description": { "type": "string", "description": "Optional description of the channel's goal." },
                        "member_bot_ids": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "List of member bot_ids participating in this group chat."
                        },
                        "workspaces": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "device_id": { "type": "string" },
                                    "cwd": { "type": "string" }
                                },
                                "required": ["cwd"]
                            },
                            "description": "Optional workspace bindings for this channel."
                        }
                    },
                    "required": ["name", "member_bot_ids"],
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
            let provider = require_provider(&self.0)?;
            Ok(format_json_result(provider.channel_upsert(args).await?))
        })
    }
}

impl Tool for ControlPlaneChannelDelete {
    fn name(&self) -> &str {
        "ControlPlaneChannelDelete"
    }
    fn read_only(&self) -> bool {
        false
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Delete a multi-Bot team channel by channel_id.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "channel_id": { "type": "string", "description": "Target channel_id to delete." }
                    },
                    "required": ["channel_id"],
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
            let provider = require_provider(&self.0)?;
            let channel_id = req_str(&args, "channel_id")?;
            Ok(format_json_result(
                provider.channel_delete(channel_id).await?,
            ))
        })
    }
}

impl Tool for ControlPlaneChannelMessages {
    fn name(&self) -> &str {
        "ControlPlaneChannelMessages"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Read recent messages posted in a multi-Bot team channel.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "channel_id": { "type": "string", "description": "Target channel_id." },
                        "limit": { "type": "integer", "description": "Max recent messages to return (default 30)." }
                    },
                    "required": ["channel_id"],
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
            let provider = require_provider(&self.0)?;
            let channel_id = req_str(&args, "channel_id")?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(30) as usize;
            Ok(format_json_result(
                provider.channel_messages(channel_id, limit).await?,
            ))
        })
    }
}

impl Tool for ControlPlaneChannelSend {
    fn name(&self) -> &str {
        "ControlPlaneChannelSend"
    }
    fn read_only(&self) -> bool {
        false
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Post a message into a multi-Bot team channel and trigger @mention collaboration among member Bots.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "channel_id": { "type": "string", "description": "Target channel_id." },
                        "content": { "type": "string", "description": "Message content (include @bot_id or @BotName to mention specific member Bots)." }
                    },
                    "required": ["channel_id", "content"],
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
            let provider = require_provider(&self.0)?;
            let channel_id = req_str(&args, "channel_id")?;
            let content = req_str(&args, "content")?;
            Ok(format_json_result(
                provider.channel_send(channel_id, content).await?,
            ))
        })
    }
}

impl Tool for ControlPlaneChannelTasks {
    fn name(&self) -> &str {
        "ControlPlaneChannelTasks"
    }
    fn read_only(&self) -> bool {
        true
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "List shared tasks tracked in a multi-Bot team channel.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "channel_id": { "type": "string", "description": "Target channel_id." }
                    },
                    "required": ["channel_id"],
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
            let provider = require_provider(&self.0)?;
            let channel_id = req_str(&args, "channel_id")?;
            Ok(format_json_result(
                provider.channel_tasks(channel_id).await?,
            ))
        })
    }
}

struct ControlPlaneQuestionReply(ControlPlaneToolScope);
impl Tool for ControlPlaneQuestionReply {
    fn name(&self) -> &str {
        "ControlPlaneQuestionReply"
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Answer a pending AskUserQuestion routed to you from a project session you dispatched. Use this when you can answer confidently from your context or memory so the dispatched session continues in the same turn without interrupting the user.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string", "description": "Dispatched target session_id waiting on the question." },
                        "request_id": { "type": "string", "description": "Pending AskUserQuestion request_id." },
                        "answers": {
                            "type": "array",
                            "description": "Answers aligned with the pending questions: either an array of selected option arrays (string[][]) or an array of single answer strings (string[]).",
                            "items": {
                                "oneOf": [
                                    { "type": "string" },
                                    { "type": "array", "items": { "type": "string" } }
                                ]
                            }
                        }
                    },
                    "required": ["session_id", "request_id", "answers"],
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
            let provider = require_provider(&self.0.handle)?;
            let session_id = req_str(&args, "session_id")?;
            let request_id = req_str(&args, "request_id")?;
            let raw_answers = args
                .get("answers")
                .and_then(Value::as_array)
                .ok_or_else(|| "missing required array parameter `answers`".to_string())?;
            let mut answers: Vec<Vec<String>> = Vec::with_capacity(raw_answers.len());
            for entry in raw_answers {
                if let Some(s) = entry.as_str() {
                    let trimmed = s.trim();
                    answers.push(if trimmed.is_empty() {
                        Vec::new()
                    } else {
                        vec![trimmed.to_string()]
                    });
                } else if let Some(arr) = entry.as_array() {
                    let vals = arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    answers.push(vals);
                } else {
                    return Err("each entry in `answers` must be a string or array of strings".into());
                }
            }
            let res = provider
                .question_reply(ControlPlaneQuestionReplyParams {
                    session_id,
                    request_id,
                    answers,
                    caller_session_id: self.0.caller_session_id.clone(),
                    caller_bot_id: self.0.caller_bot_id.clone(),
                })
                .await?;
            Ok(format_json_result(res))
        })
    }
}

struct ControlPlaneQuestionEscalate(ControlPlaneToolScope);
impl Tool for ControlPlaneQuestionEscalate {
    fn name(&self) -> &str {
        "ControlPlaneQuestionEscalate"
    }
    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Escalate a pending AskUserQuestion from a dispatched project session to the user in Needs You when you are unsure or human judgment is required.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "session_id": { "type": "string", "description": "Dispatched target session_id waiting on the question." },
                        "request_id": { "type": "string", "description": "Pending AskUserQuestion request_id." },
                        "reason": { "type": "string", "description": "Short explanation or recommendation shown to the user." }
                    },
                    "required": ["session_id", "request_id"],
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
            let provider = require_provider(&self.0.handle)?;
            let session_id = req_str(&args, "session_id")?;
            let request_id = req_str(&args, "request_id")?;
            let reason = opt_str(&args, "reason");
            let res = provider
                .question_escalate(ControlPlaneQuestionEscalateParams {
                    session_id,
                    request_id,
                    reason,
                    caller_session_id: self.0.caller_session_id.clone(),
                    caller_bot_id: self.0.caller_bot_id.clone(),
                })
                .await?;
            Ok(format_json_result(res))
        })
    }
}

/// Session-dispatch & dispatched-question triage tools granted to Bots with
/// `BotCapabilities::session_dispatch || BotCapabilities::control_plane`.
pub fn session_dispatch_tools_with_scope(scope: ControlPlaneToolScope) -> Vec<Box<dyn Tool>> {
    let handle = scope.handle.clone();
    vec![
        Box::new(ControlPlaneWorkspacesList(handle.clone())),
        Box::new(ControlPlaneWorktreesList(handle.clone())),
        Box::new(ControlPlaneSessionsList(handle.clone())),
        Box::new(ControlPlaneSessionSearch(handle.clone())),
        Box::new(ControlPlaneSessionCreate(scope.clone())),
        Box::new(ControlPlaneSessionSend(scope.clone())),
        Box::new(ControlPlaneSessionRead(handle.clone())),
        Box::new(ControlPlaneSessionWait(handle.clone())),
        Box::new(ControlPlaneSessionStop(handle)),
        Box::new(ControlPlaneQuestionReply(scope.clone())),
        Box::new(ControlPlaneQuestionEscalate(scope)),
    ]
}

/// Global control-plane administration tools granted ONLY when
/// `BotCapabilities::control_plane == true`.
pub fn control_plane_admin_tools_with_scope(scope: ControlPlaneToolScope) -> Vec<Box<dyn Tool>> {
    let handle = scope.handle;
    vec![
        Box::new(ControlPlaneDevicesList(handle.clone())),
        Box::new(ControlPlaneBotsList(handle.clone())),
        Box::new(ControlPlaneBotUpsert(handle.clone())),
        Box::new(ControlPlaneBotDelete(handle.clone())),
        Box::new(ControlPlaneChannelsList(handle.clone())),
        Box::new(ControlPlaneChannelUpsert(handle.clone())),
        Box::new(ControlPlaneChannelDelete(handle.clone())),
        Box::new(ControlPlaneChannelMessages(handle.clone())),
        Box::new(ControlPlaneChannelSend(handle.clone())),
        Box::new(ControlPlaneChannelTasks(handle)),
    ]
}

/// Build the full set of Control-Plane meta-tools bound to `scope`.
pub fn control_plane_tools_with_scope(scope: ControlPlaneToolScope) -> Vec<Box<dyn Tool>> {
    let mut tools = session_dispatch_tools_with_scope(scope.clone());
    tools.extend(control_plane_admin_tools_with_scope(scope));
    tools
}

/// Build the full set of Control-Plane meta-tools without a bound caller session.
pub fn control_plane_tools(handle: ControlPlaneHandle) -> Vec<Box<dyn Tool>> {
    control_plane_tools_with_scope(ControlPlaneToolScope {
        handle,
        caller_session_id: None,
        caller_bot_id: None,
    })
}

// ---- Runtime Safety Guards & Multi-Bot Routing Helpers ----

/// Extract ordered, deduplicated `@mention` target Bot IDs from `text` matching either
/// `@bot_id` or `@BotName` (case-insensitive) among `members`, excluding `exclude_bot_id`.
pub fn parse_bot_mentions(
    text: &str,
    members: &[BotProfile],
    exclude_bot_id: Option<&str>,
) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut hits: Vec<(usize, String)> = Vec::new();
    for bot in members {
        if exclude_bot_id.is_some_and(|ex| ex == bot.bot_id) {
            continue;
        }
        let id_needle = format!("@{}", bot.bot_id.to_ascii_lowercase());
        let name_needle = format!("@{}", bot.name.to_ascii_lowercase());
        let compact_name = format!(
            "@{}",
            bot.name.to_ascii_lowercase().replace(' ', "")
        );
        let pos = [id_needle, name_needle, compact_name]
            .into_iter()
            .filter(|needle| needle.len() > 1)
            .filter_map(|needle| find_mention_boundary(&lower, &needle))
            .min();
        if let Some(idx) = pos {
            hits.push((idx, bot.bot_id.clone()));
        }
    }
    hits.sort_by_key(|(idx, _)| *idx);
    let mut seen = HashSet::new();
    hits.into_iter()
        .filter_map(|(_, id)| seen.insert(id.clone()).then_some(id))
        .collect()
}

/// Parse `@mentions` in a human channel message, additionally recognizing
/// `@all` / `@everyone` to address every member in the channel.
pub fn parse_human_mentions(text: &str, members: &[BotProfile]) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    if find_mention_boundary(&lower, "@all").is_some()
        || find_mention_boundary(&lower, "@everyone").is_some()
    {
        return members.iter().map(|b| b.bot_id.clone()).collect();
    }
    parse_bot_mentions(text, members, None)
}

/// Detect a bot-to-bot chatter cycle such as a repeated handoff edge (`A -> B -> A -> B`)
/// or a 3-way loop (`A -> B -> C -> A`) within the current human trigger so the channel
/// pauses cleanly for human review while still allowing one review round-trip (`A -> B -> A`).
pub fn closes_mention_ring(recent_speakers: &[String], candidate: &str) -> bool {
    let n = recent_speakers.len();
    if n < 2 {
        return false;
    }
    let last = &recent_speakers[n - 1];
    // Repeated directed handoff (e.g. A -> B already happened, now A -> B again).
    if recent_speakers
        .windows(2)
        .any(|w| w[0] == *last && w[1] == candidate)
    {
        return true;
    }
    // Multi-bot cycle (e.g. A -> B -> C -> A).
    if n >= 3 && recent_speakers[..n - 1].iter().any(|s| s == candidate) {
        return true;
    }
    false
}

fn find_mention_boundary(haystack: &str, needle: &str) -> Option<usize> {
    let mut offset = 0usize;
    while let Some(rel) = haystack[offset..].find(needle) {
        let pos = offset + rel;
        let before_ok = pos == 0
            || !haystack[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        let end = pos + needle.len();
        let after_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if before_ok && after_ok {
            return Some(pos);
        }
        offset = pos + 1;
    }
    None
}

/// Detect whether a tool call executes an irreversible external side effect
/// (so restart recovery refuses to auto-replay it).
pub fn is_external_side_effect(tool_name: &str, arguments: &str) -> bool {
    if matches!(
        tool_name,
        "ControlPlaneSessionSend" | "ControlPlaneChannelSend"
    ) {
        return true;
    }
    let lower_args = arguments.to_ascii_lowercase();
    if matches!(tool_name, "ExecCommand" | "Bash" | "Shell") {
        let patterns = [
            "git push",
            "gh pr create",
            "gh issue create",
            "gh release create",
            "cargo publish",
            "npm publish",
            "curl -x post",
            "curl -x put",
            "curl -x delete",
            "curl --request post",
            "sendmail",
            "mail -s",
        ];
        if patterns.iter().any(|p| lower_args.contains(p)) {
            return true;
        }
    }
    if tool_name.starts_with("mcp__") {
        let lower_tool = tool_name.to_ascii_lowercase();
        if ["send", "post", "publish", "deploy", "email", "notify", "webhook"]
            .iter()
            .any(|k| lower_tool.contains(k))
        {
            return true;
        }
    }
    false
}

/// Loop / Stall Guard enforcing runtime circuit-breaker constraints:
/// - Trips when `stall_count >= max_stall_turns` (default 2 consecutive no-tool continuations)
/// - Trips when `consecutive_error_count >= max_repeated_tool_errors` (default 3 identical errors)
#[derive(Clone, Debug)]
pub struct StallGuard {
    limits: ControlPlaneLimits,
    pub stall_count: u32,
    pub consecutive_error_count: u32,
    pub last_error_signature: Option<String>,
}

impl StallGuard {
    pub fn new(limits: ControlPlaneLimits) -> Self {
        Self {
            limits,
            stall_count: 0,
            consecutive_error_count: 0,
            last_error_signature: None,
        }
    }

    pub fn record_turn_progress(&mut self, effective_tool_calls: u32) -> Result<(), String> {
        if effective_tool_calls == 0 {
            self.stall_count += 1;
            if self.stall_count >= self.limits.max_stall_turns {
                return Err(format!(
                    "Stall guard tripped: {} consecutive continuation turns with no effective tool calls.",
                    self.stall_count
                ));
            }
        } else {
            self.stall_count = 0;
        }
        Ok(())
    }

    pub fn record_tool_success(&mut self) {
        self.consecutive_error_count = 0;
        self.last_error_signature = None;
    }

    pub fn record_tool_error(&mut self, tool: &str, error: &str) -> Result<(), String> {
        let sig = format!("{tool}:{}", error.trim().chars().take(160).collect::<String>());
        if self.last_error_signature.as_deref() == Some(sig.as_str()) {
            self.consecutive_error_count += 1;
        } else {
            self.last_error_signature = Some(sig.clone());
            self.consecutive_error_count = 1;
        }
        if self.consecutive_error_count >= self.limits.max_repeated_tool_errors {
            return Err(format!(
                "Loop guard tripped: tool `{tool}` failed with the same error {} times consecutively.",
                self.consecutive_error_count
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedTaskUpdate {
    pub task_id: String,
    pub status: TaskStatus,
    pub summary: Option<String>,
}

/// Parse optional structured `[TASK_UPDATE: id=<id> status=<status> summary=<text>]`
/// directives from a Bot's channel reply so members can update the Shared Task Board.
pub fn parse_task_updates(text: &str) -> Vec<ParsedTaskUpdate> {
    let mut updates = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed
            .strip_prefix("[TASK_UPDATE:")
            .and_then(|s| s.strip_suffix(']'))
        else {
            continue;
        };
        let rest = rest.trim();
        let mut task_id = String::new();
        let mut status: Option<TaskStatus> = None;
        let mut summary: Option<String> = None;
        if let Some((head, tail)) = rest.split_once("summary=") {
            summary = Some(tail.trim().to_string()).filter(|s| !s.is_empty());
            for tok in head.split_whitespace() {
                if let Some(v) = tok.strip_prefix("id=") {
                    task_id = v.trim().to_string();
                } else if let Some(v) = tok.strip_prefix("status=") {
                    status = parse_task_status(v.trim());
                }
            }
        } else {
            for tok in rest.split_whitespace() {
                if let Some(v) = tok.strip_prefix("id=") {
                    task_id = v.trim().to_string();
                } else if let Some(v) = tok.strip_prefix("status=") {
                    status = parse_task_status(v.trim());
                }
            }
        }
        if !task_id.is_empty()
            && let Some(status) = status
        {
            updates.push(ParsedTaskUpdate {
                task_id,
                status,
                summary,
            });
        }
    }
    updates
}

/// Strip `[TASK_UPDATE: ...]` control directive lines from a Bot's public channel message.
pub fn strip_task_updates(text: &str) -> String {
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !(trimmed.starts_with("[TASK_UPDATE:") && trimmed.ends_with(']'))
        })
        .collect();
    kept.join("\n").trim().to_string()
}

fn parse_task_status(raw: &str) -> Option<TaskStatus> {
    match raw.to_ascii_lowercase().as_str() {
        "todo" => Some(TaskStatus::Todo),
        "in_progress" | "in-progress" => Some(TaskStatus::InProgress),
        "in_review" | "in-review" | "review" => Some(TaskStatus::InReview),
        "blocked" => Some(TaskStatus::Blocked),
        "done" | "completed" => Some(TaskStatus::Done),
        "cancelled" | "canceled" => Some(TaskStatus::Cancelled),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pig_protocol::BotCapabilities;

    fn sample_bot(id: &str, name: &str) -> BotProfile {
        BotProfile {
            bot_id: id.to_string(),
            name: name.to_string(),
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
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn parses_ordered_mentions_by_id_and_name_excluding_self() {
        let members = vec![
            sample_bot("pig-orchestrator", "Orchestrator"),
            sample_bot("pig-coder", "Pig Coder"),
            sample_bot("pig-architect", "Architect"),
        ];
        let found = parse_bot_mentions(
            "Hi @Architect please review, then hand off to @pig-coder and @Orchestrator.",
            &members,
            Some("pig-orchestrator"),
        );
        assert_eq!(found, vec!["pig-architect", "pig-coder"]);
    }

    #[test]
    fn detects_irreversible_external_side_effects() {
        assert!(is_external_side_effect(
            "ExecCommand",
            r#"{"command":"git push origin main"}"#
        ));
        assert!(is_external_side_effect(
            "mcp__slack__send_message",
            r#"{"text":"done"}"#
        ));
        assert!(!is_external_side_effect(
            "ExecCommand",
            r#"{"command":"cargo test --workspace"}"#
        ));
    }

    #[test]
    fn stall_guard_trips_on_no_progress_and_repeated_identical_errors() {
        let mut guard = StallGuard::new(ControlPlaneLimits::default());
        assert!(guard.record_turn_progress(0).is_ok());
        assert!(guard.record_turn_progress(0).is_err());

        let mut err_guard = StallGuard::new(ControlPlaneLimits::default());
        assert!(err_guard.record_tool_error("ExecCommand", "permission denied").is_ok());
        assert!(err_guard.record_tool_error("ExecCommand", "permission denied").is_ok());
        assert!(err_guard.record_tool_error("ExecCommand", "permission denied").is_err());

        err_guard.record_tool_success();
        assert_eq!(err_guard.consecutive_error_count, 0);
    }

    #[test]
    fn parses_structured_task_board_updates() {
        let parsed = parse_task_updates(
            "Finished tests.\n[TASK_UPDATE: id=t-1 status=done summary=All 22 tests passed]\n",
        );
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].task_id, "t-1");
        assert_eq!(parsed[0].status, TaskStatus::Done);
        assert_eq!(parsed[0].summary.as_deref(), Some("All 22 tests passed"));
        assert_eq!(
            strip_task_updates(
                "Finished tests.\n[TASK_UPDATE: id=t-1 status=done summary=All 22 tests passed]\n"
            ),
            "Finished tests."
        );
    }

    #[test]
    fn parses_all_mentions_and_detects_mention_rings() {
        let members = vec![
            sample_bot("a", "Alpha"),
            sample_bot("b", "Beta"),
            sample_bot("c", "Gamma"),
        ];
        assert_eq!(
            parse_human_mentions("@all please chime in", &members),
            vec!["a", "b", "c"]
        );
        // One review round-trip A -> B -> A is allowed.
        assert!(!closes_mention_ring(&["a".into(), "b".into()], "a"));
        // Repeated handoff edge A -> B -> A -> B is a ring.
        assert!(closes_mention_ring(
            &["a".into(), "b".into(), "a".into()],
            "b"
        ));
        // 3-bot circle A -> B -> C -> A is a ring.
        assert!(closes_mention_ring(
            &["a".into(), "b".into(), "c".into()],
            "a"
        ));
    }
}
