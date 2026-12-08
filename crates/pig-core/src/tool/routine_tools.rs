//! Structured routine tools:
//! - Execution outcome tool (`RoutineFinish`) used during automated routine runs.
//! - Conversational management tools (`RoutineList`, `RoutineCreate`, `RoutineUpdate`,
//!   `RoutineDelete`) allowing users to create and manage routines naturally in chat.

use std::collections::hash_map::RandomState;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use pig_protocol::{Routine, RoutineChannel, RoutineSchedule};
use serde_json::{Value, json};

use super::{Tool, ToolContext, ToolEffect};
use crate::routines::{ROUTINE_FINISH_TOOL, compute_next_run_ms, validate_routine};
use crate::store::Store;

static ROUTINE_ID_SEQ: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn random_u64() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(now_ms());
    hasher.write_u64(ROUTINE_ID_SEQ.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    hasher.finish()
}

fn next_routine_id() -> String {
    format!("rt_{:016x}", random_u64())
}

fn generate_webhook_secret() -> String {
    format!("whsec_{:016x}{:016x}", random_u64(), random_u64())
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn format_json(value: Value) -> ToolEffect {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    ToolEffect::plain(text)
}

fn parse_channel(raw: &str) -> Result<RoutineChannel, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "alongside" => Ok(RoutineChannel::Alongside),
        "in_chat" | "in-chat" | "inchat" => Ok(RoutineChannel::InChat),
        other => Err(format!(
            "invalid channel `{other}` — expected `alongside` or `in_chat`"
        )),
    }
}

fn parse_schedule(args: &Value, now: u64) -> Result<RoutineSchedule, String> {
    let kind = opt_str(args, "schedule_kind")
        .ok_or_else(|| "missing required parameter `schedule_kind` (`cron`, `interval`, `once`, or `webhook`)".to_string())?
        .to_ascii_lowercase();
    match kind.as_str() {
        "cron" => {
            let expression = opt_str(args, "cron_expression")
                .ok_or_else(|| "cron schedule requires `cron_expression` (5-field UTC cron, e.g. `0 9 * * 1-5`)".to_string())?;
            Ok(RoutineSchedule::Cron { expression })
        }
        "interval" => {
            let every_secs = args
                .get("every_secs")
                .and_then(Value::as_u64)
                .or_else(|| {
                    args.get("every_minutes")
                        .and_then(Value::as_u64)
                        .map(|m| m.saturating_mul(60))
                })
                .ok_or_else(|| "interval schedule requires `every_secs` (or `every_minutes`)".to_string())?;
            Ok(RoutineSchedule::Interval { every_secs })
        }
        "once" => {
            let run_at_ms = args
                .get("run_at_ms")
                .and_then(Value::as_u64)
                .or_else(|| {
                    args.get("in_minutes")
                        .and_then(Value::as_u64)
                        .map(|m| now.saturating_add(m.saturating_mul(60_000)))
                })
                .ok_or_else(|| "once schedule requires `run_at_ms` (or `in_minutes`)".to_string())?;
            Ok(RoutineSchedule::Once { run_at_ms })
        }
        "webhook" => {
            let secret_token = opt_str(args, "secret_token").unwrap_or_else(generate_webhook_secret);
            Ok(RoutineSchedule::Webhook { secret_token })
        }
        other => Err(format!(
            "invalid schedule_kind `{other}` — expected `cron`, `interval`, `once`, or `webhook`"
        )),
    }
}

fn resolve_routine_ref(store: &Store, target: &str) -> Result<Routine, String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("missing required parameter `routine`".to_string());
    }
    if let Some(found) = store.get_routine(trimmed) {
        return Ok(found);
    }
    let lower = trimmed.to_ascii_lowercase();
    let matches: Vec<Routine> = store
        .list_routines(None, None, false)
        .into_iter()
        .filter(|r| r.name.trim().to_ascii_lowercase() == lower)
        .collect();
    if matches.len() == 1 {
        return Ok(matches.into_iter().next().expect("single match"));
    }
    if matches.len() > 1 {
        let ids: Vec<String> = matches.iter().map(|r| r.routine_id.clone()).collect();
        return Err(format!(
            "multiple routines match name `{trimmed}` ({}) — specify `routine_id`",
            ids.join(", ")
        ));
    }
    Err(format!("routine `{trimmed}` was not found"))
}

fn routine_summary_json(r: &Routine) -> Value {
    json!({
        "routine_id": r.routine_id,
        "name": r.name,
        "prompt": r.prompt,
        "schedule": r.schedule,
        "channel": r.channel,
        "enabled": r.enabled,
        "bot_id": r.bot_id,
        "cwd": r.cwd,
        "team_channel_id": r.team_channel_id,
        "team_thread_id": r.team_thread_id,
        "precheck_command": r.precheck_command,
        "provider_id": r.provider_id,
        "model_id": r.model_id,
        "reasoning_level": r.reasoning_level,
        "quiet_when_no_update": r.quiet_when_no_update,
        "next_run_at_ms": r.next_run_at_ms,
        "last_run_at_ms": r.last_run_at_ms,
        "last_status": r.last_status,
    })
}

/// Active session binding for conversational Routine management tools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoutineToolScope {
    pub data_dir: PathBuf,
    pub channel_id: Option<String>,
    pub bot_id: Option<String>,
    pub workspace_cwd: Option<String>,
}

/// Structured completion tool for automated routines (`outcome: "quiet" | "failed"`).
pub struct RoutineFinishTool;

struct RoutineListTool(RoutineToolScope);
struct RoutineCreateTool(RoutineToolScope);
struct RoutineUpdateTool(RoutineToolScope);
struct RoutineDeleteTool(RoutineToolScope);

/// Construct the conversational Routine management tool set for a root session.
pub fn routine_management_tools(scope: RoutineToolScope) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(RoutineListTool(scope.clone())),
        Box::new(RoutineCreateTool(scope.clone())),
        Box::new(RoutineUpdateTool(scope.clone())),
        Box::new(RoutineDeleteTool(scope)),
    ]
}

impl Tool for RoutineFinishTool {
    fn name(&self) -> &'static str {
        ROUTINE_FINISH_TOOL
    }

    fn read_only(&self) -> bool {
        true
    }

    fn is_shell(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": ROUTINE_FINISH_TOOL,
                "description": "ONLY call during an automated Routine execution (prompted with `[Routine: ...]`) to record a structured `quiet` (nothing needs user attention) or `failed` (check/dependency failed) outcome.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "outcome": {
                            "type": "string",
                            "enum": ["quiet", "failed"],
                            "description": "`quiet` marks the run silent with no unread badge or channel spam; `failed` marks the run failed with an explicit error."
                        },
                        "reason": {
                            "type": "string",
                            "description": "Brief summary of what was checked (optional for `quiet`, required for `failed`)."
                        },
                        "details": {
                            "type": "string",
                            "description": "Optional diagnostic details or stderr excerpt when `outcome` is `failed`."
                        }
                    },
                    "required": ["outcome"]
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        Box::pin(async move {
            let outcome = opt_str(&args, "outcome")
                .ok_or_else(|| "missing required parameter `outcome` (`quiet` or `failed`)".to_string())?
                .to_ascii_lowercase();
            let reason = opt_str(&args, "reason").unwrap_or_default();
            let details = opt_str(&args, "details");
            match outcome.as_str() {
                "quiet" => Ok(ToolEffect::plain(
                    json!({
                        "outcome": "quiet",
                        "reason": reason,
                    })
                    .to_string(),
                )),
                "failed" => {
                    if reason.is_empty() {
                        return Err("`reason` is required when outcome is `failed`".to_string());
                    }
                    Ok(ToolEffect::plain(
                        json!({
                            "outcome": "failed",
                            "reason": reason,
                            "details": details,
                        })
                        .to_string(),
                    ))
                }
                other => Err(format!(
                    "invalid outcome `{other}` — expected `quiet` or `failed`"
                )),
            }
        })
    }
}

impl Tool for RoutineListTool {
    fn name(&self) -> &'static str {
        "RoutineList"
    }

    fn read_only(&self) -> bool {
        true
    }

    fn is_shell(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": "RoutineList",
                "description": "List persistent scheduled or webhook Routines. Defaults to the current session scope (Team Channel, Bot, or Project workspace); pass `scope=\"all\"` to list all routines across Pig Code.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "scope": {
                            "type": "string",
                            "enum": ["current", "all"],
                            "description": "Filter scope: `current` (default) lists routines matching the active channel/bot/workspace; `all` lists every routine."
                        },
                        "team_channel_id": {
                            "type": "string",
                            "description": "Optional Team Channel ID filter."
                        },
                        "bot_id": {
                            "type": "string",
                            "description": "Optional Bot ID filter."
                        }
                    },
                    "required": []
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        let scope = self.0.clone();
        Box::pin(async move {
            let store = Store::open(&scope.data_dir)?;
            let scope_mode = opt_str(&args, "scope").unwrap_or_else(|| "current".to_string());
            let explicit_channel = opt_str(&args, "team_channel_id");
            let explicit_bot = opt_str(&args, "bot_id");

            let routines = if scope_mode.eq_ignore_ascii_case("all") {
                store.list_routines_filtered(
                    explicit_bot.as_deref(),
                    None,
                    explicit_channel.as_deref(),
                    false,
                )
            } else if let Some(cid) = explicit_channel.or(scope.channel_id.clone()) {
                store.list_routines_filtered(None, None, Some(&cid), false)
            } else if let Some(bid) = explicit_bot.or(scope.bot_id.clone()) {
                store.list_routines_filtered(Some(&bid), None, None, false)
            } else if let Some(cwd) = scope.workspace_cwd.as_deref() {
                store.list_routines_filtered(None, Some(cwd), None, true)
            } else {
                store.list_routines(None, None, false)
            };

            let items: Vec<Value> = routines.iter().map(routine_summary_json).collect();
            Ok(format_json(json!({
                "count": items.len(),
                "routines": items,
            })))
        })
    }
}

impl Tool for RoutineCreateTool {
    fn name(&self) -> &'static str {
        "RoutineCreate"
    }

    fn read_only(&self) -> bool {
        false
    }

    fn is_shell(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": "RoutineCreate",
                "description": "Create a persistent scheduled or webhook Routine directly from conversation. Automatically binds to the current Team Channel, Bot, or Project workspace unless overridden. Supports optional zero-token `precheck_command`, Team Channel delivery, and model/reasoning overrides.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "Concise human-readable name for the routine."
                        },
                        "prompt": {
                            "type": "string",
                            "description": "Instructions the routine executes when triggered."
                        },
                        "schedule_kind": {
                            "type": "string",
                            "enum": ["cron", "interval", "once", "webhook"],
                            "description": "Trigger type."
                        },
                        "cron_expression": {
                            "type": "string",
                            "description": "Required when `schedule_kind` is `cron`. Standard 5-field UTC cron expression (e.g. `0 9 * * 1-5`)."
                        },
                        "every_secs": {
                            "type": "integer",
                            "description": "Repeat interval in seconds (>= 10) when `schedule_kind` is `interval`."
                        },
                        "every_minutes": {
                            "type": "integer",
                            "description": "Convenience repeat interval in minutes when `schedule_kind` is `interval`."
                        },
                        "run_at_ms": {
                            "type": "integer",
                            "description": "Epoch timestamp in ms when `schedule_kind` is `once`."
                        },
                        "in_minutes": {
                            "type": "integer",
                            "description": "Convenience delay in minutes from now when `schedule_kind` is `once`."
                        },
                        "secret_token": {
                            "type": "string",
                            "description": "Optional webhook secret (>= 8 chars) when `schedule_kind` is `webhook`; auto-generated if omitted."
                        },
                        "precheck_command": {
                            "type": "string",
                            "description": "Optional local shell command run before scheduled/webhook turns. Exit 0 proceeds; non-zero skips with 0 LLM tokens."
                        },
                        "channel": {
                            "type": "string",
                            "enum": ["alongside", "in_chat"],
                            "description": "Execution channel (`alongside` default, or `in_chat`)."
                        },
                        "team_channel_id": {
                            "type": "string",
                            "description": "Optional Team Channel ID to bind and post non-quiet results into."
                        },
                        "bot_id": {
                            "type": "string",
                            "description": "Optional Bot ID to run this routine."
                        },
                        "cwd": {
                            "type": "string",
                            "description": "Optional workspace path."
                        },
                        "provider_id": {
                            "type": "string",
                            "description": "Optional provider ID override."
                        },
                        "model_id": {
                            "type": "string",
                            "description": "Optional model ID override."
                        },
                        "reasoning_level": {
                            "type": "string",
                            "enum": ["low", "medium", "high"],
                            "description": "Optional reasoning level override."
                        },
                        "quiet_when_no_update": {
                            "type": "boolean",
                            "description": "Stay silent when nothing needs attention (default true)."
                        },
                        "enabled": {
                            "type": "boolean",
                            "description": "Whether the routine starts enabled (default true)."
                        }
                    },
                    "required": ["name", "prompt", "schedule_kind"]
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        let scope = self.0.clone();
        Box::pin(async move {
            let now = now_ms();
            let name = opt_str(&args, "name")
                .ok_or_else(|| "missing required parameter `name`".to_string())?;
            let prompt = opt_str(&args, "prompt")
                .ok_or_else(|| "missing required parameter `prompt`".to_string())?;
            let schedule = parse_schedule(&args, now)?;
            let channel = match opt_str(&args, "channel") {
                Some(raw) => parse_channel(&raw)?,
                None => RoutineChannel::Alongside,
            };
            let team_channel_id = opt_str(&args, "team_channel_id").or(scope.channel_id.clone());
            let bot_id = opt_str(&args, "bot_id").or_else(|| {
                if team_channel_id.is_some() {
                    None
                } else {
                    scope.bot_id.clone()
                }
            });
            let cwd = opt_str(&args, "cwd").or(scope.workspace_cwd.clone());
            let enabled = args.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            let quiet_when_no_update = args
                .get("quiet_when_no_update")
                .and_then(Value::as_bool)
                .unwrap_or(true);

            let next_run_at_ms = if enabled {
                compute_next_run_ms(&schedule, now, None)?
            } else {
                None
            };

            let routine = Routine {
                routine_id: next_routine_id(),
                name,
                prompt,
                bot_id,
                cwd,
                team_channel_id: team_channel_id.clone(),
                team_thread_id: None,
                target_session_id: None,
                schedule,
                channel: if team_channel_id.is_some() {
                    RoutineChannel::Alongside
                } else {
                    channel
                },
                precheck_command: opt_str(&args, "precheck_command"),
                provider_id: opt_str(&args, "provider_id"),
                model_id: opt_str(&args, "model_id"),
                reasoning_level: opt_str(&args, "reasoning_level"),
                quiet_when_no_update,
                approval_timeout_secs: 1800,
                expires_at_ms: None,
                enabled,
                next_run_at_ms,
                last_run_at_ms: None,
                last_status: None,
                created_at_ms: now,
                updated_at_ms: now,
            };
            validate_routine(&routine)?;
            let store = Store::open(&scope.data_dir)?;
            let saved = store.upsert_routine(&routine)?;
            Ok(format_json(json!({
                "created": true,
                "routine": routine_summary_json(&saved),
            })))
        })
    }
}

impl Tool for RoutineUpdateTool {
    fn name(&self) -> &'static str {
        "RoutineUpdate"
    }

    fn read_only(&self) -> bool {
        false
    }

    fn is_shell(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": "RoutineUpdate",
                "description": "Update an existing Routine by `routine` (`routine_id` or unique name). Supports pausing/resuming (`enabled`), editing prompt/schedule/precheck/model/channel delivery.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "routine": {
                            "type": "string",
                            "description": "Target `routine_id` or exact routine name."
                        },
                        "name": { "type": "string" },
                        "prompt": { "type": "string" },
                        "enabled": { "type": "boolean" },
                        "schedule_kind": {
                            "type": "string",
                            "enum": ["cron", "interval", "once", "webhook"]
                        },
                        "cron_expression": { "type": "string" },
                        "every_secs": { "type": "integer" },
                        "every_minutes": { "type": "integer" },
                        "run_at_ms": { "type": "integer" },
                        "in_minutes": { "type": "integer" },
                        "secret_token": { "type": "string" },
                        "precheck_command": {
                            "type": "string",
                            "description": "Set to empty string to clear precheck."
                        },
                        "team_channel_id": {
                            "type": "string",
                            "description": "Set to empty string to clear Team Channel delivery."
                        },
                        "provider_id": { "type": "string" },
                        "model_id": { "type": "string" },
                        "reasoning_level": { "type": "string" },
                        "quiet_when_no_update": { "type": "boolean" }
                    },
                    "required": ["routine"]
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        let scope = self.0.clone();
        Box::pin(async move {
            let target = opt_str(&args, "routine")
                .or_else(|| opt_str(&args, "routine_id"))
                .ok_or_else(|| "missing required parameter `routine`".to_string())?;
            let store = Store::open(&scope.data_dir)?;
            let mut routine = resolve_routine_ref(&store, &target)?;
            let now = now_ms();
            let mut schedule_changed = false;

            if let Some(name) = opt_str(&args, "name") {
                routine.name = name;
            }
            if let Some(prompt) = opt_str(&args, "prompt") {
                routine.prompt = prompt;
            }
            if let Some(enabled) = args.get("enabled").and_then(Value::as_bool) {
                routine.enabled = enabled;
                schedule_changed = true;
            }
            if args.get("schedule_kind").is_some() {
                routine.schedule = parse_schedule(&args, now)?;
                schedule_changed = true;
            }
            if let Some(raw) = args.get("precheck_command").and_then(Value::as_str) {
                let trimmed = raw.trim();
                routine.precheck_command = (!trimmed.is_empty()).then(|| trimmed.to_string());
            }
            if let Some(raw) = args.get("team_channel_id").and_then(Value::as_str) {
                let trimmed = raw.trim();
                routine.team_channel_id = (!trimmed.is_empty()).then(|| trimmed.to_string());
                if routine.team_channel_id.is_none() {
                    routine.team_thread_id = None;
                }
            }
            if let Some(raw) = args.get("provider_id").and_then(Value::as_str) {
                let trimmed = raw.trim();
                routine.provider_id = (!trimmed.is_empty()).then(|| trimmed.to_string());
            }
            if let Some(raw) = args.get("model_id").and_then(Value::as_str) {
                let trimmed = raw.trim();
                routine.model_id = (!trimmed.is_empty()).then(|| trimmed.to_string());
            }
            if let Some(raw) = args.get("reasoning_level").and_then(Value::as_str) {
                let trimmed = raw.trim();
                routine.reasoning_level = (!trimmed.is_empty()).then(|| trimmed.to_string());
            }
            if let Some(quiet) = args.get("quiet_when_no_update").and_then(Value::as_bool) {
                routine.quiet_when_no_update = quiet;
            }

            if schedule_changed {
                routine.next_run_at_ms = if routine.enabled {
                    compute_next_run_ms(&routine.schedule, now, routine.expires_at_ms)?
                } else {
                    None
                };
            }
            routine.updated_at_ms = now;
            validate_routine(&routine)?;
            let saved = store.upsert_routine(&routine)?;
            Ok(format_json(json!({
                "updated": true,
                "routine": routine_summary_json(&saved),
            })))
        })
    }
}

impl Tool for RoutineDeleteTool {
    fn name(&self) -> &'static str {
        "RoutineDelete"
    }

    fn read_only(&self) -> bool {
        false
    }

    fn is_shell(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": "RoutineDelete",
                "description": "Delete a persistent Routine by `routine` (`routine_id` or exact unique name).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "routine": {
                            "type": "string",
                            "description": "Target `routine_id` or exact routine name."
                        }
                    },
                    "required": ["routine"]
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: Value,
        _ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        let scope = self.0.clone();
        Box::pin(async move {
            let target = opt_str(&args, "routine")
                .or_else(|| opt_str(&args, "routine_id"))
                .ok_or_else(|| "missing required parameter `routine`".to_string())?;
            let store = Store::open(&scope.data_dir)?;
            let routine = resolve_routine_ref(&store, &target)?;
            let deleted = store.delete_routine(&routine.routine_id)?;
            Ok(format_json(json!({
                "deleted": deleted,
                "routine_id": routine.routine_id,
                "name": routine.name,
            })))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::{AdditionalPermissions, SandboxOverride, SandboxProfile, SessionToolState};
    use crate::tool::ChangeTracker;

    #[tokio::test]
    async fn routine_management_tools_crud_roundtrip() {
        let root = std::env::temp_dir().join(format!(
            "pig-routine-tools-{}-{}",
            std::process::id(),
            now_ms()
        ));
        std::fs::create_dir_all(&root).expect("temp dir");
        let scope = RoutineToolScope {
            data_dir: root.clone(),
            channel_id: Some("ch-ops".into()),
            bot_id: None,
            workspace_cwd: Some(root.display().to_string()),
        };

        fn make_ctx<'a>(
            cwd: &'a std::path::Path,
            tracker: &'a mut ChangeTracker,
            state: &'a SessionToolState,
        ) -> ToolContext<'a> {
            ToolContext {
                cwd,
                tracker,
                state,
                fs_grant: None,
                sandbox_override: SandboxOverride::default(),
                sandbox_profile: SandboxProfile::WorkspaceWrite,
                additional_permissions: AdditionalPermissions::default(),
            }
        }

        let mut tracker = ChangeTracker::default();
        let state = SessionToolState::for_test();

        // Create webhook routine (auto-generates secret_token and binds channel_id).
        let create = RoutineCreateTool(scope.clone());
        let created = create
            .execute(
                json!({
                    "name": "CI Failure Watcher",
                    "prompt": "Check CI logs and post failing tests.",
                    "schedule_kind": "webhook",
                    "precheck_command": "git status --porcelain"
                }),
                make_ctx(&root, &mut tracker, &state),
            )
            .await
            .expect("create routine");
        let created_json: Value = serde_json::from_str(&created.output).expect("parse json");
        let rid = created_json["routine"]["routine_id"]
            .as_str()
            .expect("routine_id")
            .to_string();
        assert_eq!(created_json["routine"]["team_channel_id"], "ch-ops");
        assert!(
            created_json["routine"]["schedule"]["secret_token"]
                .as_str()
                .expect("token")
                .starts_with("whsec_")
        );

        // List routines in scope.
        let list = RoutineListTool(scope.clone());
        let listed = list
            .execute(json!({}), make_ctx(&root, &mut tracker, &state))
            .await
            .expect("list routines");
        let listed_json: Value = serde_json::from_str(&listed.output).expect("parse list");
        assert_eq!(listed_json["count"], 1);

        // Update by name -> switch to cron and pause.
        let update = RoutineUpdateTool(scope.clone());
        let updated = update
            .execute(
                json!({
                    "routine": "CI Failure Watcher",
                    "schedule_kind": "cron",
                    "cron_expression": "0 9 * * 1-5",
                    "enabled": false
                }),
                make_ctx(&root, &mut tracker, &state),
            )
            .await
            .expect("update routine");
        let updated_json: Value = serde_json::from_str(&updated.output).expect("parse update");
        assert_eq!(updated_json["routine"]["routine_id"], rid);
        assert_eq!(updated_json["routine"]["enabled"], false);
        assert_eq!(updated_json["routine"]["schedule"]["kind"], "cron");

        // Delete by id.
        let del = RoutineDeleteTool(scope.clone());
        let deleted = del
            .execute(json!({ "routine": rid }), make_ctx(&root, &mut tracker, &state))
            .await
            .expect("delete routine");
        let deleted_json: Value = serde_json::from_str(&deleted.output).expect("parse delete");
        assert_eq!(deleted_json["deleted"], true);

        let _ = std::fs::remove_dir_all(&root);
    }
}
