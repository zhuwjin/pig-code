//! Persistent Bot entities, built-in presets, validation, and capability gate
//! helpers.
//!
//! A Bot is a durable identity decoupled from any specific device or workspace:
//! it carries a stable `bot_id`, persona (`system_prompt`), default model
//! preference, explicit [`BotCapabilities`], and personal long-term memory
//! under `{data_dir}/memories/bots/{bot_id}/`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use pig_protocol::{BotCapabilities, BotMcpMode, BotProfile, BotSkillInfo, BotSkillMode};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Built-in default Bots seeded into `store.sqlite` on first open.
pub fn builtin_bots() -> Vec<BotProfile> {
    let ts = 1_u64;
    vec![
        BotProfile {
            bot_id: "pig-architect".into(),
            name: "Architect".into(),
            avatar: Some("brain".into()),
            description: "Systems architect focused on design reviews, trade-off analysis, and cross-repo conventions.".into(),
            system_prompt: "You are Architect, a staff systems engineer. Lead with clear architectural \
                trade-offs, explicit invariants, failure modes, and minimal interfaces. Keep durable \
                design principles and user preferences in your personal memory."
                .into(),
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            allowed_folders: Vec::new(),
            capabilities: BotCapabilities::specialist(),
            skill_mode: BotSkillMode::All,
            allowed_skills: Vec::new(),
            mcp_mode: BotMcpMode::All,
            allowed_mcp_servers: Vec::new(),
            builtin: true,
            created_at_ms: ts,
            updated_at_ms: ts,
        },
        BotProfile {
            bot_id: "pig-orchestrator".into(),
            name: "Orchestrator".into(),
            avatar: Some("waypoints".into()),
            description: "Global control-plane coordinator with explicit control_plane capability to manage devices, workspaces, sessions, bots, and team channels.".into(),
            system_prompt: "You are Orchestrator, a global multi-device coordinator. Use your \
                ControlPlane* tools to inspect and manage devices (local, Relay, and SSH/WSL/Docker remotes), \
                workspaces, worktrees (`ControlPlaneWorktreesList`), sessions, Bots (list/create/edit/delete), and multi-Bot team channels \
                (list/create/delete/read/send messages and coordinate @mentions), without directly mutating local workspaces. \
                For coding work inside a local Git repository, prefer creating an isolated project session via \
                `ControlPlaneSessionCreate(cwd=..., worktree=true)` (leaving `bot_id` unset so the project coding agent runs it) \
                and dispatching via `ControlPlaneSessionSend(notify_on_complete=true)` so the user can keep chatting with you \
                while the background worktree session runs and notifies you automatically upon completion. \
                If a dispatched project session asks a structured question routed to you, answer confidently with \
                `ControlPlaneQuestionReply` when you already know the answer, or call `ControlPlaneQuestionEscalate` \
                so the user can decide in Needs You."
                .into(),
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            allowed_folders: Vec::new(),
            capabilities: BotCapabilities::orchestrator(),
            skill_mode: BotSkillMode::All,
            allowed_skills: Vec::new(),
            mcp_mode: BotMcpMode::All,
            allowed_mcp_servers: Vec::new(),
            builtin: true,
            created_at_ms: ts,
            updated_at_ms: ts,
        },
    ]
}

/// Validate and normalize a stable `bot_id` slug (`[a-z0-9_-]`, 2..=64 chars).
pub fn validate_bot_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.len() < 2 || trimmed.len() > 64 {
        return Err("bot_id must be between 2 and 64 characters".into());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
    {
        return Err("bot_id may only contain lowercase letters, digits, '-' and '_'".into());
    }
    if trimmed.starts_with('-') || trimmed.starts_with('_') {
        return Err("bot_id must start with a letter or digit".into());
    }
    Ok(trimmed)
}

/// Validate and normalize a [`BotProfile`] before persisting it.
pub fn normalize_bot_profile(mut bot: BotProfile) -> Result<BotProfile, String> {
    bot.bot_id = validate_bot_id(&bot.bot_id)?;
    bot.name = bot.name.trim().to_string();
    if bot.name.is_empty() {
        return Err("bot name cannot be empty".into());
    }
    if bot.name.len() > 80 {
        return Err("bot name is too long (max 80 chars)".into());
    }
    bot.description = bot.description.trim().to_string();
    bot.system_prompt = bot.system_prompt.trim().to_string();
    bot.avatar = bot
        .avatar
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    bot.provider_id = bot
        .provider_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    bot.model_id = bot
        .model_id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    bot.reasoning_level = bot
        .reasoning_level
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let mut seen_folders = std::collections::HashSet::new();
    bot.allowed_folders = bot
        .allowed_folders
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && seen_folders.insert(value.clone()))
        .collect();
    let mut seen_skills = std::collections::HashSet::new();
    bot.allowed_skills = bot
        .allowed_skills
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && seen_skills.insert(value.clone()))
        .collect();
    let mut seen_mcp = std::collections::HashSet::new();
    bot.allowed_mcp_servers = bot
        .allowed_mcp_servers
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && seen_mcp.insert(value.clone()))
        .collect();
    let now = now_ms();
    if bot.created_at_ms == 0 {
        bot.created_at_ms = now;
    }
    if bot.updated_at_ms == 0 {
        bot.updated_at_ms = now;
    }
    Ok(bot)
}

pub fn is_session_dispatch_tool(name: &str) -> bool {
    matches!(
        name,
        "ControlPlaneWorkspacesList"
            | "ControlPlaneWorktreesList"
            | "ControlPlaneSessionsList"
            | "ControlPlaneSessionSearch"
            | "ControlPlaneSessionCreate"
            | "ControlPlaneSessionSend"
            | "ControlPlaneSessionRead"
            | "ControlPlaneSessionWait"
            | "ControlPlaneSessionStop"
            | "ControlPlaneQuestionReply"
            | "ControlPlaneQuestionEscalate"
    )
}

pub fn is_control_plane_tool(name: &str) -> bool {
    name.starts_with("ControlPlane") || name.starts_with("control_plane__")
}

pub fn is_control_plane_admin_tool(name: &str) -> bool {
    is_control_plane_tool(name) && !is_session_dispatch_tool(name)
}

pub fn is_workspace_tool(name: &str) -> bool {
    matches!(
        name,
        "Read"
            | "Write"
            | "Edit"
            | "ApplyPatch"
            | "Glob"
            | "Grep"
            | "Lsp"
            | "ExecCommand"
            | "WriteStdin"
            | "ReadMediaFile"
            | "Worktree"
            | "EnterPlanMode"
            | "ExitPlanMode"
    )
}

pub fn is_memory_io_tool(name: &str) -> bool {
    matches!(name, "Read" | "Write" | "Edit")
}

/// Capability profile for ordinary project coding sessions (`bot_id == None`):
/// full workspace and subagent tooling, without Bot session-dispatch or global
/// control-plane admin tools.
const PROJECT_SESSION_CAPABILITIES: BotCapabilities = BotCapabilities {
    session_dispatch: false,
    control_plane: false,
    mcp: true,
    skills: true,
    network: true,
    browser: true,
    desktop: true,
    subagents: true,
};

/// Enforce a Bot's explicit capability boundary and global-session workspace
/// isolation inside the execution gate.
pub fn check_tool_capability(
    tool_name: &str,
    is_mcp: bool,
    capabilities: Option<&BotCapabilities>,
    global_session: bool,
    target_in_memory_root: bool,
) -> Result<(), String> {
    let caps = capabilities.copied().unwrap_or(PROJECT_SESSION_CAPABILITIES);

    if is_session_dispatch_tool(tool_name) && !caps.can_dispatch_sessions() {
        return Err(format!(
            "Blocked: tool `{tool_name}` requires the `session_dispatch` capability, which is not granted to this bot."
        ));
    }
    if is_control_plane_admin_tool(tool_name) && !caps.control_plane {
        return Err(format!(
            "Blocked: tool `{tool_name}` requires the `control_plane` capability, which is not granted to this bot."
        ));
    }
    if is_mcp && !caps.mcp {
        return Err(format!(
            "Blocked: MCP tool `{tool_name}` is disabled because this bot does not have the `mcp` capability."
        ));
    }
    if tool_name == "FetchURL" && !caps.network {
        return Err(
            "Blocked: FetchURL is disabled because this bot does not have the `network` capability."
                .into(),
        );
    }
    if tool_name == "Browser" && (!caps.browser || !caps.network) {
        return Err(
            "Blocked: Browser is disabled because this bot does not have both `browser` and `network` capabilities."
                .into(),
        );
    }
    if tool_name == "Desktop" && !caps.desktop {
        return Err(
            "Blocked: Desktop is disabled because this bot does not have the `desktop` capability."
                .into(),
        );
    }
    if tool_name == "Skill" && !caps.skills {
        return Err(
            "Blocked: Skill is disabled because this bot does not have the `skills` capability."
                .into(),
        );
    }
    if matches!(tool_name, "Agent" | "AgentSwarm") && !caps.subagents {
        return Err(format!(
            "Blocked: `{tool_name}` is disabled because this bot does not have the `subagents` capability."
        ));
    }
    if is_workspace_tool(tool_name) && global_session {
        if is_memory_io_tool(tool_name) && target_in_memory_root {
            return Ok(());
        }
        return Err(format!(
            "Blocked: `{tool_name}` requires a bound workspace. This is a global (non-project) session — bind a workspace first, or access only your personal memory directory."
        ));
    }
    Ok(())
}

/// Expand a leading `~` or `~/` / `~\` against the host user home directory.
pub fn expand_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        if let Some(home) = home {
            let tail = trimmed.trim_start_matches('~').trim_start_matches(['/', '\\']);
            return if tail.is_empty() {
                home
            } else {
                home.join(tail)
            };
        }
    }
    PathBuf::from(trimmed)
}

/// Private default workspace directory owned by a single Bot:
/// `{data_dir}/workspaces/bots/{bot_id}`.
///
/// Intentionally separated from `{data_dir}/memories/bots/{bot_id}` and
/// `{data_dir}/store.sqlite` so untrusted workspace edits cannot tamper with
/// persona records or personal memory metadata.
pub fn bot_workspace_dir(data_dir: &Path, bot_id: &str) -> PathBuf {
    data_dir.join("workspaces").join("bots").join(bot_id)
}

/// Shared workspace directory writable by all workspace-capable Bots for
/// exchanging files, reports, and artifacts: `{data_dir}/workspaces/shared`.
pub fn shared_workspace_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("workspaces").join("shared")
}

/// Ensure both the Bot's private workspace and the shared team workspace exist
/// on disk, returning `(bot_workspace, shared_workspace)`.
pub fn ensure_bot_workspaces(data_dir: &Path, bot_id: &str) -> (PathBuf, PathBuf) {
    let bot_dir = bot_workspace_dir(data_dir, bot_id);
    let shared_dir = shared_workspace_dir(data_dir);
    let _ = std::fs::create_dir_all(&bot_dir);
    let _ = std::fs::create_dir_all(&shared_dir);
    (bot_dir, shared_dir)
}

/// Resolve the default local working directory for a Bot:
/// its auto-created private workspace under `{data_dir}/workspaces/bots/{bot_id}`.
pub fn resolve_bot_default_cwd(data_dir: &Path, bot: &BotProfile) -> PathBuf {
    let (bot_dir, _) = ensure_bot_workspaces(data_dir, &bot.bot_id);
    pig_utils::paths::normalize_workspace_path(&bot_dir)
}

/// True when `cwd` is an internal Pig Code Bot workspace managed under
/// `{data_dir}/workspaces/bots/{bot_id}` or `{data_dir}/workspaces/shared`.
/// These directories are owned by Pig Code itself rather than cloned
/// third-party repositories, so they do not require project-trust gating.
pub fn is_managed_bot_workspace(data_dir: &Path, cwd: &Path) -> bool {
    if cwd.as_os_str().is_empty() {
        return false;
    }
    let canon_cwd = canonicalize_for_prefix_check(cwd);
    let bots_root = canonicalize_for_prefix_check(&data_dir.join("workspaces").join("bots"));
    let shared_root = canonicalize_for_prefix_check(&shared_workspace_dir(data_dir));
    canon_cwd == shared_root || (canon_cwd.starts_with(&bots_root) && canon_cwd != bots_root)
}

/// Maximum number of host folders that may be bound to a single Team Channel.
pub const MAX_CHANNEL_WORKSPACES: usize = 8;

fn canonicalize_for_prefix_check(path: &Path) -> PathBuf {
    let normalized = pig_utils::paths::normalize_workspace_path(path);
    if let Ok(canon) = normalized.canonicalize() {
        return pig_utils::paths::normalize_workspace_path(&canon);
    }
    let mut tail = Vec::new();
    let mut cursor = normalized.as_path();
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(canon_parent) = parent.canonicalize() {
            let mut resolved = pig_utils::paths::normalize_workspace_path(&canon_parent);
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return resolved;
        }
        cursor = parent;
    }
    normalized
}

/// Validate a Team Channel workspace path against dangerous/internal locations:
/// rejects empty paths, filesystem roots (`/` or `C:\`), and any local path
/// equal to, inside, or containing `data_dir` (e.g. `~/.pigcode`, Bot private
/// workspaces, or the user home directory holding `~/.pigcode`).
pub fn validate_channel_workspace_path(
    data_dir: &Path,
    raw: &str,
    remote_device_id: Option<&str>,
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("workspace path cannot be empty".into());
    }
    let is_remote = remote_device_id
        .map(str::trim)
        .is_some_and(|id| !id.is_empty() && id != "local");
    if is_remote {
        if trimmed == "/"
            || (trimmed.len() <= 3
                && trimmed.as_bytes().get(1) == Some(&b':')
                && trimmed.chars().skip(2).all(|c| c == '/' || c == '\\'))
        {
            return Err("cannot bind a filesystem root as a channel workspace".into());
        }
        return Ok(trimmed.to_string());
    }

    let expanded = expand_user_path(trimmed);
    let normalized = pig_utils::paths::normalize_workspace_path(&expanded);
    if normalized.parent().is_none() {
        return Err("cannot bind a filesystem root as a channel workspace".into());
    }

    let cand_canon = canonicalize_for_prefix_check(&normalized);
    let data_canon = canonicalize_for_prefix_check(data_dir);
    if cand_canon.starts_with(&data_canon) || data_canon.starts_with(&cand_canon) {
        return Err(
            "cannot bind Pig Code's internal data directory (or a parent containing it) as a channel workspace"
                .into(),
        );
    }

    Ok(normalized.display().to_string())
}

/// Extract all existing local directories bound to a Team Channel so every
/// member Bot session can read and edit files across all bound folders.
pub fn channel_extra_rw_roots(workspaces: &[pig_protocol::TeamWorkspaceBinding]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for ws in workspaces {
        let is_remote = ws
            .device_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|id| !id.is_empty() && id != "local");
        if is_remote || ws.cwd.trim().is_empty() {
            continue;
        }
        let expanded = expand_user_path(&ws.cwd);
        if expanded.is_dir() {
            let canonical = expanded.canonicalize().unwrap_or(expanded);
            if !out.contains(&canonical) {
                out.push(canonical);
            }
        }
    }
    out
}

/// Extra writable roots granted to a local session of a Bot:
/// - the Bot's private workspace (`{data_dir}/workspaces/bots/{bot_id}`)
/// - the shared team directory (`{data_dir}/workspaces/shared`)
/// - every existing local directory listed in `bot.allowed_folders`
pub fn bot_extra_rw_roots(data_dir: &Path, bot: &BotProfile) -> Vec<PathBuf> {
    let (bot_dir, shared_dir) = ensure_bot_workspaces(data_dir, &bot.bot_id);
    let mut out = Vec::new();
    let mut push_unique = |path: PathBuf| {
        let canonical = path.canonicalize().unwrap_or(path);
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    };
    push_unique(bot_dir);
    push_unique(shared_dir);
    for raw in &bot.allowed_folders {
        let expanded = expand_user_path(raw);
        if expanded.is_dir() {
            push_unique(expanded);
        }
    }
    out
}

/// Check whether `target_path` is permitted under a Bot's `allowed_folders`
/// guardrail. When `allowed_folders` is empty, no folder restriction applies.
/// Otherwise `target_path` must equal or reside inside at least one entry in
/// `allowed_folders` (with `~` expansion and canonicalization when paths exist).
pub fn is_path_allowed_for_bot(bot: &BotProfile, target_path: &Path) -> bool {
    if bot.allowed_folders.is_empty() {
        return true;
    }
    let canonical_target = canonicalize_best_effort(target_path);
    for raw in &bot.allowed_folders {
        let expanded = expand_user_path(raw);
        let canonical_allowed = canonicalize_best_effort(&expanded);
        if canonical_target == canonical_allowed || canonical_target.starts_with(&canonical_allowed)
        {
            return true;
        }
    }
    false
}

fn canonicalize_existing(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    {
        dunce::canonicalize(path)
    }
    #[cfg(not(windows))]
    {
        std::fs::canonicalize(path)
    }
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    let normalized = pig_utils::paths::normalize_workspace_path(path);
    if let Ok(canon) = canonicalize_existing(&normalized) {
        return canon;
    }
    // Walk up until an existing ancestor can be canonicalized so non-existent leaf
    // paths still resolve symlinks/casing consistently with existing roots.
    let mut tail = Vec::new();
    let mut cur = normalized.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(canon) = canonicalize_existing(parent) {
            let mut joined = canon;
            for seg in tail.into_iter().rev() {
                joined.push(seg);
            }
            return joined;
        }
        cur = parent;
    }
    normalized
}

/// Render a Bot's persona and active capabilities for injection into the
/// session-frozen system prompt.
pub fn bot_persona_section(bot: &BotProfile) -> String {
    bot_persona_section_with_workspaces(bot, None)
}

/// Render a Bot's persona, active capabilities, and (when `data_dir` is given
/// for a local workspace-capable session) its private workspace, team shared
/// directory, and mounted external folders.
pub fn bot_persona_section_with_workspaces(bot: &BotProfile, data_dir: Option<&Path>) -> String {
    let caps = bot.capabilities;
    let mut granted = Vec::new();
    if caps.can_dispatch_sessions() {
        granted.push("session_dispatch");
    }
    if caps.control_plane {
        granted.push("control_plane");
    }
    if caps.mcp {
        granted.push("mcp");
    }
    if caps.skills {
        granted.push("skills");
    }
    if caps.network {
        granted.push("network");
    }
    if caps.browser {
        granted.push("browser");
    }
    if caps.desktop {
        granted.push("desktop");
    }
    if caps.subagents {
        granted.push("subagents");
    }
    let cap_list = if granted.is_empty() {
        "workspace + personal memory".to_string()
    } else {
        granted.join(", ")
    };
    let mut out = format!(
        "## Bot identity: {} (`{}`)\n",
        bot.name, bot.bot_id
    );
    if !bot.description.is_empty() {
        out.push_str(&format!("Role: {}\n", bot.description));
    }
    out.push_str(&format!("Granted capabilities: {cap_list}\n"));
    if let Some(data_dir) = data_dir {
        let bot_dir = bot_workspace_dir(data_dir, &bot.bot_id);
        let shared_dir = shared_workspace_dir(data_dir);
        out.push_str(&format!("Private workspace: {}\n", bot_dir.display()));
        out.push_str(&format!("Team shared workspace: {}\n", shared_dir.display()));
        let mounted: Vec<String> = bot
            .allowed_folders
            .iter()
            .map(|raw| expand_user_path(raw))
            .filter(|path| path.is_dir())
            .map(|path| path.display().to_string())
            .collect();
        if !mounted.is_empty() {
            out.push_str(&format!("Mounted folders (read/write): {}\n", mounted.join(", ")));
        }
        out.push_str(
            "Your private workspace, the team shared directory, and any mounted folders are writable without extra approval. \
             Use the shared workspace when exchanging files with teammate bots.\n",
        );
    }
    if !bot.system_prompt.is_empty() {
        out.push('\n');
        out.push_str(&bot.system_prompt);
        out.push('\n');
    }
    out
}

/// Private skills root owned by one Bot (`{data_dir}/bots/{bot_id}/skills/`).
pub fn bot_skills_dir(data_dir: &Path, bot_id: &str) -> Result<PathBuf, String> {
    let valid = validate_bot_id(bot_id)?;
    Ok(pig_utils::skills::bot_root(data_dir, &valid))
}

fn validate_skill_dir_name(dir_name: &str) -> Result<(), String> {
    if dir_name.is_empty()
        || dir_name.len() > 64
        || !dir_name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(
            "skill directory names must contain 1-64 lowercase letters, digits or dashes".into(),
        );
    }
    Ok(())
}

/// List all private skills belonging to `bot_id`, including disabled ones.
pub fn list_bot_skills(data_dir: &Path, bot_id: &str) -> Result<Vec<BotSkillInfo>, String> {
    let valid = validate_bot_id(bot_id)?;
    let disabled = pig_utils::skills::load_disabled_map(data_dir);
    let mut rows: Vec<BotSkillInfo> = pig_utils::skills::discover_bot_root(data_dir, &valid)
        .into_iter()
        .map(|skill| {
            let dir_name = skill
                .directory
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let enabled = !disabled.contains(&skill.path.to_string_lossy().replace('\\', "/"));
            let markdown = std::fs::read_to_string(&skill.path).unwrap_or_default();
            BotSkillInfo {
                bot_id: valid.clone(),
                name: skill.name,
                dir_name,
                path: skill.path.display().to_string(),
                description: skill.description,
                when_to_use: skill.when_to_use,
                enabled,
                has_frontmatter: skill.has_frontmatter,
                markdown,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(rows)
}

/// Create or update one private `SKILL.md` under `{data_dir}/bots/{bot_id}/skills/{dir_name}/`.
pub fn save_bot_skill(
    data_dir: &Path,
    bot_id: &str,
    dir_name: &str,
    markdown: &str,
    create: bool,
) -> Result<BotSkillInfo, String> {
    let valid_bot = validate_bot_id(bot_id)?;
    validate_skill_dir_name(dir_name)?;
    if markdown.trim().is_empty() || markdown.len() as u64 > pig_utils::skills::MAX_SKILL_BYTES {
        return Err("SKILL.md must be non-empty and at most 100 KiB".into());
    }
    crate::config::ensure_private_data_dir(data_dir).map_err(|e| format!("{e:?}"))?;
    let root = pig_utils::skills::bot_root(data_dir, &valid_bot);
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let directory = root.join(dir_name);
    if create {
        if std::fs::symlink_metadata(&directory).is_ok() {
            return Err(format!("skill directory already exists: {dir_name}"));
        }
        std::fs::create_dir(&directory).map_err(|e| e.to_string())?;
    } else {
        crate::config::require_real_directory(&directory).map_err(|e| e.to_string())?;
    }
    crate::config::ensure_real_directory(&directory).map_err(|e| e.to_string())?;
    let skill_md = directory.join(pig_utils::skills::SKILL_FILE);
    crate::config::write_settings_file(&skill_md, markdown.as_bytes())
        .map_err(|e| e.to_string())?;
    list_bot_skills(data_dir, &valid_bot)?
        .into_iter()
        .find(|s| s.dir_name == dir_name)
        .ok_or_else(|| "saved bot skill could not be reloaded".into())
}

/// Delete one private skill directory owned by `bot_id`.
pub fn delete_bot_skill(data_dir: &Path, bot_id: &str, dir_name: &str) -> Result<bool, String> {
    let valid_bot = validate_bot_id(bot_id)?;
    if dir_name.is_empty() || dir_name.contains(['/', '\\']) || matches!(dir_name, "." | "..") {
        return Err("invalid skill directory name".into());
    }
    let root = pig_utils::skills::bot_root(data_dir, &valid_bot);
    let directory = root.join(dir_name);
    if std::fs::symlink_metadata(&directory).is_err() {
        return Ok(false);
    }
    crate::config::require_real_directory(&root).map_err(|e| e.to_string())?;
    crate::config::require_real_directory(&directory).map_err(|e| e.to_string())?;
    std::fs::remove_dir_all(&directory).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Toggle enable/disable state for a Bot's private skill via `skills-state.json`.
pub fn set_bot_skill_enabled(
    data_dir: &Path,
    bot_id: &str,
    path: &Path,
    enabled: bool,
) -> Result<(), String> {
    let valid_bot = validate_bot_id(bot_id)?;
    let root = pig_utils::skills::bot_root(data_dir, &valid_bot);
    let canonical_root =
        canonicalize_existing(&root).map_err(|_| "bot skills root missing".to_string())?;
    let canonical_path =
        canonicalize_existing(path).map_err(|_| "bot skill file not found".to_string())?;
    if path.file_name().and_then(|n| n.to_str()) != Some(pig_utils::skills::SKILL_FILE)
        || !canonical_path.starts_with(&canonical_root)
    {
        return Err("skill path does not belong to this bot".into());
    }
    crate::config::ensure_private_data_dir(data_dir).map_err(|e| format!("{e:?}"))?;
    let (state_path, text) = pig_utils::skills::skills_state_after_toggle(data_dir, path, enabled)
        .map_err(|e| format!("{e:?}"))?;
    crate::config::write_settings_file(&state_path, text.as_bytes()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_folders_guardrail_enforces_canonical_prefix() {
        let root = std::env::temp_dir().join(format!(
            "pig-bot-allowed-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let allowed = root.join("allowed-repo");
        let nested = allowed.join("crates").join("api");
        let outside = root.join("secret-repo");
        std::fs::create_dir_all(&nested).expect("mkdir nested");
        std::fs::create_dir_all(&outside).expect("mkdir outside");

        let mut bot = builtin_bots()
            .into_iter()
            .find(|b| b.bot_id == "pig-orchestrator")
            .expect("orchestrator");
        assert!(is_path_allowed_for_bot(&bot, &outside));

        bot.allowed_folders = vec![allowed.display().to_string()];
        assert!(is_path_allowed_for_bot(&bot, &allowed));
        assert!(is_path_allowed_for_bot(&bot, &nested));
        assert!(!is_path_allowed_for_bot(&bot, &outside));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn specialist_bot_can_dispatch_sessions_but_cannot_invoke_global_control_plane_admin_tools() {
        let specialist = BotCapabilities::specialist();
        assert!(
            check_tool_capability("ControlPlaneSessionCreate", false, Some(&specialist), false, false)
                .is_ok()
        );
        assert!(
            check_tool_capability("ControlPlaneQuestionReply", false, Some(&specialist), false, false)
                .is_ok()
        );
        assert!(
            check_tool_capability("ControlPlaneDevicesList", false, Some(&specialist), false, false)
                .is_err()
        );
        assert!(
            check_tool_capability("ControlPlaneBotDelete", false, Some(&specialist), false, false)
                .is_err()
        );
        assert!(
            check_tool_capability("control_plane__list_devices", false, Some(&specialist), false, false)
                .is_err()
        );

        let assistant = BotCapabilities::global_assistant();
        assert!(
            check_tool_capability("ControlPlaneSessionCreate", false, Some(&assistant), false, false)
                .is_err()
        );

        let orch = BotCapabilities::orchestrator();
        assert!(
            check_tool_capability("ControlPlaneDevicesList", false, Some(&orch), true, false).is_ok()
        );
        assert!(
            check_tool_capability("ControlPlaneSessionCreate", false, Some(&orch), true, false).is_ok()
        );
        assert!(
            check_tool_capability("Agent", false, Some(&orch), false, false).is_err()
        );

        // Ordinary project sessions (capabilities == None) allow Agent/AgentSwarm
        // and block Bot session-dispatch / global control-plane admin tools.
        assert!(check_tool_capability("Agent", false, None, false, false).is_ok());
        assert!(check_tool_capability("AgentSwarm", false, None, false, false).is_ok());
        assert!(
            check_tool_capability("ControlPlaneSessionCreate", false, None, false, false).is_err()
        );
        assert!(
            check_tool_capability("ControlPlaneDevicesList", false, None, false, false).is_err()
        );
    }

    #[test]
    fn global_session_blocks_workspace_tools_except_personal_memory_io() {
        let caps = BotCapabilities::specialist();
        assert!(check_tool_capability("ExecCommand", false, Some(&caps), true, false).is_err());
        assert!(check_tool_capability("Read", false, Some(&caps), true, false).is_err());
        assert!(check_tool_capability("Read", false, Some(&caps), true, true).is_ok());
        assert!(check_tool_capability("Write", false, Some(&caps), true, true).is_ok());
    }

    #[test]
    fn fine_grained_capabilities_enforce_network_skills_mcp_and_subagents() {
        let mut caps = BotCapabilities::specialist();
        caps.network = false;
        caps.browser = false;
        caps.skills = false;
        caps.mcp = false;
        caps.subagents = false;
        assert!(check_tool_capability("FetchURL", false, Some(&caps), false, false).is_err());
        assert!(check_tool_capability("Browser", false, Some(&caps), false, false).is_err());
        assert!(check_tool_capability("Skill", false, Some(&caps), false, false).is_err());
        assert!(check_tool_capability("mcp__github__issues", true, Some(&caps), false, false).is_err());
        assert!(check_tool_capability("Agent", false, Some(&caps), false, false).is_err());
        assert!(check_tool_capability("AgentSwarm", false, Some(&caps), false, false).is_err());
    }

    #[test]
    fn channel_workspace_validation_blocks_roots_and_data_dir() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("pig-chan-ws-val-{}-{stamp}", std::process::id()));
        let data_dir = root.join("data");
        let project = root.join("project-a");
        std::fs::create_dir_all(&data_dir).expect("data_dir");
        std::fs::create_dir_all(&project).expect("project");

        assert!(validate_channel_workspace_path(&data_dir, "", None).is_err());
        assert!(validate_channel_workspace_path(&data_dir, &data_dir.display().to_string(), None).is_err());
        assert!(validate_channel_workspace_path(&data_dir, &data_dir.join("memories").display().to_string(), None).is_err());
        assert!(validate_channel_workspace_path(&data_dir, &root.display().to_string(), None).is_err());
        #[cfg(windows)]
        assert!(validate_channel_workspace_path(&data_dir, "C:\\", None).is_err());
        #[cfg(not(windows))]
        assert!(validate_channel_workspace_path(&data_dir, "/", None).is_err());

        let ok = validate_channel_workspace_path(&data_dir, &project.display().to_string(), None)
            .expect("sibling project directory must be allowed");
        assert!(ok.contains("project-a"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
