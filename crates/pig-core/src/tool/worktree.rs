use super::*;

pub const WORKTREE_TOOL: &str = "Worktree";

pub(crate) struct WorktreeTool;

impl Tool for WorktreeTool {
    fn name(&self) -> &str {
        WORKTREE_TOOL
    }

    fn read_only(&self) -> bool {
        false
    }

    fn schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "function",
            "function": {
                "name": WORKTREE_TOOL,
                "description": "Manage daemon-isolated Git worktrees for coding tasks without touching the user's primary repository checkout. \
                    Actions: `create` (branch a fresh isolated worktree under Pig Code's managed directory and grant this session write access inside it), \
                    `list` (list active managed worktrees), `status` (inspect commits ahead and changed files vs base), \
                    `discard` (remove a managed worktree). Prefer `create` whenever you need to edit code in a Git repository from a Bot or parallel task so the user's main checkout stays clean for review.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["create", "list", "status", "discard"],
                            "description": "Worktree operation to perform."
                        },
                        "repo_path": {
                            "type": "string",
                            "description": "Path to the target Git repository (defaults to the current working directory)."
                        },
                        "task": {
                            "type": "string",
                            "description": "Short task slug used to name the new branch (e.g. `fix-login-bug`) for `create`."
                        },
                        "base_ref": {
                            "type": "string",
                            "description": "Optional base branch or commit ref for `create` (defaults to HEAD)."
                        },
                        "id": {
                            "type": "string",
                            "description": "Managed worktree ID for `status` or `discard`."
                        },
                        "delete_branch": {
                            "type": "boolean",
                            "description": "When `action` is `discard`, also force-delete the worktree's branch (default true)."
                        }
                    },
                    "required": ["action"]
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        Box::pin(async move {
            if !ctx.state.env.is_local() {
                return Err(
                    "Worktree tool currently supports local repositories only.".to_string(),
                );
            }
            let data_dir = ctx
                .state
                .data_dir()
                .map(Path::to_path_buf)
                .ok_or_else(|| "Worktree tool requires a configured data directory.".to_string())?;
            let action = args["action"]
                .as_str()
                .ok_or_else(|| "Worktree requires `action`".to_string())?
                .to_string();
            let repo_path_arg = args["repo_path"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(crate::bots::expand_user_path);
            let target_path = repo_path_arg.clone().unwrap_or_else(|| ctx.cwd.to_path_buf());
            let task_hint = args["task"].as_str().map(str::to_string);
            let base_ref = args["base_ref"].as_str().map(str::to_string);
            let id_arg = args["id"].as_str().map(str::to_string);
            let delete_branch = args["delete_branch"].as_bool().unwrap_or(true);
            let session_id = ctx.state.session_id.clone();
            let store = ctx.state.task_store.clone();
            let state = ctx.state.clone();

            tokio::task::spawn_blocking(move || match action.as_str() {
                "create" => {
                    let wt = crate::worktree::create_worktree(
                        &data_dir,
                        &target_path,
                        task_hint.as_deref(),
                        base_ref.as_deref(),
                        Some(&session_id),
                        None,
                    )?;
                    if let Some(store) = &store {
                        let _ = store.lock().expect("store lock").insert_worktree(&wt);
                    }
                    state.add_dynamic_rw_root(wt.worktree_path.clone());
                    let summary = serde_json::json!({
                        "id": wt.id,
                        "repo_root": wt.repo_root,
                        "worktree_path": wt.worktree_path,
                        "branch": wt.branch,
                        "base_branch": wt.base_branch,
                        "base_sha": wt.base_sha,
                        "note": "Write access is now granted inside `worktree_path` for file tools and ExecCommand(workdir=worktree_path). Make all edits inside `worktree_path` — never modify `repo_root` directly."
                    });
                    Ok(ToolEffect::plain(
                        serde_json::to_string_pretty(&summary).unwrap_or_default(),
                    ))
                }
                "list" => {
                    let repo_filter = match &repo_path_arg {
                        Some(p) => Some(crate::worktree::resolve_repo_root(p)?),
                        None => crate::worktree::resolve_repo_root(&target_path).ok(),
                    };
                    let entries = if let Some(store) = &store {
                        store
                            .lock()
                            .expect("store lock")
                            .list_worktrees(repo_filter.as_deref())
                    } else {
                        Vec::new()
                    };
                    let statuses: Vec<_> = entries
                        .iter()
                        .map(crate::worktree::inspect_worktree)
                        .collect();
                    Ok(ToolEffect::plain(
                        serde_json::to_string_pretty(&statuses).unwrap_or_default(),
                    ))
                }
                "status" => {
                    let store = store.ok_or_else(|| "Worktree store unavailable".to_string())?;
                    let wt = {
                        let guard = store.lock().expect("store lock");
                        if let Some(id) = id_arg.as_deref() {
                            guard.get_worktree(id)
                        } else {
                            guard.get_worktree_by_path(&target_path)
                        }
                    }
                    .ok_or_else(|| "Managed worktree not found".to_string())?;
                    let status = crate::worktree::inspect_worktree(&wt);
                    Ok(ToolEffect::plain(
                        serde_json::to_string_pretty(&status).unwrap_or_default(),
                    ))
                }
                "discard" => {
                    let id = id_arg
                        .as_deref()
                        .ok_or_else(|| "Worktree `discard` requires `id`".to_string())?;
                    let store = store.ok_or_else(|| "Worktree store unavailable".to_string())?;
                    let wt = store
                        .lock()
                        .expect("store lock")
                        .get_worktree(id)
                        .ok_or_else(|| format!("Managed worktree `{id}` not found"))?;
                    crate::worktree::discard_worktree(&wt, delete_branch)?;
                    let _ = store.lock().expect("store lock").delete_worktree(id);
                    Ok(ToolEffect::plain(format!(
                        "Removed managed worktree `{}` (branch `{}`{}).",
                        wt.id,
                        wt.branch,
                        if delete_branch { " deleted" } else { " kept" }
                    )))
                }
                other => Err(format!(
                    "Unknown Worktree action `{other}` (expected create, list, status, or discard)"
                )),
            })
            .await
            .map_err(|error| format!("Worktree task failed: {error}"))?
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn all_registered_tools_have_valid_function_schema() {
        for tool in crate::tool::all() {
            let schema = tool.schema();
            assert_eq!(
                schema["type"].as_str(),
                Some("function"),
                "tool `{}` schema must have top-level `type: \"function\"`",
                tool.name()
            );
            assert_eq!(
                schema["function"]["name"].as_str(),
                Some(tool.name()),
                "tool `{}` schema must set `function.name` matching Tool::name()",
                tool.name()
            );
            assert!(
                schema["function"]["description"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty()),
                "tool `{}` schema must include a non-empty `function.description`",
                tool.name()
            );
            assert_eq!(
                schema["function"]["parameters"]["type"].as_str(),
                Some("object"),
                "tool `{}` schema must set `function.parameters.type == \"object\"`",
                tool.name()
            );
        }
    }
}
