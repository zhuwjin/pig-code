use super::*;

/// Context for gated execution (the argument bundle of exec_tool_gated_ctx):
/// a root or child Session assembles it from its own fields. Policy state that
/// must be shared across agents (approval reviewer, permission rules, the
/// always-allowed set) is Arc-backed in the Session.
pub(crate) struct GateCtx<'a> {
    pub cwd: &'a Path,
    pub agent_id: &'a str,
    pub run_id: Option<String>,
    /// Canonical permission state for this turn (sandbox + approval + reviewer)
    pub permissions: PermissionSettings,
    /// Root sessions may ask the user for a wider sandbox or credential grant.
    /// A child's scope is fixed at launch; known ordinary approvals are still
    /// shared through `always_allowed`, but new widening is refused here.
    pub allow_scope_widening: bool,
    /// Input media capabilities of the model handling these calls; a tool
    /// result carrying an unsupported media kind is degraded to text.
    pub media: tool::MediaCapabilities,
    pub tracker: &'a mut ChangeTracker,
    pub state: &'a crate::job::SessionToolState,
    /// Only the root session owns the persisted todo snapshot and emits root
    /// TodoListChanged events. Child gates point `state` at a child-local
    /// clone (its own TodoHandle) and set this false.
    pub owns_todo_state: bool,
    pub reviewer: &'a dyn super::ApprovalReviewer,
    /// User/project allow+deny rules (Codex's execpolicy analogue), separate
    /// from the permission state above. Shared through the session so a rule
    /// learned by one agent governs the root and every other child.
    pub permission_rules: &'a Mutex<crate::permissions::PermissionRules>,
    pub always_allowed: &'a Mutex<HashSet<(String, String)>>,
    pub approval_outcomes: &'a ApprovalOutcomes,
    pub session_id: &'a str,
    /// Plan mode toggle: when Write/Edit writes the plan file (kimi
    /// writesOnlyPlanFile), the approval gate passes it through approval-free
    /// (path check in tool::is_plan_file_write)
    pub plan_enabled: bool,
    pub store: &'a Arc<Mutex<Store>>,
    /// Runtime tools beyond the built-ins (MCP and plugins): lookup fallback
    /// by name in the execution segment. The root passes all connected tools;
    /// subagents pass the subset narrowed by profile inheritance rules.
    pub extra_tools: &'a [Box<dyn tool::Tool>],
    /// Lifecycle hook snapshot (PreToolUse/PermissionRequest/PostToolUse fire
    /// inside the gate; shared by the parent session and subagent drives)
    pub hooks: &'a crate::hooks::HookSet,
    /// Conversation history for the hooks' transcript_path snapshot (parent
    /// session's history; background drives carry a detach-time snapshot)
    pub history: &'a [ChatMsg],
    /// Indices of genuine human user messages inside `history` (root sessions
    /// only). Empty for child subagents so parent delegation prompts never
    /// spoof human authorization in the Guardian reviewer.
    pub user_ixs: &'a [Option<usize>],
    /// Frozen project instructions (e.g. `AGENTS.md`) passed as `constraint`
    /// evidence to the Guardian reviewer.
    pub project_instructions: Option<&'a str>,
    /// Inherited human authorization entries from the root session (populated
    /// for child subagents).
    pub inherited_human_instructions: &'a [ReviewEvidenceEntry],
    /// True when executing inside a child subagent.
    pub is_subagent: bool,
    pub timing: Option<Arc<TurnTiming>>,
    /// Explicit Bot capability boundary (None = default coding capabilities,
    /// which still enforces `control_plane = false`).
    pub bot_capabilities: Option<pig_protocol::BotCapabilities>,
    /// True when the session has no bound workspace (global non-project session).
    pub global_session: bool,
}
