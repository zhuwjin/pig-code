use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// Explicit capability boundary granted to a persistent Bot.
///
/// Every Bot can dispatch authorized project worktree sessions by default
/// (`session_dispatch = true`, subject to `allowed_folders`), while global
/// control-plane administration (`control_plane = false`) and nested subagents
/// (`subagents = false`) are explicit opt-in capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCapabilities {
    /// Dispatch and drive project worktree sessions within `allowed_folders`
    /// (`ControlPlaneWorkspacesList`, `ControlPlaneWorktreesList`,
    /// `ControlPlaneSessionsList`, `ControlPlaneSessionCreate/Send/Read/Wait/Stop`,
    /// `ControlPlaneQuestionReply/Escalate`). Defaults to `true`.
    #[serde(default = "default_true")]
    pub session_dispatch: bool,
    /// Global control-plane administration across devices, Bot CRUD, and team
    /// channels (explicitly granted only to orchestrator bots; defaults to false).
    #[serde(default)]
    pub control_plane: bool,
    /// MCP server tools (`ToolSearch` / `CallTool` targeting `mcp__*`).
    #[serde(default = "default_true")]
    pub mcp: bool,
    /// Skill discovery and `Skill` tool invocation.
    #[serde(default = "default_true")]
    pub skills: bool,
    /// Outbound web / network tools (`FetchURL`).
    #[serde(default = "default_true")]
    pub network: bool,
    /// Interactive headless CDP browser automation (`Browser`).
    #[serde(default = "default_true")]
    pub browser: bool,
    /// Local OS Desktop / Computer Use automation (`Desktop`). Defaults to `false`
    /// and additionally requires global `desktop.enabled = true`.
    #[serde(default)]
    pub desktop: bool,
    /// Subagent delegation (`Agent`, `AgentSwarm`). Defaults to `false` so Bots
    /// dispatch project worktree sessions cleanly unless explicitly enabled.
    #[serde(default)]
    pub subagents: bool,
}

impl Default for BotCapabilities {
    fn default() -> Self {
        Self::specialist()
    }
}

impl BotCapabilities {
    pub const fn specialist() -> Self {
        Self {
            session_dispatch: true,
            control_plane: false,
            mcp: true,
            skills: true,
            network: true,
            browser: true,
            desktop: false,
            subagents: false,
        }
    }

    pub const fn global_assistant() -> Self {
        Self {
            session_dispatch: false,
            control_plane: false,
            mcp: true,
            skills: true,
            network: true,
            browser: true,
            desktop: false,
            subagents: false,
        }
    }

    pub const fn orchestrator() -> Self {
        Self {
            session_dispatch: true,
            control_plane: true,
            mcp: true,
            skills: true,
            network: true,
            browser: true,
            desktop: false,
            subagents: false,
        }
    }

    /// True when the Bot can dispatch and drive project sessions.
    pub const fn can_dispatch_sessions(self) -> bool {
        self.session_dispatch || self.control_plane
    }
}

/// Which global/workspace skills a Bot inherits alongside its own private skills.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotSkillMode {
    /// Inherit all enabled global (and trusted project) skills plus this Bot's private skills.
    #[default]
    All,
    /// Inherit only the skills named in `allowed_skills` plus this Bot's private skills.
    Selected,
    /// Use only this Bot's private skills under `{data_dir}/bots/{bot_id}/skills/`.
    OwnOnly,
}

/// Which configured MCP servers a Bot is allowed to connect to and invoke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotMcpMode {
    /// Connect all enabled MCP servers configured for the user/trusted workspace.
    #[default]
    All,
    /// Connect only the MCP servers listed in `allowed_mcp_servers`.
    Selected,
}

/// One private skill owned by a specific Bot (`{data_dir}/bots/{bot_id}/skills/{dir_name}/SKILL.md`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSkillInfo {
    pub bot_id: String,
    pub name: String,
    pub dir_name: String,
    pub path: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when_to_use: Option<String>,
    pub enabled: bool,
    pub has_frontmatter: bool,
    pub markdown: String,
}

/// Persistent Bot entity decoupled from any specific device or workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotProfile {
    pub bot_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_level: Option<String>,
    /// Additional external directories mounted for this Bot to read and write
    /// without outside-workspace confirmation prompts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_folders: Vec<String>,
    #[serde(default)]
    pub capabilities: BotCapabilities,
    #[serde(default)]
    pub skill_mode: BotSkillMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_skills: Vec<String>,
    #[serde(default)]
    pub mcp_mode: BotMcpMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_mcp_servers: Vec<String>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

/// One personal long-term memory markdown file belonging to a `bot_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMemoryFile {
    /// Relative path inside `{data_dir}/memories/bots/{bot_id}/` (e.g. `MEMORY.md` or `prefs.md`).
    pub path: String,
    pub content: String,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub deleted: bool,
}

/// Usage & truncation metrics for a Bot's `MEMORY.md` index against the hard
/// prompt budget (`MEMORY_MAX_LINES` / `MEMORY_MAX_BYTES`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMemoryBudget {
    pub lines: usize,
    pub max_lines: usize,
    pub bytes: usize,
    pub max_bytes: usize,
    pub omitted_lines: usize,
    pub expired_entries: usize,
    pub over_budget: bool,
}

/// Complete inspectable view of a Bot's personal memory directory for UI panels
/// and management RPCs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMemoryInspection {
    pub bot_id: String,
    pub budget: BotMemoryBudget,
    pub files: Vec<BotMemoryFile>,
}

/// One read-only participation entry displayed in a Bot's Inspector so users can
/// trace where a Bot recently assisted (via `@Expert` mention or worktree dispatch)
/// and jump straight back to that project session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotParticipation {
    pub id: String,
    pub bot_id: String,
    pub session_id: String,
    #[serde(default)]
    pub session_title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_branch: Option<String>,
    /// `"expert_mention"` | `"worktree_dispatch"`
    pub kind: String,
    #[serde(default)]
    pub summary: String,
    pub updated_at_ms: u64,
}

/// Persistent `(project_session_id, bot_id) -> expert_session_id` mapping with
/// an incremental rollout watermark so specialist Bots receive only delta updates
/// since their previous invocation in that project session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpertAttachment {
    pub session_id: String,
    pub bot_id: String,
    pub expert_session_id: String,
    pub last_synced_seq: usize,
    pub updated_at_ms: u64,
}

/// Live streaming progress update while a project session's `@Expert` Bot turn is running.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpertStreamUpdate {
    pub session_id: String,
    pub bot_id: String,
    pub bot_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub running: bool,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expert_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_status: Option<String>,
}

/// Tombstone entry for deleted custom bots during multi-device account sync.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotDeletionTombstone {
    pub bot_id: String,
    pub deleted_at_ms: u64,
}

/// Account-level sync bundle exchanged between `pig-daemon` instances via `pig-relay`.
///
/// Contains ONLY bot metadata and bot personal memory files — never workspace
/// source code, tool outputs, conversation transcripts, or model API keys.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSyncPayload {
    #[serde(default)]
    pub bots: Vec<BotProfile>,
    #[serde(default)]
    pub deletions: Vec<BotDeletionTombstone>,
    /// Map of `bot_id` -> personal memory files under `memories/bots/{bot_id}/`.
    #[serde(default)]
    pub memories: BTreeMap<String, Vec<BotMemoryFile>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_capabilities_default_enables_session_dispatch_and_disables_control_plane_and_subagents() {
        let caps = BotCapabilities::default();
        assert!(caps.session_dispatch);
        assert!(caps.can_dispatch_sessions());
        assert!(!caps.control_plane);
        assert!(caps.mcp);
        assert!(caps.skills);
        assert!(caps.network);
        assert!(!caps.subagents);

        let orchestrator = BotCapabilities::orchestrator();
        assert!(orchestrator.session_dispatch);
        assert!(orchestrator.control_plane);
        assert!(!orchestrator.subagents);

        let assistant = BotCapabilities::global_assistant();
        assert!(!assistant.session_dispatch);
        assert!(!assistant.control_plane);
        assert!(!assistant.subagents);
    }

    #[test]
    fn bot_profile_round_trips_compactly() {
        let bot = BotProfile {
            bot_id: "frontend-dev".into(),
            name: "Frontend Dev".into(),
            avatar: Some("sparkles".into()),
            description: "UI specialist".into(),
            system_prompt: "Focus on clean TSX components.".into(),
            provider_id: Some("openai".into()),
            model_id: Some("gpt-5".into()),
            reasoning_level: Some("high".into()),
            allowed_folders: vec!["/work/design-tokens".into()],
            capabilities: BotCapabilities::specialist(),
            skill_mode: BotSkillMode::Selected,
            allowed_skills: vec!["vercel-react-best-practices".into()],
            mcp_mode: BotMcpMode::Selected,
            allowed_mcp_servers: vec!["github".into()],
            builtin: false,
            created_at_ms: 1000,
            updated_at_ms: 2000,
        };
        let encoded = serde_json::to_string(&bot).expect("serialize bot");
        let decoded: BotProfile = serde_json::from_str(&encoded).expect("deserialize bot");
        assert_eq!(decoded, bot);
    }
}
