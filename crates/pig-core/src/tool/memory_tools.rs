//! Dedicated structured memory tools (`MemoryUpdate` and `MemorySearch`)
//! decoupled from workspace `cwd`, remote execution backends, and file sandboxes.
//!
//! All memory writes go through [`crate::memory::apply_memory_update`] on the
//! host's local `data_dir`, guaranteeing secret redaction, atomic writes,
//! `until` expiration, and hard budget/archive maintenance even in global
//! (no-workspace) or remote SSH/WSL/Docker sessions.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Tool, ToolContext, ToolEffect};
use crate::control_plane::BoxFuture;
use crate::memory::{
    MemoryUpdateRequest, apply_memory_update, bot_memory_dir, search_memory_roots,
    shared_memory_dir, today, workspace_memory_dir,
};

/// Active host memory scopes available to a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryToolScope {
    pub data_dir: PathBuf,
    pub bot_id: Option<String>,
    pub workspace_cwd: Option<PathBuf>,
    pub shared_scope: Option<String>,
}

impl MemoryToolScope {
    fn resolve_write_target(&self, requested: Option<&str>) -> Result<(&'static str, PathBuf, String), String> {
        let pick = requested.map(str::trim).filter(|s| !s.is_empty());
        match pick {
            Some("bot") => {
                let bot_id = self
                    .bot_id
                    .as_deref()
                    .ok_or_else(|| "no Bot is bound to this session; use scope=\"workspace\" or scope=\"shared\"".to_string())?;
                Ok((
                    "bot",
                    bot_memory_dir(&self.data_dir, bot_id),
                    format!("Bot Memory ({bot_id})"),
                ))
            }
            Some("workspace") => {
                let cwd = self.workspace_cwd.as_deref().ok_or_else(|| {
                    "this is a global session with no bound workspace; use scope=\"bot\" or scope=\"shared\"".to_string()
                })?;
                Ok((
                    "workspace",
                    workspace_memory_dir(&self.data_dir, cwd),
                    "Memory".to_string(),
                ))
            }
            Some("shared") => {
                let scope = self.shared_scope.as_deref().ok_or_else(|| {
                    "no shared Team Channel memory is bound to this session; use scope=\"bot\" or scope=\"workspace\"".to_string()
                })?;
                Ok((
                    "shared",
                    shared_memory_dir(&self.data_dir, scope),
                    format!("Shared Memory ({scope})"),
                ))
            }
            Some(other) => Err(format!(
                "invalid memory scope `{other}` — expected `bot`, `workspace`, or `shared`"
            )),
            None => {
                if let Some(bot_id) = self.bot_id.as_deref() {
                    Ok((
                        "bot",
                        bot_memory_dir(&self.data_dir, bot_id),
                        format!("Bot Memory ({bot_id})"),
                    ))
                } else if let Some(cwd) = self.workspace_cwd.as_deref() {
                    Ok((
                        "workspace",
                        workspace_memory_dir(&self.data_dir, cwd),
                        "Memory".to_string(),
                    ))
                } else if let Some(scope) = self.shared_scope.as_deref() {
                    Ok((
                        "shared",
                        shared_memory_dir(&self.data_dir, scope),
                        format!("Shared Memory ({scope})"),
                    ))
                } else {
                    Err("no active memory scope is available for this session".to_string())
                }
            }
        }
    }

    fn resolve_read_roots(&self, requested: Option<&str>) -> Result<Vec<(&'static str, PathBuf)>, String> {
        let pick = requested.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("all");
        let mut out = Vec::new();
        match pick {
            "all" => {
                if let Some(bot_id) = self.bot_id.as_deref() {
                    out.push(("bot", bot_memory_dir(&self.data_dir, bot_id)));
                }
                if let Some(cwd) = self.workspace_cwd.as_deref() {
                    out.push(("workspace", workspace_memory_dir(&self.data_dir, cwd)));
                }
                if let Some(scope) = self.shared_scope.as_deref() {
                    out.push(("shared", shared_memory_dir(&self.data_dir, scope)));
                }
            }
            "bot" => {
                let bot_id = self
                    .bot_id
                    .as_deref()
                    .ok_or_else(|| "no Bot is bound to this session".to_string())?;
                out.push(("bot", bot_memory_dir(&self.data_dir, bot_id)));
            }
            "workspace" => {
                let cwd = self
                    .workspace_cwd
                    .as_deref()
                    .ok_or_else(|| "this session has no bound workspace".to_string())?;
                out.push(("workspace", workspace_memory_dir(&self.data_dir, cwd)));
            }
            "shared" => {
                let scope = self
                    .shared_scope
                    .as_deref()
                    .ok_or_else(|| "no shared Team Channel memory is bound to this session".to_string())?;
                out.push(("shared", shared_memory_dir(&self.data_dir, scope)));
            }
            other => {
                return Err(format!(
                    "invalid memory scope `{other}` — expected `all`, `bot`, `workspace`, or `shared`"
                ));
            }
        }
        if out.is_empty() {
            return Err("no active memory scope is available for this session".to_string());
        }
        Ok(out)
    }
}

struct MemoryUpdateTool(MemoryToolScope);
struct MemorySearchTool(MemoryToolScope);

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

impl Tool for MemoryUpdateTool {
    fn name(&self) -> &str {
        "MemoryUpdate"
    }

    fn read_only(&self) -> bool {
        false
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Update persistent long-term memory (Bot personal memory, Workspace memory, or Team Channel shared memory) directly without touching workspace files. Works in global, remote SSH/WSL/Docker, and local sessions with automatic secret redaction, atomic writes, expiration (`until`), and archive rotation. Prefer this over Write/Edit for memory.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["append", "replace", "supersede", "remove", "forget"],
                            "description": "`append` adds a dated entry (and indexes new topic files in MEMORY.md); `replace` edits an exact unique `old_text`; `supersede` strikes through `old_text` and appends the updated fact; `remove` deletes a unique `old_text`; `forget` sweeps all memory files for `old_text`."
                        },
                        "text": {
                            "type": "string",
                            "description": "New memory text for `append`, `replace`, or `supersede` (plain fact without bullet or date)."
                        },
                        "old_text": {
                            "type": "string",
                            "description": "Exact existing passage for `replace`/`supersede`/`remove`, or keyword/phrase for `forget`."
                        },
                        "scope": {
                            "type": "string",
                            "enum": ["bot", "workspace", "shared"],
                            "description": "Target memory scope. Use `shared` in Team Channels for durable cross-bot decisions; defaults to `bot` when a Bot is active, otherwise `workspace`."
                        },
                        "topic": {
                            "type": "string",
                            "description": "Optional topic filename (e.g. `control-plane-tools.md`); omit to update `MEMORY.md` directly."
                        },
                        "until": {
                            "type": "string",
                            "description": "Optional `YYYY-MM-DD` expiry date for temporary facts (automatically archived after that date)."
                        }
                    },
                    "required": ["action"],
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
            let action = opt_str(&args, "action")
                .ok_or_else(|| "missing required parameter `action`".to_string())?;
            let scope_req = opt_str(&args, "scope");
            let (scope_label, root, heading) =
                self.0.resolve_write_target(scope_req.as_deref())?;
            let req = MemoryUpdateRequest {
                action,
                text: opt_str(&args, "text"),
                old_text: opt_str(&args, "old_text"),
                topic: opt_str(&args, "topic"),
                until: opt_str(&args, "until"),
            };
            let current_day = today();
            let outcome = apply_memory_update(&root, &heading, req, &current_day)?;
            Ok(format_json(json!({
                "scope": scope_label,
                "action": outcome.action,
                "file": outcome.file,
                "touched_files": outcome.touched_files,
                "removed_count": outcome.removed_count,
                "redacted_count": outcome.redacted_count,
                "archived_entries": outcome.archived_entries,
                "budget": outcome.budget,
            })))
        })
    }
}

impl Tool for MemorySearchTool {
    fn name(&self) -> &str {
        "MemorySearch"
    }

    fn read_only(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name(),
                "description": "Search, list, or read persistent memory files (Bot personal memory, Workspace memory, Team Channel shared memory, topic notes, and `archive.md`) directly without requiring a local workspace or Read tool.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Keywords to search across memory files. Omit (along with `file`) to list all memory files and budget telemetry."
                        },
                        "file": {
                            "type": "string",
                            "description": "Optional specific memory filename to read in full (e.g. `MEMORY.md`, `control-plane-tools.md`, or `archive.md`)."
                        },
                        "scope": {
                            "type": "string",
                            "enum": ["all", "bot", "workspace", "shared"],
                            "description": "Memory scope to search (default `all`)."
                        },
                        "include_archive": {
                            "type": "boolean",
                            "description": "Whether to include `archive.md` entries (default true)."
                        },
                        "limit": {
                            "type": "integer",
                            "description": "Max matching passages to return (default 8, max 20)."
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
            let scope_req = opt_str(&args, "scope");
            let roots_owned = self.0.resolve_read_roots(scope_req.as_deref())?;
            let root_refs: Vec<(&str, &std::path::Path)> = roots_owned
                .iter()
                .map(|(label, path)| (*label, path.as_path()))
                .collect();
            let query = opt_str(&args, "query");
            let file = opt_str(&args, "file");
            let include_archive = args
                .get("include_archive")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(8) as usize;
            let current_day = today();
            let result = search_memory_roots(
                &root_refs,
                query.as_deref(),
                file.as_deref(),
                include_archive,
                limit,
                &current_day,
            )?;
            Ok(format_json(result))
        })
    }
}

/// Build the dedicated memory tools (`MemoryUpdate` and `MemorySearch`) bound to `scope`.
pub fn memory_tools(scope: MemoryToolScope) -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(MemoryUpdateTool(scope.clone())),
        Box::new(MemorySearchTool(scope)),
    ]
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::task::SessionToolState;
    use crate::tool::{ChangeTracker, ToolContext};

    #[tokio::test]
    async fn memory_update_and_search_work_in_global_empty_cwd_session() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!(
            "pig-memory-tools-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&data_dir).expect("data_dir");

        let scope = MemoryToolScope {
            data_dir: data_dir.clone(),
            bot_id: Some("pig-orchestrator".to_string()),
            workspace_cwd: None,
            shared_scope: None,
        };
        let update_tool = MemoryUpdateTool(scope.clone());
        let search_tool = MemorySearchTool(scope);

        let state = SessionToolState::for_test();
        let mut tracker = ChangeTracker::default();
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

        // 1. Append to a topic file with an API key (must redact + auto-index in MEMORY.md).
        let res = update_tool
            .execute(
                json!({
                    "action": "append",
                    "topic": "control-plane-tools",
                    "text": "Always call ControlPlaneBotsList first. Never leak sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456.",
                    "until": "2099-12-31"
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("append topic");
        let parsed: Value = serde_json::from_str(&res.output).expect("parse append json");
        assert_eq!(parsed["scope"], "bot");
        assert_eq!(parsed["file"], "control-plane-tools.md");
        assert!(parsed["redacted_count"].as_u64().unwrap_or(0) >= 1);
        assert!(
            parsed["touched_files"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v == "MEMORY.md")),
            "new topic must auto-register a pointer in MEMORY.md: {parsed}"
        );

        // 2. Search across memory (Chinese + English) and verify secret was redacted.
        let found = search_tool
            .execute(
                json!({ "query": "ControlPlaneBotsList" }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("search");
        let found_json: Value = serde_json::from_str(&found.output).expect("parse search");
        let matches = found_json["matches"].as_array().expect("matches array");
        assert!(!matches.is_empty(), "expected match: {found_json}");
        assert!(
            !found.output.contains("sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456"),
            "secret must never persist in memory"
        );

        // 3. Supersede an entry in MEMORY.md and read it back via MemorySearch(file=...).
        let _ = update_tool
            .execute(
                json!({
                    "action": "append",
                    "text": "Prefer terse bullet points."
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("append index");
        let _ = update_tool
            .execute(
                json!({
                    "action": "supersede",
                    "old_text": "Prefer terse bullet points.",
                    "text": "Prefer Chinese structured tables."
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("supersede index");
        let read_index = search_tool
            .execute(json!({ "file": "MEMORY.md" }), make_ctx(&mut tracker, &state))
            .await
            .expect("read index");
        assert!(read_index.output.contains("~~"));
        assert!(read_index.output.contains("Prefer Chinese structured tables."));

        // 4. Forget sweeps both topic file and index.
        let forgot = update_tool
            .execute(
                json!({
                    "action": "forget",
                    "old_text": "control-plane-tools"
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("forget");
        let forgot_json: Value = serde_json::from_str(&forgot.output).expect("parse forget");
        assert!(forgot_json["removed_count"].as_u64().unwrap_or(0) >= 1);

        // 5. Requesting scope="workspace" in a global session returns a clear error.
        let err = match update_tool
            .execute(
                json!({
                    "action": "append",
                    "scope": "workspace",
                    "text": "Should fail"
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
        {
            Err(err) => err,
            Ok(_) => panic!("workspace scope must fail in global session"),
        };
        assert!(err.contains("global session"), "unexpected err: {err}");

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[tokio::test]
    async fn memory_update_and_search_support_shared_team_scope() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!(
            "pig-shared-memory-tools-{}-{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&data_dir).expect("data_dir");

        let scope = MemoryToolScope {
            data_dir: data_dir.clone(),
            bot_id: Some("pig-coder".to_string()),
            workspace_cwd: None,
            shared_scope: Some("team-release".to_string()),
        };
        let update_tool = MemoryUpdateTool(scope.clone());
        let search_tool = MemorySearchTool(scope);

        let state = SessionToolState::for_test();
        let mut tracker = ChangeTracker::default();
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

        let res = update_tool
            .execute(
                json!({
                    "action": "append",
                    "scope": "shared",
                    "topic": "release-checklist",
                    "text": "Run cargo test --workspace before tagging. Secret: ghp_1234567890abcdefghijklmnopqrstuvwxyz1234"
                }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("append shared memory");
        let parsed: Value = serde_json::from_str(&res.output).expect("parse shared append");
        assert_eq!(parsed["scope"], "shared");
        assert_eq!(parsed["file"], "release-checklist.md");
        assert!(parsed["redacted_count"].as_u64().unwrap_or(0) >= 1);

        let found = search_tool
            .execute(
                json!({ "scope": "shared", "query": "cargo test" }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("search shared memory");
        let found_json: Value = serde_json::from_str(&found.output).expect("parse shared search");
        let matches = found_json["matches"].as_array().expect("matches array");
        assert!(!matches.is_empty(), "expected shared match: {found_json}");
        assert_eq!(matches[0]["scope"], "shared");
        assert!(!found.output.contains("ghp_1234567890abcdefghijklmnopqrstuvwxyz1234"));

        // Searching with scope="all" also discovers shared team memory entries.
        let found_all = search_tool
            .execute(
                json!({ "scope": "all", "query": "cargo test" }),
                make_ctx(&mut tracker, &state),
            )
            .await
            .expect("search all memory");
        assert!(found_all.output.contains("release-checklist.md"));

        let _ = std::fs::remove_dir_all(&data_dir);
    }
}
