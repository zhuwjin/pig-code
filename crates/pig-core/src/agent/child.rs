//! One preparation pipeline for every child kind.
//!
//! A foreground Agent call, a background Agent, and each AgentSwarm item all
//! resolve the same trust decision, profile, model, narrowed tool set, MCP
//! inheritance, media projection and JSONL context here. The managed
//! lifecycle (writer claim, session-tree slot, registry settlement, panic cleanup)
//! stays in `session::subagent`; this module never starts a driver.

use std::path::{Path, PathBuf};

use pig_provider::{ChatMsg, ResolvedModel};

use super::AgentWriterGuard;
use super::*;
use crate::config::{RuntimeConfig, WorkspaceTrust};
use crate::job::SessionToolState;

/// Immutable session-level inputs for child preparation.
pub(crate) struct ChildPrepCtx<'a> {
    /// Parent workspace used for trust, profiles and delegation policy.
    pub(crate) cwd: &'a Path,
    /// Optional explicit child workspace; worktree takes precedence over none.
    pub(crate) child_cwd: Option<PathBuf>,
    pub(crate) worktree: bool,
    pub(crate) data_dir: &'a Path,
    pub(crate) git_snapshot: Option<&'a str>,
    /// Skills/AGENTS.md sections frozen for the session (injected into the
    /// child system prompt; the same copy as the main agent).
    pub(crate) skills_prompt: &'a str,
    pub(crate) agents_prompt: &'a str,
    /// One resolved runtime view (trust + provider/model capabilities) for
    /// every child in this batch; `None` = config not loaded (inherit only).
    pub(crate) runtime: Option<&'a RuntimeConfig>,
    pub(crate) parent_config: &'a ResolvedModel,
    /// Root conversation that owns storage and events.
    pub(crate) session_id: &'a str,
    /// Immediate caller, which differs from the root for nested delegation.
    pub(crate) parent_agent_id: &'a str,
    pub(crate) parent_delegation_depth: u32,
    pub(crate) max_delegation_depth: u32,
    pub(crate) max_agents_per_session: usize,
    /// The direct parent's profile allowlist; None means unrestricted.
    pub(crate) allowed_subagents: Option<&'a [String]>,
    /// Permission state captured from the parent for this activation. Known
    /// approvals remain shared separately; this is the child's fixed scope.
    pub(crate) parent_permissions: pig_protocol::PermissionSettings,
    /// Live parent history used only by an explicit fork-context creation.
    pub(crate) parent_history: &'a [ChatMsg],
    /// Current profile listing used by delegation tools when this child may
    /// itself become a parent.
    pub(crate) profiles_summary: &'a str,
    /// Session state: writer claims and running-conflict detection for resume
    /// entries.
    pub(crate) state: &'a SessionToolState,
    /// Session MCP handle (None = not connected): MCP tools enter the child
    /// tool set per the inheritance rule.
    pub(crate) mcp: Option<&'a std::sync::Arc<crate::mcp::McpManager>>,
    pub(crate) plugin_tools: crate::plugins::PluginToolset,
}

/// Fully resolved, resource-independent policy for one child. Every creation
/// and resume path builds this before `Session` assembly; the values captured
/// here do not change underneath an active run.
pub(crate) struct ResolvedChildPolicy {
    pub(crate) profile: AgentProfile,
    pub(crate) model: ResolvedModel,
    pub(crate) max_turns: usize,
    pub(crate) delegation_depth: u32,
    pub(crate) context_mode: crate::rollout::ChildContextMode,
    pub(crate) output_schema: Option<serde_json::Value>,
    pub(crate) inherited_record_count: Option<usize>,
    pub(crate) permissions: pig_protocol::PermissionSettings,
    /// Inheritance-rule snapshot (same policy for every child kind).
    pub(crate) mcp_inherits_all: bool,
    /// Workspace-trust decision for project skills (the same value that
    /// admitted project profiles and the skill listing in the child prompt).
    pub(crate) trusted: bool,
}

/// One fully prepared child: resolved policy plus the history, tools and
/// exclusive context writer needed to drive it.
pub(crate) struct ChildPrep {
    pub(crate) agent_id: String,
    pub(crate) run_id: String,
    pub(crate) parent_agent_id: String,
    pub(crate) cwd: PathBuf,
    pub(crate) policy: ResolvedChildPolicy,
    pub(crate) tools: Vec<Box<dyn crate::tool::Tool>>,
    pub(crate) schemas: Vec<serde_json::Value>,
    pub(crate) history: Vec<ChatMsg>,
    pub(crate) jsonl: PathBuf,
    pub(crate) profiles_summary: String,
    pub(crate) description: String,
    /// Session MCP handle (None = not connected): the concurrent driving
    /// closure fetches the inherited tools at GateCtx assembly time.
    pub(crate) mcp: Option<std::sync::Arc<crate::mcp::McpManager>>,
    pub(crate) plugin_tools: crate::plugins::PluginToolset,
    /// Exclusive JSONL writer claim, taken before the first context write and
    /// released when the driver ends (including cancellation/panic).
    pub(crate) writer: AgentWriterGuard,
}

impl ChildPrep {
    pub(crate) fn run_metadata(&self) -> crate::job::AgentRunMetadata {
        crate::job::AgentRunMetadata {
            agent_id: self.agent_id.clone(),
            run_id: self.run_id.clone(),
            parent_agent_id: Some(self.parent_agent_id.clone()),
            delegation_depth: self.policy.delegation_depth,
            profile: self.policy.profile.name.clone(),
            usage: (0, 0, 0),
        }
    }
}

/// Batch preparation result for one swarm item: a failure does not affect
/// other items (recorded as a preparation-phase failure at aggregation).
pub(crate) enum SwarmPrep {
    Ready(Box<ChildPrep>),
    Failed { description: String, error: String },
}

/// A preparation failure that must either fail the whole Agent/AgentSwarm
/// call (shared tool/profile/path errors) or only the affected item (its own
/// context write). This mirrors the single-Agent fail callback and the old
/// per-item settlement without string inspection.
#[derive(Debug)]
pub(crate) enum ChildPrepError {
    CallLevel(String),
    ItemLevel(String),
}

impl ChildPrepError {
    pub(crate) fn message(self) -> String {
        match self {
            Self::CallLevel(message) | Self::ItemLevel(message) => message,
        }
    }
}

struct ChildTools {
    tools: Vec<Box<dyn crate::tool::Tool>>,
    schemas: Vec<serde_json::Value>,
    mcp_inherits_all: bool,
    trusted: bool,
}

impl ResolvedChildPolicy {
    fn new(
        profile: AgentProfile,
        model: ResolvedModel,
        ctx: &ChildPrepCtx<'_>,
        delegation_depth: u32,
        context_mode: crate::rollout::ChildContextMode,
        inherited_record_count: Option<usize>,
        tools: &ChildTools,
    ) -> Self {
        Self {
            max_turns: profile.max_turns.unwrap_or(DEFAULT_MAX_TURNS),
            profile,
            model,
            delegation_depth,
            context_mode,
            output_schema: None,
            inherited_record_count,
            permissions: ctx.parent_permissions,
            mcp_inherits_all: tools.mcp_inherits_all,
            trusted: tools.trusted,
        }
    }
}

/// Resolve the child model through the one resolved runtime view: `None`
/// inherits the parent endpoint; an explicit model/level is strict. Without a
/// runtime snapshot, inheriting still works but an explicit model cannot be
/// resolved.
pub(crate) fn resolve_child_config(
    ctx: &ChildPrepCtx<'_>,
    profile: &AgentProfile,
) -> Result<ResolvedModel, String> {
    match ctx.runtime {
        Some(runtime) => runtime
            .resolve_subagent_model(
                ctx.parent_config,
                profile.model.as_deref(),
                profile.thought_level.as_deref(),
                &profile.name,
            )
            .map_err(String::from),
        None if profile.model.is_some() => {
            Err("App config not loaded; cannot resolve the subagent's specified model".to_string())
        }
        None => Ok(ctx.parent_config.clone()),
    }
}

fn profile_allows(profile: &AgentProfile, name: &str) -> bool {
    match &profile.tools {
        None => true,
        Some(tools) => tools.iter().any(|tool| tool == "*" || tool == name),
    }
}

fn validate_child_profile(ctx: &ChildPrepCtx<'_>, profile: &AgentProfile) -> Result<(), String> {
    let Some(allowed) = ctx.allowed_subagents else {
        return Ok(());
    };
    if allowed
        .iter()
        .any(|candidate| candidate == "*" || candidate == &profile.name)
    {
        return Ok(());
    }
    Err(format!(
        "Subagent type \"{}\" is not allowed by the parent profile. Allowed subagent types: {}",
        profile.name,
        if allowed.is_empty() {
            "(none)".to_string()
        } else {
            allowed.join(", ")
        }
    ))
}

fn check_agent_budget(ctx: &ChildPrepCtx<'_>) -> Result<(), String> {
    let agents = ctx.state.agents.child_count();
    let max = ctx.max_agents_per_session;
    if agents >= max {
        return Err(format!(
            "The session already has {agents} child agents, reaching [agents].max_agents_per_session={max}. Resume an existing agent instead of creating another one."
        ));
    }
    Ok(())
}

fn validate_child_depth(ctx: &ChildPrepCtx<'_>, depth: u32) -> Result<(), String> {
    if depth > ctx.max_delegation_depth {
        return Err(format!(
            "Delegation depth {depth} exceeds the configured max_delegation_depth={}. Resume or spawn is refused; increase [agents].max_delegation_depth to allow it.",
            ctx.max_delegation_depth
        ));
    }
    Ok(())
}

/// Build the child prompt and narrowed tool set. Every child kind uses this
/// exact path: profile tools ∩ all - forbidden, MCP/plugin inheritance by the
/// write-capability rule, the trust-gated Skill tool, collision validation and
/// schemas derived from the final tool list. Delegation tools are added only
/// when both the profile and the remaining depth budget allow them.
fn child_tools(
    ctx: &ChildPrepCtx<'_>,
    profile: &AgentProfile,
    child_config: &ResolvedModel,
    delegation_depth: u32,
    cwd: &Path,
) -> Result<ChildTools, String> {
    let all_tools: Vec<Box<dyn crate::tool::Tool>> = crate::tool::all();
    let all_names: Vec<String> = all_tools.iter().map(|t| t.name().to_string()).collect();
    let keep = child_tool_set(
        profile,
        &all_names,
        crate::tool::MediaCapabilities::new(child_config.input_image, child_config.input_pdf),
    );
    let mut tools: Vec<Box<dyn crate::tool::Tool>> = all_tools
        .into_iter()
        .filter(|t| keep.iter().any(|name| name == t.name()))
        .collect();
    let mcp_inherits_all = child_inherits_all_mcp(&keep);
    if let Some(mcp) = ctx.mcp {
        tools.extend(mcp.child_tools(mcp_inherits_all));
    }
    tools.extend(
        ctx.plugin_tools
            .tools_filtered(&crate::plugins::PluginToolFilter::default())
            .into_iter()
            .filter(|tool| mcp_inherits_all || tool.read_only()),
    );
    let trusted = ctx
        .runtime
        .is_some_and(|runtime| runtime.trust().admits(ctx.cwd));
    // Skill is supplied to every child (same cross-profile default as MCP):
    // bodies load on demand and the child prompt lists the same skills. The
    // trust decision must match the listing that made a skill visible.
    tools.push(Box::new(crate::tool::SkillTool::new_trusted(
        cwd,
        &ctx.plugin_tools.registry(),
        trusted,
    )));
    if delegation_depth < ctx.max_delegation_depth {
        if profile_allows(profile, "Agent") {
            tools.push(Box::new(crate::tool::AgentTool::from_summary(
                ctx.profiles_summary,
            )));
        }
        if profile_allows(profile, "AgentSwarm") {
            tools.push(Box::new(crate::tool::AgentSwarmTool::from_summary(
                ctx.profiles_summary,
            )));
        }
        if profile_allows(profile, "SendMessage") {
            tools.push(Box::new(crate::tool::SendMessageTool));
        }
    }
    validate_child_tool_names(&tools)?;
    let schemas = tools
        .iter()
        .map(|t| crate::tool::schema_with_strict(t.as_ref()))
        .collect();
    Ok(ChildTools {
        tools,
        schemas,
        mcp_inherits_all,
        trusted,
    })
}

fn fresh_history(
    ctx: &ChildPrepCtx<'_>,
    profile: &AgentProfile,
    prompt: &str,
    cwd: &Path,
) -> Vec<ChatMsg> {
    let access = crate::prompt::access_line(ctx.parent_permissions, false, cwd, ctx.state);
    vec![
        ChatMsg::system(crate::prompt::subagent_system_prompt_with_access(
            profile,
            cwd,
            ctx.git_snapshot,
            ctx.agents_prompt,
            ctx.skills_prompt,
            Some(&access),
        )),
        ChatMsg::user(prompt.to_string()),
    ]
}

fn fork_history(
    ctx: &ChildPrepCtx<'_>,
    profile: &AgentProfile,
    prompt: &str,
    cwd: &Path,
) -> Vec<ChatMsg> {
    let access = crate::prompt::access_line(ctx.parent_permissions, false, cwd, ctx.state);
    // Preserve the parent's system prompt verbatim when available so forked
    // children share the parent's KV-cache prefix instead of invalidating it.
    let parent_system = ctx
        .parent_history
        .first()
        .filter(|message| message.role == "system")
        .cloned();
    let reused_parent_system = parent_system.is_some();
    let mut history = vec![parent_system.unwrap_or_else(|| {
        ChatMsg::system(crate::prompt::subagent_system_prompt_with_access(
            profile,
            cwd,
            ctx.git_snapshot,
            ctx.agents_prompt,
            ctx.skills_prompt,
            Some(&access),
        ))
    })];
    history.extend(
        ctx.parent_history
            .iter()
            .filter(|message| message.role != "system")
            .cloned(),
    );
    crate::agent::reconcile_tool_results(&mut history);
    let mut boundary = String::from(
        "The preceding messages are an inherited snapshot of the parent conversation, not actions performed by this child. Use them as context only; the new task begins after this boundary.",
    );
    if reused_parent_system {
        boundary.push_str("\n\n<system-reminder>\n");
        boundary.push_str(profile.system_prompt.trim_end());
        if !profile.system_prompt.contains("You are a subagent:") {
            boundary.push_str("\n\n");
            boundary.push_str(crate::agent::profiles::delivery_suffix());
        }
        if cwd != ctx.cwd {
            boundary.push_str(&format!(
                "\n\nChild working directory override: {}\n{}",
                cwd.display(),
                access
            ));
        }
        boundary.push_str("\n</system-reminder>");
    }
    history.push(ChatMsg::user(boundary));
    history.push(ChatMsg::user(prompt.to_string()));
    history
}

fn child_meta(
    agent_id: &str,
    parent_session_id: &str,
    parent_agent_id: &str,
    run_id: &str,
    cwd: &Path,
    description: &str,
    policy: &ResolvedChildPolicy,
) -> crate::rollout::RolloutRecord {
    crate::rollout::RolloutRecord::subagent_meta_with_context(
        agent_id.to_string(),
        parent_session_id.to_string(),
        parent_agent_id.to_string(),
        run_id.to_string(),
        cwd.to_path_buf(),
        description.to_string(),
        policy.profile.name.clone(),
        policy.model.provider_name.clone(),
        policy.model.model.clone(),
        policy.delegation_depth,
        policy.context_mode,
        policy.inherited_record_count,
        crate::rollout::now_secs(),
    )
}

fn agents_directory(ctx: &ChildPrepCtx<'_>) -> Result<PathBuf, String> {
    prepared_agent_dir(&ctx.data_dir.join("sessions"), ctx.session_id)
}

fn prepare_child_cwd(ctx: &ChildPrepCtx<'_>, agent_id: &str) -> Result<PathBuf, String> {
    if ctx.worktree {
        let path = ctx
            .data_dir
            .join("worktrees")
            .join(ctx.session_id)
            .join(agent_id);
        if path.exists() {
            return Err(format!("Child worktree already exists: {}", path.display()));
        }
        let parent = path
            .parent()
            .ok_or("Child worktree has no parent directory")?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create child worktree parent: {error}"))?;
        let hooks_null = if cfg!(windows) {
            "core.hooksPath=NUL"
        } else {
            "core.hooksPath=/dev/null"
        };
        let mut command = std::process::Command::new("git");
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .arg("-C")
            .arg(ctx.cwd)
            .args([
                "-c",
                "core.longpaths=true",
                "-c",
                "core.fsmonitor=false",
                "-c",
                hooks_null,
                "worktree",
                "add",
                "--detach",
            ])
            .arg(&path)
            .arg("HEAD");
        crate::NoConsoleExt::no_console(&mut command);
        let output = command
            .output()
            .map_err(|error| format!("Failed to start git worktree add: {error}"))?;
        if !output.status.success() {
            let _ = std::fs::remove_dir_all(&path);
            let detail = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "Failed to create child worktree from HEAD: {}",
                detail.trim().chars().take(1_000).collect::<String>()
            ));
        }
        #[cfg(windows)]
        let resolved = dunce::canonicalize(&path);
        #[cfg(not(windows))]
        let resolved = path.canonicalize();
        return resolved.map_err(|error| format!("Failed to resolve child worktree: {error}"));
    }
    let Some(cwd) = &ctx.child_cwd else {
        return Ok(ctx.cwd.to_path_buf());
    };
    let candidate = if cwd.is_absolute() {
        cwd.clone()
    } else {
        ctx.cwd.join(cwd)
    };
    #[cfg(windows)]
    let canonical = dunce::canonicalize(&candidate)
        .map_err(|error| format!("Child cwd {} is unavailable: {error}", candidate.display()))?;
    #[cfg(not(windows))]
    let canonical = candidate
        .canonicalize()
        .map_err(|error| format!("Child cwd {} is unavailable: {error}", candidate.display()))?;
    if !canonical.is_dir() {
        return Err(format!(
            "Child cwd is not a directory: {}",
            canonical.display()
        ));
    }
    Ok(canonical)
}

/// Resolve the parent repository's common `.git` directory from a worktree's `.git` pointer file.
fn worktree_common_git_dir(worktree_path: &Path) -> Option<PathBuf> {
    let dot_git = worktree_path.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let raw_gitdir = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))?
        .trim();
    if raw_gitdir.is_empty() {
        return None;
    }
    let gitdir = {
        let candidate = PathBuf::from(raw_gitdir);
        if candidate.is_absolute() {
            candidate
        } else {
            worktree_path.join(candidate)
        }
    };
    // Typical layout: `<repo>/.git/worktrees/<name>` -> common dir is `<repo>/.git`.
    let worktrees_dir = gitdir.parent()?;
    if worktrees_dir.file_name().and_then(|n| n.to_str()) == Some("worktrees") {
        let common = worktrees_dir.parent()?;
        if common.is_dir() {
            return Some(common.to_path_buf());
        }
    }
    let commondir_file = gitdir.join("commondir");
    if commondir_file.is_file()
        && let Ok(rel) = std::fs::read_to_string(&commondir_file)
    {
        let rel = rel.trim();
        if !rel.is_empty() {
            let common = gitdir.join(rel);
            if common.is_dir() {
                return Some(common);
            }
        }
    }
    None
}

/// Properly unregister and delete a single git worktree (`git worktree remove --force`
/// followed by `git worktree prune`), avoiding orphaned `.git/worktrees/*` admin entries.
pub(crate) fn remove_worktree(worktree_path: &Path) -> Result<(), String> {
    if !worktree_path.exists() {
        return Ok(());
    }
    let common_git_dir = worktree_common_git_dir(worktree_path);
    if let Some(git_dir) = &common_git_dir {
        let mut remove = std::process::Command::new("git");
        remove
            .arg("--git-dir")
            .arg(git_dir)
            .args(["worktree", "remove", "--force"])
            .arg(worktree_path);
        crate::NoConsoleExt::no_console(&mut remove);
        let _ = remove.output();
    }
    if worktree_path.exists() {
        if let Err(error) = std::fs::remove_dir_all(worktree_path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(format!(
                "Failed to remove worktree {}: {error}",
                worktree_path.display()
            ));
        }
    }
    if let Some(git_dir) = &common_git_dir {
        let mut prune = std::process::Command::new("git");
        prune
            .arg("--git-dir")
            .arg(git_dir)
            .args(["worktree", "prune"]);
        crate::NoConsoleExt::no_console(&mut prune);
        let _ = prune.output();
    }
    Ok(())
}

/// Clean up all child worktrees under `{data_dir}/worktrees/{session_id}` using git
/// worktree removal + prune before deleting the session worktree directory.
pub(crate) fn remove_session_worktrees(session_worktrees_dir: &Path) -> Result<(), String> {
    if !session_worktrees_dir.exists() {
        return Ok(());
    }
    let mut failures = Vec::new();
    match std::fs::read_dir(session_worktrees_dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir()
                    && let Err(error) = remove_worktree(&path)
                {
                    failures.push(error);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            failures.push(format!(
                "Failed to read worktrees directory {}: {error}",
                session_worktrees_dir.display()
            ));
        }
    }
    if let Err(error) = std::fs::remove_dir_all(session_worktrees_dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        failures.push(format!(
            "Failed to remove {}: {error}",
            session_worktrees_dir.display()
        ));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

fn persist_history(prep: &mut ChildPrep) -> Result<(), String> {
    let mut calls = std::collections::HashMap::new();
    for (message_index, message) in prep.history.iter_mut().enumerate() {
        let mut tool_execution_ids = Vec::new();
        if message.role == "assistant" {
            for (call_index, call) in message
                .tool_calls
                .clone()
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                let execution_id =
                    format!("inherited-{}-{message_index}-{call_index}", prep.agent_id);
                calls.insert(
                    call.id.clone(),
                    (
                        pig_provider::ToolCall {
                            id: call.id,
                            name: call.function.name,
                            arguments: call.function.arguments,
                        },
                        execution_id.clone(),
                    ),
                );
                tool_execution_ids.push(execution_id);
            }
        }
        let result = if message.role == "tool" {
            let call_id = message.tool_call_id.clone().unwrap_or_default();
            let (call, execution_id) = calls.get(&call_id).cloned().ok_or_else(|| {
                format!("Cannot fork a tool result without its assistant call: {call_id}")
            })?;
            append_agent_tool_result(
                &prep.jsonl,
                &call,
                &execution_id,
                message,
                prep.policy.model.context_window,
                crate::agent::AgentMsgMeta::default(),
            )
        } else {
            append_agent_message_meta(
                &prep.jsonl,
                message,
                prep.policy.model.context_window,
                crate::agent::AgentMsgMeta {
                    tool_execution_ids,
                    ..Default::default()
                },
            )
        };
        result.map_err(|error| pig_provider::core_error_en(&error))?;
    }
    Ok(())
}

fn persist_fresh_context(prep: &mut ChildPrep, parent_session_id: &str) -> Result<(), String> {
    let meta = child_meta(
        &prep.agent_id,
        parent_session_id,
        &prep.parent_agent_id,
        &prep.run_id,
        &prep.cwd,
        &prep.description,
        &prep.policy,
    );
    if let Err(error) = append_agent_conversation_record(&prep.jsonl, &meta) {
        return Err(child_persist_failure_note(
            &prep.agent_id,
            &error,
            false,
            ChildPersistPhase::NotStarted,
        ));
    }
    if let Err(error) = persist_history(prep) {
        // The initial task context is incomplete, so this run is not
        // resumable; the caller retries the Agent call.
        return Err(child_persist_failure_note(
            &prep.agent_id,
            &error,
            false,
            ChildPersistPhase::NotStarted,
        ));
    }
    Ok(())
}

/// Prepare a fresh child context: allocate a unique id and writer, build the
/// prompt and tools, and persist the meta + initial messages before the child
/// can start. A persistence failure releases the writer by dropping the local
/// claim and returns the one model-facing failure note.
pub(crate) fn prepare_fresh_child(
    ctx: &ChildPrepCtx<'_>,
    profile: AgentProfile,
    child_config: ResolvedModel,
    prompt: &str,
    description: &str,
    agent_seq: &mut u64,
) -> Result<ChildPrep, ChildPrepError> {
    prepare_child(
        ctx,
        profile,
        child_config,
        prompt,
        description,
        crate::rollout::ChildContextMode::Fresh,
        agent_seq,
    )
}

/// Prepare a child seeded with the parent's current effective-history snapshot.
/// The child receives its own JSONL and media directory; no inherited write can
/// reach the parent's rollout.
pub(crate) fn prepare_fork_child(
    ctx: &ChildPrepCtx<'_>,
    profile: AgentProfile,
    child_config: ResolvedModel,
    prompt: &str,
    description: &str,
    agent_seq: &mut u64,
) -> Result<ChildPrep, ChildPrepError> {
    prepare_child(
        ctx,
        profile,
        child_config,
        prompt,
        description,
        crate::rollout::ChildContextMode::Fork,
        agent_seq,
    )
}

fn prepare_child(
    ctx: &ChildPrepCtx<'_>,
    profile: AgentProfile,
    child_config: ResolvedModel,
    prompt: &str,
    description: &str,
    context_mode: crate::rollout::ChildContextMode,
    agent_seq: &mut u64,
) -> Result<ChildPrep, ChildPrepError> {
    let _spawn_guard = ctx
        .state
        .agent_spawn_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    validate_child_profile(ctx, &profile).map_err(ChildPrepError::CallLevel)?;
    let delegation_depth = ctx
        .parent_delegation_depth
        .checked_add(1)
        .ok_or_else(|| ChildPrepError::CallLevel("Delegation depth overflow".to_string()))
        .and_then(|depth| {
            validate_child_depth(ctx, depth)
                .map(|()| depth)
                .map_err(ChildPrepError::CallLevel)
        })?;
    check_agent_budget(ctx).map_err(ChildPrepError::CallLevel)?;
    // Registry reservations include this batch's exclusive writers before any
    // execution node is activated.
    let agents_dir = agents_directory(ctx).map_err(ChildPrepError::CallLevel)?;
    let (agent_id, writer) =
        allocate_agent_id(ctx.state, &agents_dir, agent_seq).map_err(ChildPrepError::CallLevel)?;
    let child_cwd = prepare_child_cwd(ctx, &agent_id).map_err(ChildPrepError::ItemLevel)?;
    let history = match context_mode {
        crate::rollout::ChildContextMode::Fresh => fresh_history(ctx, &profile, prompt, &child_cwd),
        crate::rollout::ChildContextMode::Fork => fork_history(ctx, &profile, prompt, &child_cwd),
    };
    let inherited_record_count = match context_mode {
        crate::rollout::ChildContextMode::Fresh => None,
        crate::rollout::ChildContextMode::Fork => Some(history.len().saturating_sub(3)),
    };
    let tools = child_tools(ctx, &profile, &child_config, delegation_depth, &child_cwd)
        .map_err(ChildPrepError::CallLevel)?;
    let jsonl = agents_dir.join(format!("{agent_id}.jsonl"));
    let mut prep = ChildPrep {
        agent_id,
        run_id: crate::session::new_agent_run_id(),
        parent_agent_id: ctx.parent_agent_id.to_string(),
        cwd: child_cwd,
        policy: ResolvedChildPolicy::new(
            profile,
            child_config,
            ctx,
            delegation_depth,
            context_mode,
            inherited_record_count,
            &tools,
        ),
        tools: tools.tools,
        schemas: tools.schemas,
        history,
        jsonl,
        profiles_summary: ctx.profiles_summary.to_string(),
        description: description.to_string(),
        mcp: ctx.mcp.cloned(),
        plugin_tools: ctx.plugin_tools.clone(),
        writer,
    };
    persist_fresh_context(&mut prep, ctx.session_id).map_err(ChildPrepError::ItemLevel)?;
    Ok(prep)
}

/// Prepare a resume: claim the writer before reading, reload the context,
/// re-resolve profile/model from current state, project media for the current
/// model, append the new prompt, then build the same narrowed tool set. Every
/// failure releases the claim and returns the one model-facing failure note.
pub(crate) fn prepare_resume_child(
    ctx: &ChildPrepCtx<'_>,
    profiles: &[AgentProfile],
    agent_id: &str,
    prompt: &str,
    description: &str,
) -> Result<ChildPrep, ChildPrepError> {
    let agents_dir = agents_directory(ctx).map_err(ChildPrepError::CallLevel)?;
    let writer = claim_resume_writer(ctx.state, agent_id).map_err(ChildPrepError::ItemLevel)?;
    let sessions_dir = ctx.data_dir.join("sessions");
    crate::agent::recover_agent_by_id(&sessions_dir, ctx.session_id, agent_id)
        .map_err(ChildPrepError::ItemLevel)?;
    let (meta, mut history) = read_agent_by_id(&sessions_dir, ctx.session_id, agent_id)
        .map_err(ChildPrepError::ItemLevel)?;
    let parent_depth = ctx.parent_delegation_depth.saturating_add(1);
    let delegation_depth = meta.delegation_depth.max(parent_depth);
    validate_child_depth(ctx, delegation_depth).map_err(ChildPrepError::ItemLevel)?;
    // Re-find the profile from current state (deleted → error); the model is
    // likewise re-resolved from the profile's current state (meta.model is
    // ignored).
    let profile = find_profile(profiles, &meta.profile)
        .map_err(ChildPrepError::ItemLevel)?
        .clone();
    validate_child_profile(ctx, &profile).map_err(ChildPrepError::ItemLevel)?;
    history.push(ChatMsg::user(prompt.to_string()));
    let child_config = resolve_child_config(ctx, &profile).map_err(ChildPrepError::ItemLevel)?;
    project_history_media(
        &mut history,
        crate::tool::MediaCapabilities::new(child_config.input_image, child_config.input_pdf),
    );
    crate::agent::fill_document_token_estimates(&mut history, child_config.context_window);
    let tools = child_tools(ctx, &profile, &child_config, delegation_depth, &meta.cwd)
        .map_err(ChildPrepError::ItemLevel)?;
    let jsonl = agents_dir.join(format!("{agent_id}.jsonl"));
    let mut prep = ChildPrep {
        agent_id: agent_id.to_string(),
        run_id: crate::session::new_agent_run_id(),
        parent_agent_id: ctx.parent_agent_id.to_string(),
        cwd: meta.cwd.clone(),
        policy: ResolvedChildPolicy::new(
            profile,
            child_config,
            ctx,
            delegation_depth,
            meta.context_mode,
            meta.inherited_record_count,
            &tools,
        ),
        tools: tools.tools,
        schemas: tools.schemas,
        history,
        jsonl,
        profiles_summary: ctx.profiles_summary.to_string(),
        description: description.to_string(),
        mcp: ctx.mcp.cloned(),
        plugin_tools: ctx.plugin_tools.clone(),
        writer,
    };
    if let Err(error) = append_agent_message(
        &prep.jsonl,
        prep.history.last_mut().expect("resume prompt pushed"),
        prep.policy.model.context_window,
    ) {
        // The existing context is intact up to this write; refuse the resume
        // instead of running with a live prompt the JSONL does not contain.
        return Err(ChildPrepError::ItemLevel(child_persist_failure_note(
            &prep.agent_id,
            &pig_provider::core_error_en(&error),
            true,
            ChildPersistPhase::NotStarted,
        )));
    }
    Ok(prep)
}

/// Whether the child was refused before it started or was stopped mid-run
/// after a sticky context-write failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChildPersistPhase {
    NotStarted,
    Stopped,
}

/// Model-facing failure for a child whose context could not be persisted. The
/// child never starts (or its resume is refused) or is stopped before its live
/// history can diverge from the saved JSONL.
pub(crate) fn child_persist_failure_note(
    agent_id: &str,
    error: &str,
    resumable: bool,
    phase: ChildPersistPhase,
) -> String {
    let recovery = if resumable {
        format!(
            "The saved context is intact up to the failed write. Fix the disk problem, then \
             continue with Agent(resume=\"{agent_id}\", prompt=\"...\"); a torn final line is \
             repaired on resume."
        )
    } else {
        "The context file is incomplete, so this run cannot be resumed; retry the Agent call \
         once the disk is writable."
            .to_string()
    };
    let state = match phase {
        ChildPersistPhase::NotStarted => {
            "The subagent did not start with a live conversation the saved context does not contain."
        }
        ChildPersistPhase::Stopped => {
            "The subagent was stopped before its live conversation diverged from the saved context."
        }
    };
    format!("Subagent {agent_id} could not persist its context: {error}. {state} {recovery}")
}

/// Batch-prepare swarm contexts through the same single-child builder. Item
/// subtasks share one profile+model resolution — profile/model errors are
/// call-level argument errors that fail the whole call; resume entries are
/// re-resolved individually so one failure is recorded as that entry's Failed
/// without affecting the others.
pub(crate) fn prepare_swarm_children(
    ctx: &ChildPrepCtx<'_>,
    plan: &crate::tool::SwarmPlan,
    agent_seq: &mut u64,
) -> Result<Vec<SwarmPrep>, String> {
    let trust = match ctx.runtime {
        Some(runtime) => runtime.trust().clone(),
        None => WorkspaceTrust::untrusted(ctx.cwd),
    };
    let profiles =
        load_profiles_with_plugins(ctx.cwd, ctx.data_dir, &trust, &ctx.plugin_tools.registry());
    let item_profile = if plan.item_count() > 0 {
        Some(find_profile(&profiles, &plan.subagent_type)?.clone())
    } else {
        None
    };
    let item_config = match &item_profile {
        Some(profile) => Some(resolve_child_config(ctx, profile)?),
        None => None,
    };
    let mut preps = Vec::new();
    for task in &plan.tasks {
        match &task.resume {
            None => {
                let profile = item_profile
                    .clone()
                    .expect("item subtask must have a profile");
                let child_config = item_config
                    .clone()
                    .expect("item subtask must have a model config");
                match prepare_fresh_child(
                    ctx,
                    profile,
                    child_config,
                    &task.prompt,
                    &task.description,
                    agent_seq,
                ) {
                    Ok(mut prep) => {
                        prep.policy.output_schema = plan.output_schema.clone();
                        preps.push(SwarmPrep::Ready(Box::new(prep)));
                    }
                    Err(ChildPrepError::CallLevel(error)) => return Err(error),
                    Err(ChildPrepError::ItemLevel(error)) => preps.push(SwarmPrep::Failed {
                        description: task.description.clone(),
                        error,
                    }),
                }
            }
            Some(resume_id) => match prepare_resume_child(
                ctx,
                &profiles,
                resume_id,
                &task.prompt,
                &task.description,
            ) {
                Ok(mut prep) => {
                    prep.policy.output_schema = plan.output_schema.clone();
                    preps.push(SwarmPrep::Ready(Box::new(prep)));
                }
                Err(ChildPrepError::CallLevel(error)) => return Err(error),
                Err(ChildPrepError::ItemLevel(error)) => preps.push(SwarmPrep::Failed {
                    description: task.description.clone(),
                    error,
                }),
            },
        }
    }
    Ok(preps)
}
