use super::*;

use crate::config::WorkspaceTrust;

/// agents-state.json: runtime-writable subagent overrides (for changing subagent models in the settings page)
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct AgentsState {
    #[serde(default)]
    model_overrides: HashMap<String, ModelOverride>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct ModelOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thought_level: Option<String>,
}

pub(crate) fn state_path(data_dir: &Path) -> PathBuf {
    data_dir.join("agents-state.json")
}

/// Missing file / parse failure = empty state (non-fatal)
pub(crate) fn load_agents_state(data_dir: &Path) -> AgentsState {
    let Ok(raw) = std::fs::read_to_string(state_path(data_dir)) else {
        return AgentsState::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Read-modify-write agents-state.json: passing None for both keys deletes the entry for
/// that name. create_dir_all before writing; serialized pretty. Used by the settings page UI.
pub fn set_model_override(
    data_dir: &Path,
    name: &str,
    model: Option<&str>,
    thought_level: Option<&str>,
) -> Result<(), String> {
    let mut state = load_agents_state(data_dir);
    // Blank strings are treated as None
    let model = model.map(str::trim).filter(|m| !m.is_empty());
    let thought_level = thought_level.map(str::trim).filter(|l| !l.is_empty());
    match (model, thought_level) {
        (None, None) => {
            state.model_overrides.remove(name);
        }
        (model, thought_level) => {
            state.model_overrides.insert(
                name.to_string(),
                ModelOverride {
                    model: model.map(str::to_string),
                    thought_level: thought_level.map(str::to_string),
                },
            );
        }
    }
    std::fs::create_dir_all(data_dir).map_err(|e| {
        format!(
            "Failed to create data directory {}: {e}",
            data_dir.display()
        )
    })?;
    if let Err(error) = crate::config::ensure_private_data_dir(data_dir) {
        return Err(format!(
            "Failed to secure data directory {}: {error:?}",
            data_dir.display()
        ));
    }
    let raw = serde_json::to_string_pretty(&state)
        .map_err(|e| format!("Failed to serialize agents-state: {e}"))?;
    crate::config::write_private_file(&state_path(data_dir), raw.as_bytes())
        .map_err(|e| format!("Failed to write agents-state.json: {e:?}"))
}

/// Load profiles under one workspace-trust decision. A trusted workspace keeps
/// the project level (project > user > built-in); an untrusted one uses only
/// the user and built-in levels. The trust token must name the same canonical
/// workspace, so it cannot be reused for another checkout.
pub fn load_profiles_with_trust(
    cwd: &Path,
    data_dir: &Path,
    trust: &WorkspaceTrust,
) -> Vec<AgentProfile> {
    load_profiles_inner(cwd, data_dir, trust.admits(cwd), Vec::new())
}

/// The effective profiles with the enabled packages' contributions inserted
/// between the built-ins and the user directory: a package can add profiles,
/// but it never silently replaces a user or project profile of the same name.
/// Within the plugin level the first package by id wins, so the result does not
/// depend on discovery order.
pub fn load_profiles_with_plugins(
    cwd: &Path,
    data_dir: &Path,
    trust: &WorkspaceTrust,
    plugins: &crate::plugins::SharedPluginRegistry,
) -> Vec<AgentProfile> {
    let packages = plugins
        .lock()
        .map(|registry| crate::plugins::enabled_packages(&registry, trust))
        .unwrap_or_else(|_| Ok(Vec::new()))
        .unwrap_or_default();
    let mut contributed = Vec::new();
    for package in packages {
        for agent in package.contributions.agents {
            contributed.push((
                package.id.clone(),
                AgentProfile {
                    name: agent.name,
                    description: agent.description,
                    tools: agent.tools,
                    subagents: None,
                    model: agent.model,
                    thought_level: agent.thought_level,
                    max_turns: agent.max_turns,
                    inject_agents_md: agent.inject_agents_md,
                    system_prompt: agent.system_prompt,
                    source: AgentSource::Plugin,
                },
            ));
        }
    }
    load_profiles_inner(cwd, data_dir, trust.admits(cwd), contributed)
}

fn load_profiles_inner(
    cwd: &Path,
    data_dir: &Path,
    include_project: bool,
    plugin_profiles: Vec<(String, AgentProfile)>,
) -> Vec<AgentProfile> {
    let mut by_name: HashMap<String, AgentProfile> = HashMap::new();
    for profile in builtin_profiles() {
        by_name.insert(profile.name.clone(), profile);
    }
    // Plugin level: an enabled package may add a profile or replace a built-in
    // of the same name; two packages claiming one name keep the first by id.
    for (package, profile) in plugin_profiles {
        if by_name
            .get(&profile.name)
            .is_some_and(|existing| existing.source == AgentSource::Plugin)
        {
            tracing::warn!(
                package,
                profile = profile.name,
                "ignored a plugin agent profile whose name another package already contributes"
            );
            continue;
        }
        by_name.insert(profile.name.clone(), profile);
    }
    // Directory precedence: project > user > built-in/plugin; same name replaces wholesale
    let mut levels = vec![(data_dir.join("agents"), AgentSource::User)];
    if include_project {
        levels.push((cwd.join(".pigcode").join("agents"), AgentSource::Project));
    }
    for (dir, source) in levels {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue; // missing directory = empty
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
            .collect();
        files.sort(); // stable order by file name within a directory for predictable behavior
        for path in files {
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue; // skip read failures, non-fatal
            };
            match parse_agent_markdown(&content) {
                Ok(mut profile) => {
                    profile.source = source;
                    by_name.insert(profile.name.clone(), profile);
                }
                Err(e) => {
                    tracing::warn!(
                        "skipping unparsable subagent profile {}: {e}",
                        path.display()
                    );
                }
            }
        }
    }
    // State overrides: they apply only to profiles "whose frontmatter does not explicitly
    // specify a model" (built-ins always qualify), so they are applied uniformly after the
    // override merge — user/project profiles replacing built-ins by name still keep their
    // overrides.
    let state = load_agents_state(data_dir);
    for (name, profile) in by_name.iter_mut() {
        if profile.model.is_some() {
            continue;
        }
        if let Some(override_) = state.model_overrides.get(name) {
            if let Some(model) = override_.model.as_ref().filter(|m| !m.trim().is_empty()) {
                profile.model = Some(model.clone());
            }
            if let Some(level) = override_
                .thought_level
                .as_ref()
                .filter(|l| !l.trim().is_empty())
            {
                profile.thought_level = Some(level.clone());
            }
        }
    }
    let mut profiles: Vec<AgentProfile> = by_name.into_values().collect();
    profiles.sort_by(|a, b| a.name.cmp(&b.name));
    profiles
}

/// Public projection of one effective subagent profile for settings UI management.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentProfileSnapshot {
    pub name: String,
    pub description: String,
    /// `"built_in" | "plugin" | "user" | "project"`
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents: Option<Vec<String>>,
    /// Model declared in the profile's own frontmatter (before runtime overrides).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_thought_level: Option<String>,
    /// Runtime override stored in `agents-state.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_thought_level: Option<String>,
    /// Effective model used at runtime after merging frontmatter + state override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_thought_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<usize>,
    pub inject_agents_md: bool,
    pub system_prompt: String,
    pub editable: bool,
    pub shadows_builtin: bool,
}

/// Complete subagent configuration snapshot for the settings page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentsSnapshot {
    pub cwd: String,
    pub user_dir: String,
    pub project_dir: String,
    pub project_trusted: bool,
    pub untrusted_project_count: usize,
    pub profiles: Vec<SubagentProfileSnapshot>,
    pub available_tools: Vec<String>,
}

/// Payload for creating or updating a user/project Markdown subagent profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentSaveInput {
    pub name: String,
    #[serde(default)]
    pub previous_name: Option<String>,
    /// `"user"` or `"project"`
    pub scope: String,
    pub description: String,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub subagents: Option<Vec<String>>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub thought_level: Option<String>,
    #[serde(default)]
    pub max_turns: Option<usize>,
    #[serde(default = "default_inject_agents_md")]
    pub inject_agents_md: bool,
    pub system_prompt: String,
}

fn default_inject_agents_md() -> bool {
    true
}

/// Built-in child tool names derived directly from `crate::tool::all()`,
/// excluding tools forbidden in subagent child sessions.
pub fn available_child_tool_names() -> Vec<String> {
    crate::tool::all()
        .into_iter()
        .map(|tool| tool.name().to_string())
        .filter(|name| !FORBIDDEN_CHILD_TOOLS.contains(&name.as_str()))
        .collect()
}

fn format_frontmatter_scalar(raw: &str) -> String {
    let single_line = raw
        .replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let needs_quotes = single_line.is_empty()
        || single_line.contains(':')
        || single_line.contains('#')
        || single_line.starts_with('[')
        || single_line.starts_with('"')
        || single_line.starts_with('\'');
    if !needs_quotes {
        return single_line;
    }
    if !single_line.contains('"') {
        format!("\"{single_line}\"")
    } else if !single_line.contains('\'') {
        format!("'{single_line}'")
    } else {
        format!("\"{}\"", single_line.replace('"', "'"))
    }
}

/// Renders a validated subagent profile into canonical YAML-frontmatter Markdown
/// and verifies round-trip parsing before returning.
pub fn render_agent_markdown(input: &SubagentSaveInput) -> Result<String, String> {
    let name = input.name.trim();
    if !valid_name(name) {
        return Err(format!(
            "Invalid subagent name \"{name}\": must match ^[a-zA-Z0-9-]{{3,50}}$ (3-50 ASCII letters, digits, or hyphens)"
        ));
    }
    let description = input.description.trim();
    if description.is_empty() {
        return Err("Subagent description cannot be empty".to_string());
    }
    let body = input.system_prompt.trim();
    if body.is_empty() {
        return Err("Subagent system prompt cannot be empty".to_string());
    }
    if input.max_turns == Some(0) {
        return Err("maxTurns must be a positive integer (0 is not allowed)".to_string());
    }

    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("name: {name}\n"));
    out.push_str(&format!(
        "description: {}\n",
        format_frontmatter_scalar(description)
    ));

    if let Some(tools) = &input.tools {
        let cleaned: Vec<String> = tools
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if !cleaned.is_empty() {
            out.push_str("tools:\n");
            for tool in cleaned {
                out.push_str(&format!("  - {}\n", format_frontmatter_scalar(&tool)));
            }
        }
    }

    if let Some(subagents) = &input.subagents {
        let cleaned: Vec<String> = subagents
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if cleaned.is_empty() {
            out.push_str("subagents: []\n");
        } else {
            out.push_str("subagents:\n");
            for child in cleaned {
                out.push_str(&format!("  - {}\n", format_frontmatter_scalar(&child)));
            }
        }
    }

    if let Some(model) = input.model.as_deref().and_then(parse_model_value) {
        out.push_str(&format!("model: {}\n", format_frontmatter_scalar(&model)));
        if let Some(level) = input
            .thought_level
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
        {
            out.push_str(&format!(
                "thoughtLevel: {}\n",
                format_frontmatter_scalar(level)
            ));
        }
    }

    if let Some(max_turns) = input.max_turns {
        out.push_str(&format!("maxTurns: {max_turns}\n"));
    }
    if !input.inject_agents_md {
        out.push_str("injectAgentsMd: false\n");
    }

    out.push_str("---\n\n");
    out.push_str(body);
    out.push('\n');

    // Guarantee round-trip parseability before touching disk.
    parse_agent_markdown(&out)?;
    Ok(out)
}

fn scope_agents_dir(
    cwd: &Path,
    data_dir: &Path,
    trust: &WorkspaceTrust,
    scope: &str,
) -> Result<(PathBuf, bool), String> {
    match scope {
        "user" => Ok((data_dir.join("agents"), true)),
        "project" => {
            if !trust.admits(cwd) {
                return Err(
                    "Project workspace must be trusted before modifying .pigcode/agents profiles"
                        .to_string(),
                );
            }
            Ok((cwd.join(".pigcode").join("agents"), false))
        }
        other => Err(format!("Unsupported subagent scope \"{other}\"")),
    }
}

fn remove_named_profile_files(
    dir: &Path,
    target_name: &str,
    skip_path: Option<&Path>,
) -> Result<bool, String> {
    if !valid_name(target_name) {
        return Err(format!("Invalid subagent name \"{target_name}\""));
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(false);
    };
    let mut removed = false;
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if skip_path.is_some_and(|skip| skip == path) {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let matches_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| stem == target_name);
        let matches_frontmatter = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| parse_agent_markdown(&raw).ok())
            .is_some_and(|p| p.name == target_name);
        if matches_stem || matches_frontmatter {
            std::fs::remove_file(&path)
                .map_err(|e| format!("Failed to delete {}: {e}", path.display()))?;
            removed = true;
        }
    }
    Ok(removed)
}

/// Writes or updates a user/project subagent Markdown profile under `{data_dir}/agents`
/// or `{cwd}/.pigcode/agents`.
pub fn save_profile(
    cwd: &Path,
    data_dir: &Path,
    trust: &WorkspaceTrust,
    input: &SubagentSaveInput,
) -> Result<PathBuf, String> {
    let rendered = render_agent_markdown(input)?;
    let (dir, is_private_user_dir) = scope_agents_dir(cwd, data_dir, trust, &input.scope)?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create agents directory {}: {e}", dir.display()))?;
    if is_private_user_dir {
        let _ = crate::config::ensure_private_data_dir(data_dir);
    }
    let target_name = input.name.trim();
    let target_path = dir.join(format!("{target_name}.md"));
    if is_private_user_dir {
        crate::config::write_private_file(&target_path, rendered.as_bytes())
            .map_err(|e| format!("Failed to write {}: {e:?}", target_path.display()))?;
    } else {
        std::fs::write(&target_path, rendered.as_bytes())
            .map_err(|e| format!("Failed to write {}: {e}", target_path.display()))?;
    }

    if let Some(prev) = input
        .previous_name
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != target_name)
        && valid_name(prev)
    {
        let _ = remove_named_profile_files(&dir, prev, Some(&target_path));
    }
    Ok(target_path)
}

/// Deletes a user or project subagent Markdown profile by name.
pub fn delete_profile(
    cwd: &Path,
    data_dir: &Path,
    trust: &WorkspaceTrust,
    scope: &str,
    name: &str,
) -> Result<bool, String> {
    let trimmed = name.trim();
    if !valid_name(trimmed) {
        return Err(format!("Invalid subagent name \"{trimmed}\""));
    }
    let (dir, _) = scope_agents_dir(cwd, data_dir, trust, scope)?;
    remove_named_profile_files(&dir, trimmed, None)
}

/// Returns the complete effective subagent snapshot (including source metadata,
/// file paths, declared vs. overridden models, and untrusted project counts).
pub fn inspect_profiles(
    cwd: &Path,
    data_dir: &Path,
    trust: &WorkspaceTrust,
) -> SubagentsSnapshot {
    let project_trusted = trust.admits(cwd);
    let user_dir = data_dir.join("agents");
    let project_dir = cwd.join(".pigcode").join("agents");

    let untrusted_project_count = if project_trusted {
        0
    } else {
        std::fs::read_dir(&project_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "md"))
            .count()
    };

    let builtin_names: std::collections::HashSet<String> =
        builtin_profiles().into_iter().map(|p| p.name).collect();

    struct Record {
        profile: AgentProfile,
        plugin_id: Option<String>,
        path: Option<String>,
    }

    let mut by_name: HashMap<String, Record> = HashMap::new();
    for profile in builtin_profiles() {
        by_name.insert(
            profile.name.clone(),
            Record {
                profile,
                plugin_id: None,
                path: None,
            },
        );
    }

    let registry = crate::plugins::PluginRegistry::new(data_dir.to_path_buf());
    let packages = crate::plugins::enabled_packages(&registry, trust).unwrap_or_default();
    for package in packages {
        for agent in package.contributions.agents {
            if by_name
                .get(&agent.name)
                .is_some_and(|existing| existing.profile.source == AgentSource::Plugin)
            {
                continue;
            }
            let profile = AgentProfile {
                name: agent.name,
                description: agent.description,
                tools: agent.tools,
                subagents: None,
                model: agent.model,
                thought_level: agent.thought_level,
                max_turns: agent.max_turns,
                inject_agents_md: agent.inject_agents_md,
                system_prompt: agent.system_prompt,
                source: AgentSource::Plugin,
            };
            by_name.insert(
                profile.name.clone(),
                Record {
                    profile,
                    plugin_id: Some(package.id.clone()),
                    path: None,
                },
            );
        }
    }

    let mut levels = vec![(user_dir.clone(), AgentSource::User)];
    if project_trusted {
        levels.push((project_dir.clone(), AgentSource::Project));
    }
    for (dir, source) in levels {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
            .collect();
        files.sort();
        for path in files {
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Ok(mut profile) = parse_agent_markdown(&content) {
                profile.source = source;
                by_name.insert(
                    profile.name.clone(),
                    Record {
                        profile,
                        plugin_id: None,
                        path: Some(path.display().to_string()),
                    },
                );
            }
        }
    }

    let state = load_agents_state(data_dir);
    let mut profiles: Vec<SubagentProfileSnapshot> = by_name
        .into_values()
        .map(|rec| {
            let name = rec.profile.name;
            let declared_model = rec.profile.model;
            let declared_thought_level = rec.profile.thought_level;
            let override_entry = state.model_overrides.get(&name);
            let override_model = override_entry
                .and_then(|o| o.model.as_ref())
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty());
            let override_thought_level = override_entry
                .and_then(|o| o.thought_level.as_ref())
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty());
            let (effective_model, effective_thought_level) = if declared_model.is_some() {
                (declared_model.clone(), declared_thought_level.clone())
            } else {
                (
                    override_model.clone(),
                    override_thought_level
                        .clone()
                        .or_else(|| declared_thought_level.clone()),
                )
            };
            let editable = match rec.profile.source {
                AgentSource::User => true,
                AgentSource::Project => project_trusted,
                AgentSource::BuiltIn | AgentSource::Plugin => false,
            };
            let shadows_builtin =
                rec.profile.source != AgentSource::BuiltIn && builtin_names.contains(&name);
            SubagentProfileSnapshot {
                name,
                description: rec.profile.description,
                source: rec.profile.source.as_str().to_string(),
                plugin_id: rec.plugin_id,
                path: rec.path,
                tools: rec.profile.tools,
                subagents: rec.profile.subagents,
                declared_model,
                declared_thought_level,
                override_model,
                override_thought_level,
                effective_model,
                effective_thought_level,
                max_turns: rec.profile.max_turns,
                inject_agents_md: rec.profile.inject_agents_md,
                system_prompt: rec.profile.system_prompt,
                editable,
                shadows_builtin,
            }
        })
        .collect();

    profiles.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "built_in" => 0,
            "plugin" => 1,
            "user" => 2,
            "project" => 3,
            _ => 4,
        };
        rank(&a.source)
            .cmp(&rank(&b.source))
            .then_with(|| a.name.cmp(&b.name))
    });

    SubagentsSnapshot {
        cwd: cwd.display().to_string(),
        user_dir: user_dir.display().to_string(),
        project_dir: project_dir.display().to_string(),
        project_trusted,
        untrusted_project_count,
        profiles,
        available_tools: available_child_tool_names(),
    }
}

/// Normalization: lowercase + drop whitespace/hyphens/underscores ("My Agent" ≈ "my-agent" ≈ "my_agent")
pub(crate) fn normalize_name(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod trust_tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "pig-agent-store-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&dir).expect("temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_profile(directory: &Path, file: &str, name: &str, description: &str) {
        std::fs::create_dir_all(directory).expect("agents dir");
        std::fs::write(
            directory.join(file),
            format!("---\nname: {name}\ndescription: {description}\n---\nbody"),
        )
        .expect("profile");
    }

    /// Project profiles are repository content: they only activate through a
    /// trust token for this workspace; an untrusted workspace sees user-level
    /// and built-in profiles only.
    #[test]
    fn project_profiles_require_trust() {
        let tmp = TempDir::new("trust");
        let data = tmp.0.join("data");
        let ws = tmp.0.join("workspace");
        let other = tmp.0.join("other");
        write_profile(
            &data.join("agents"),
            "user.md",
            "user-agent",
            "user-level profile",
        );
        write_profile(
            &ws.join(".pigcode/agents"),
            "explore.md",
            "explore",
            "project explore",
        );
        write_profile(
            &ws.join(".pigcode/agents"),
            "new.md",
            "project-agent",
            "project-only profile",
        );

        let names = |profiles: Vec<AgentProfile>| {
            profiles
                .into_iter()
                .map(|profile| profile.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(load_profiles_with_trust(
                &ws,
                &data,
                &WorkspaceTrust::new(&ws, /*trusted*/ true)
            )),
            vec!["explore", "general-purpose", "project-agent", "user-agent"],
            "a trusted workspace sees every level"
        );

        let untrusted = load_profiles_with_trust(&ws, &data, &WorkspaceTrust::untrusted(&ws));
        assert!(
            !names(untrusted.clone()).contains(&"project-agent".to_string()),
            "an untrusted project profile does not load"
        );
        let explore = untrusted
            .iter()
            .find(|profile| profile.name == "explore")
            .expect("builtin explore");
        assert_eq!(explore.source, AgentSource::BuiltIn);

        let trusted = load_profiles_with_trust(&ws, &data, &WorkspaceTrust::new(&ws, true));
        let trusted_names = names(trusted.clone());
        assert!(trusted_names.contains(&"project-agent".to_string()));
        let explore = trusted
            .iter()
            .find(|profile| profile.name == "explore")
            .expect("project explore");
        assert_eq!(explore.source, AgentSource::Project);
        assert_eq!(explore.description, "project explore");

        let foreign = load_profiles_with_trust(&ws, &data, &WorkspaceTrust::new(&other, true));
        assert!(!names(foreign).contains(&"project-agent".to_string()));
    }

    #[test]
    fn save_inspect_override_and_delete_profiles_roundtrip() {
        let tmp = TempDir::new("crud");
        let ws = tmp.0.join("ws");
        let data = tmp.0.join("data");
        std::fs::create_dir_all(&ws).expect("ws");
        std::fs::create_dir_all(&data).expect("data");

        let untrusted = WorkspaceTrust::untrusted(&ws);
        let trusted = WorkspaceTrust::new(&ws, true);

        let project_input = SubagentSaveInput {
            name: "proj-auditor".to_string(),
            previous_name: None,
            scope: "project".to_string(),
            description: "Audits project code".to_string(),
            tools: Some(vec!["Read".to_string(), "Grep".to_string()]),
            subagents: Some(vec![]),
            model: None,
            thought_level: None,
            max_turns: Some(12),
            inject_agents_md: false,
            system_prompt: "Inspect code carefully.".to_string(),
        };
        assert!(save_profile(&ws, &data, &untrusted, &project_input).is_err());

        save_profile(&ws, &data, &trusted, &project_input).expect("save project profile");
        let snap_untrusted = inspect_profiles(&ws, &data, &untrusted);
        assert!(!snap_untrusted.project_trusted);
        assert_eq!(snap_untrusted.untrusted_project_count, 1);
        assert!(!snap_untrusted.profiles.iter().any(|p| p.name == "proj-auditor"));

        let snap_trusted = inspect_profiles(&ws, &data, &trusted);
        assert!(snap_trusted.project_trusted);
        assert_eq!(snap_trusted.untrusted_project_count, 0);
        let proj = snap_trusted
            .profiles
            .iter()
            .find(|p| p.name == "proj-auditor")
            .expect("proj-auditor present");
        assert_eq!(proj.source, "project");
        assert_eq!(proj.max_turns, Some(12));
        assert!(!proj.inject_agents_md);
        assert_eq!(proj.subagents, Some(vec![]));

        let user_input = SubagentSaveInput {
            name: "sql-reviewer".to_string(),
            previous_name: None,
            scope: "user".to_string(),
            description: "Reviews SQL: queries & migrations".to_string(),
            tools: Some(vec!["Read".to_string()]),
            subagents: None,
            model: Some("openai/gpt-5".to_string()),
            thought_level: Some("medium".to_string()),
            max_turns: None,
            inject_agents_md: true,
            system_prompt: "Check every migration for locks.".to_string(),
        };
        save_profile(&ws, &data, &trusted, &user_input).expect("save user profile");
        set_model_override(&data, "explore", Some("deepseek/deepseek-flash"), Some("low"))
            .expect("override explore");

        let snap = inspect_profiles(&ws, &data, &trusted);
        let explore = snap.profiles.iter().find(|p| p.name == "explore").unwrap();
        assert_eq!(explore.override_model.as_deref(), Some("deepseek/deepseek-flash"));
        assert_eq!(explore.effective_model.as_deref(), Some("deepseek/deepseek-flash"));
        assert_eq!(explore.effective_thought_level.as_deref(), Some("low"));

        let renamed = SubagentSaveInput {
            name: "db-reviewer".to_string(),
            previous_name: Some("sql-reviewer".to_string()),
            ..user_input
        };
        save_profile(&ws, &data, &trusted, &renamed).expect("rename user profile");
        let after_rename = inspect_profiles(&ws, &data, &trusted);
        assert!(!after_rename.profiles.iter().any(|p| p.name == "sql-reviewer"));
        assert!(after_rename.profiles.iter().any(|p| p.name == "db-reviewer"));

        assert!(delete_profile(&ws, &data, &trusted, "user", "db-reviewer").expect("delete"));
        let after_delete = inspect_profiles(&ws, &data, &trusted);
        assert!(!after_delete.profiles.iter().any(|p| p.name == "db-reviewer"));
        assert!(after_delete.available_tools.iter().any(|t| t == "ApplyPatch"));
        assert!(!after_delete.available_tools.iter().any(|t| t == "MultiEdit"));
        assert!(!after_delete.available_tools.iter().any(|t| FORBIDDEN_CHILD_TOOLS.contains(&t.as_str())));
    }
}
