use super::*;

fn default_wake_true() -> bool {
    true
}

/// A session action a plugin requests through its host services. The core
/// runner is the only place that touches sessions, so every action arrives as
/// one narrow Op and answers with one `Event::PluginSessionResult`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginSessionAction {
    /// Create a session in `cwd` (the plugin's declared workspace), with the
    /// host's inherited/default permissions rather than caller-selected ones.
    Create {
        cwd: PathBuf,
        #[serde(default)]
        provider_id: Option<String>,
        #[serde(default)]
        model_id: Option<String>,
        #[serde(default)]
        reasoning_level: Option<String>,
    },
    /// Send a message to an existing session under its own current
    /// permissions (a plugin can never widen them).
    Send {
        session_id: String,
        content: String,
        #[serde(default)]
        delivery: MessageDelivery,
    },
    /// Stop the session's running turn.
    Interrupt { session_id: String },
    /// Wait for the session's running turn, or answer `idle` at once.
    Wait { session_id: String, timeout_ms: u64 },
    /// One non-streaming model call with a purpose and explicit limits.
    Model {
        #[serde(default)]
        session_id: Option<String>,
        purpose: String,
        #[serde(default)]
        system: Option<String>,
        prompt: String,
        #[serde(default)]
        max_output_tokens: Option<u64>,
    },
    /// The subagent profiles a session can delegate to.
    AgentList {
        #[serde(default)]
        session_id: Option<String>,
    },
    /// Start a delegated subagent in an idle session.
    AgentStart {
        session_id: String,
        profile: String,
        prompt: String,
        description: String,
        #[serde(default)]
        background: bool,
    },
    /// Steer a running delegated subagent.
    AgentSend {
        session_id: String,
        agent_id: String,
        message: String,
    },
    /// Wait for a delegated subagent to settle.
    AgentWait {
        session_id: String,
        agent_id: String,
        timeout_ms: u64,
    },
    /// Stop a delegated subagent.
    AgentStop {
        session_id: String,
        agent_id: String,
    },
    /// Read a delegated subagent's conversation projection.
    AgentRead {
        session_id: String,
        agent_id: String,
    },
}

/// UI → core commands
#[derive(Clone, Debug, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum Op {
    NewSession {
        cwd: PathBuf,
        /// Current model selection in the UI; None → the workspace's most recently
        /// active session / config default
        provider_id: Option<String>,
        model_id: Option<String>,
        /// Current reasoning level in the UI (adopted as-is, None = off; the seeded
        /// level arrives via the UI hero defaults)
        reasoning_level: Option<String>,
        /// Current permissions in the UI; None → the workspace's most recently
        /// active session / default
        permissions: Option<PermissionSettings>,
        /// Plan mode switch (None/false = off; not seeded — plan is a transient state)
        #[serde(default)]
        plan_enabled: Option<bool>,
        /// Optional persistent Bot identity bound to this session.
        #[serde(default)]
        bot_id: Option<String>,
        /// True to create a global (non-project) session without workspace binding.
        #[serde(default)]
        global: bool,
        /// Optional remote device ID (SSH / WSL / Docker) executing this session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
        /// True to spawn this session inside a fresh daemon-managed Git worktree
        /// branched off `cwd` (local Git repositories only).
        #[serde(default)]
        worktree: bool,
        /// Optional Team Channel ID owning this persistent member session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<String>,
    },
    ListBots,
    UpsertBot {
        bot: BotProfile,
    },
    DeleteBot {
        bot_id: String,
    },
    /// Dynamically bind a session to a workspace directory, or unbind it back
    /// to a global (non-project) session when `cwd` is `None`.
    BindSessionWorkspace {
        session_id: String,
        cwd: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    OpenSession {
        session_id: String,
    },
    ListSessions,
    ListAgents {
        session_id: String,
    },
    AgentOutput {
        session_id: String,
        agent_id: String,
    },
    ListWorkspaces,
    AddWorkspace {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    /// Remove the workspace from the sidebar: mark it hidden, keeping the entry and
    /// session data; automatically restored when a new session is created in that workspace
    RemoveWorkspace {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    /// Rename the workspace display name; alias None restores the default directory name
    RenameWorkspace {
        path: PathBuf,
        alias: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    UpdateSessionMeta {
        session_id: String,
        pinned: Option<bool>,
        archived: Option<bool>,
        /// Manual rename (sets `title_source = Custom` and cancels in-flight auto-naming)
        title: Option<String>,
    },
    /// Force AI regeneration of a session's title from its user messages
    RegenerateTitle {
        session_id: String,
    },
    /// Delete a session: clears sessions plus related tables + the rollout JSONL,
    /// unrecoverable
    DeleteSession {
        session_id: String,
    },
    /// Fork a session: derive a new session from the first N turns of the source's
    /// history (the boundary includes the Nth turn itself); after creation it opens
    /// via the OpenSession cold path (SessionConfigured + replay)
    ForkSession {
        session_id: String,
        /// Number of turns kept (≥1, 0 clamps to 1; exceeding the source's total
        /// turns = full copy)
        turns: usize,
    },
    /// Recall the last user message: truncates the last User rollout record and
    /// everything after it (the whole turn it triggered) out of the model context
    /// and the UI transcript. Append-only on disk (a Recall marker record), so the
    /// turn's usage statistics survive. Rejected while a turn is in flight
    RecallLastMessage {
        session_id: String,
    },
    /// Rewind the last `turns` user messages (1 = same as RecallLastMessage) out
    /// of the model context and UI transcript without touching workspace files.
    /// Append-only on disk (writes `turns` Recall markers) so `api_usage` stats
    /// survive. Rejected while a turn is in flight or when `turns` exceeds the
    /// recallable user turns.
    RewindConversation {
        session_id: String,
        turns: usize,
    },
    /// Clear the model's conversation context for this session while keeping
    /// visible transcript messages and Bot long-term memory intact. Append-only
    /// on disk (`ContextReset` rollout marker) so reopening the session preserves
    /// the divider in the UI while starting model context cleanly from after the
    /// last reset. Rejected while a turn is in flight.
    ClearContext {
        session_id: String,
    },
    SendMessage {
        session_id: String,
        content: String,
        files: Vec<String>,
        /// Explicitly invoked skill names selected via `/skill` chips (rendered
        /// as structured skill chips in the user bubble and preserved on replay).
        #[serde(default)]
        skills: Vec<String>,
        /// Pasted/dragged-in images (raw bytes; core compresses them before they
        /// enter the model context)
        #[serde(default)]
        images: Vec<PendingImage>,
        /// Permissions pinned to this message (the turn runs under them even if
        /// the session's settings change while it is queued)
        permissions: PermissionSettings,
        /// Delivery intent while a turn is running: Queue (default, runs as
        /// the next turn) or Steer (inject into the running turn at the next
        /// safe boundary). Steer falls back to the queue when the turn cannot
        /// be steered (compaction in flight, attachments, oversized text);
        /// ignored while idle
        #[serde(default)]
        delivery: MessageDelivery,
    },
    /// Same as `SendMessage`, plus explicitly `@`-referenced past session IDs
    /// whose bounded read-only transcripts are attached as untrusted background
    /// context for the model.
    SendMessageWithReferences {
        session_id: String,
        content: String,
        files: Vec<String>,
        #[serde(default)]
        skills: Vec<String>,
        #[serde(default)]
        referenced_sessions: Vec<String>,
        #[serde(default)]
        images: Vec<PendingImage>,
        permissions: PermissionSettings,
        #[serde(default)]
        delivery: MessageDelivery,
    },
    /// Execution input with a stable mailbox identity and delivery intent.
    SendExecutionMessage {
        session_id: String,
        message_id: String,
        content: String,
        permissions: PermissionSettings,
        #[serde(default)]
        delivery: MessageDelivery,
    },
    /// Enqueue an asynchronous host/external notification into a session's
    /// durable notification mailbox (e.g., cross-session worktree completion).
    /// When `wake` is true and the session is idle, starts a notification turn.
    EnqueueSessionNotification {
        session_id: String,
        notification: SessionNotification,
        #[serde(default = "default_wake_true")]
        wake: bool,
    },
    /// Append an inline `@Expert` consultation turn into a project session's
    /// rollout and live history append-only (never mutating the system prompt
    /// prefix so Prompt Cache remains intact).
    AppendExpertTurn {
        session_id: String,
        bot_id: String,
        bot_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        user_prompt: String,
        #[serde(default)]
        files: Vec<String>,
        reply_text: String,
    },
    Interrupt {
        session_id: String,
    },
    /// Skip the session's active model-call retry wait (the next attempt starts
    /// immediately); no-op when no wait is in flight
    RetryNow {
        session_id: String,
    },
    ApprovalReply {
        request_id: String,
        decision: ApprovalDecision,
        /// Feedback (kimi Revise: carried to the model for revision when a plan is
        /// rejected; ExitPlanMode only)
        #[serde(default)]
        feedback: Option<String>,
    },
    /// Reply to a structured question: None = the user skipped; the outer vector is
    /// per question, the inner holds that question's selected labels ("Other" free
    /// text goes in as a label verbatim)
    QuestionReply {
        request_id: String,
        answers: Option<Vec<Vec<String>>>,
    },
    SetModel {
        session_id: String,
        provider_id: String,
        model_id: String,
        /// None = reasoning params disabled
        reasoning_level: Option<String>,
    },
    /// Set the reasoning level alone: also effective when no model override exists
    /// (applies to the configured default model) and persisted
    SetReasoning {
        session_id: String,
        reasoning_level: Option<String>,
    },
    GetConfig,
    SaveConfig {
        config: AppConfig,
    },
    TestProvider {
        provider_id: String,
    },
    SetProviderApiKey {
        provider_id: String,
        secret: SecretString,
    },
    ClearProviderApiKey {
        provider_id: String,
    },
    /// Replace the session's permission state (the UI sends a preset's
    /// `permissions()`; a future settings page can send any combination)
    SetPermissions {
        session_id: String,
        permissions: PermissionSettings,
    },
    /// Plan mode switch (orthogonal to exec mode; the model toggles it on its side
    /// via EnterPlanMode/ExitPlanMode)
    SetPlanMode {
        session_id: String,
        enabled: bool,
    },
    SearchFiles {
        session_id: String,
        query: String,
        /// Explicit search directory (the hero workspace when no session is created
        /// yet; None = the session's/default directory)
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    /// Sessionless: query a directory's git info (the hero branch selector)
    GitInfo {
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    CheckoutBranch {
        cwd: PathBuf,
        branch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    /// Sessionless: the workspace's git change list (unstaged + staged, with
    /// untracked line counts)
    GitStatus {
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    /// Sessionless: one file's raw git diff (staged=false unstaged / true staged)
    GitDiff {
        cwd: PathBuf,
        path: String,
        staged: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_device_id: Option<String>,
    },
    /// Cancel one pending message by id (works on both lanes: the future-turn
    /// queue and the steer mailbox of the running turn)
    CancelQueued {
        session_id: String,
        id: String,
    },
    /// Move one pending message before an anchor in its own lane (None = lane
    /// tail; a missing anchor degrades to the lane tail, the item is never lost)
    ReorderQueued {
        session_id: String,
        id: String,
        before_id: Option<String>,
    },
    /// Move one pending message between the queue and steer lanes without
    /// changing its id or its relative order within the shared pending list
    MoveQueuedLane {
        session_id: String,
        id: String,
        steer: bool,
    },
    /// Resume a paused queue (QueueDrainChanged with auto_drain=false): the
    /// queue-lane head starts as the next turn
    ResumeQueue {
        session_id: String,
    },
    /// Resolve a message held by the paused-queue confirmation flow
    /// (Event::HeldQueuePrompt)
    ResolveHeldQueue {
        session_id: String,
        disposition: HeldDisposition,
    },
    /// Send one queued message now: while a turn runs this cancels it (the
    /// wrap-up then starts the moved-to-front item as a fresh turn); while
    /// idle the item starts immediately
    SendQueuedNow {
        session_id: String,
        id: String,
    },
    /// Load a background subagent's full conversation (read-only display in the
    /// right-side "subagent" tab); needs no Session instance, directly reads
    /// {sessions_dir}/{session_id}.agents/{agent_id}.jsonl
    LoadSubagent {
        session_id: String,
        agent_id: String,
    },
    /// Sessionless: look up models.dev metadata by model ID (context/input-output
    /// limits/reasoning levels); a disk cache hit replies directly, a miss (new
    /// model) re-fetches before replying
    ModelLookup {
        id: String,
    },
    Compact {
        session_id: String,
        /// The user's special requirements for this summary (the focus notes appended
        /// in the composer after selecting /compact; aligned with ZCode custom
        /// instructions / kimi-code's custom_instruction_block)
        #[serde(default)]
        instruction: Option<String>,
    },
    /// Query the session's MCP server connection list (for settings page display);
    /// replies with Event::McpServerList
    ListMcpServers {
        session_id: String,
    },
    /// Start an interactive OAuth 2.0 + PKCE loopback authorization flow for a
    /// configured remote MCP HTTP server. Emits `Event::McpOAuthUrl` with the
    /// browser authorization URL and `Event::McpOAuthComplete` when finished.
    StartMcpOAuth {
        session_id: String,
        server_name: String,
    },
    /// Clear persisted OAuth tokens for a configured remote MCP HTTP server.
    ClearMcpOAuth {
        session_id: String,
        server_name: String,
    },
    /// Trust the current workspace's project hooks (.pigcode/hooks.toml): the
    /// canonical root is persisted into security.trusted_projects and the live
    /// session's project hooks become active from the next event on; replies
    /// with Event::ProjectHooksTrusted
    TrustProjectHooks {
        session_id: String,
    },
    /// Trust a local workspace path before a session has been created. This
    /// persists the decision and refreshes matching live sessions without
    /// creating a session or sending a message.
    TrustWorkspace {
        workspace: PathBuf,
    },
    SyncPlugins {
        packages: Vec<PluginPackageSource>,
    },
    SetPluginEnabled {
        package: String,
        digest: String,
        enabled: bool,
    },
    SyncPluginRuntimeContributions {
        request_id: String,
        package: String,
        digest: String,
        epoch: u64,
        generation: u64,
        contributions: PluginContributions,
    },
    CommitPluginUpdate {
        package: String,
        digest: String,
    },
    CancelPluginUpdate {
        package: String,
        digest: String,
    },
    RefreshPluginMarketplace,
    InstallMarketplacePlugin {
        package: PluginMarketplacePackage,
    },
    QuerySkills {
        request_id: String,
        scope: PluginScope,
        session_id: Option<String>,
    },
    ManageSkill {
        request_id: String,
        action: SkillAction,
    },
    QueryPlugin {
        request_id: String,
        package: String,
        digest: String,
        scope: PluginScope,
        session_id: Option<String>,
    },
    PluginAction {
        request_id: String,
        package: String,
        digest: String,
        action: PluginAction,
        session_id: Option<String>,
    },
    PluginToolResult {
        result: PluginToolResult,
    },
    PluginToolsSelection {
        selection: PluginToolsSelection,
    },
    PluginSessionAction {
        request_id: String,
        package: String,
        digest: String,
        action: PluginSessionAction,
    },
    PluginGitRead {
        request_id: String,
        package: String,
        digest: String,
        session_id: String,
        request: PluginGitReadRequest,
    },
    PluginWorkspaceFileRead {
        request_id: String,
        package: String,
        digest: String,
        session_id: String,
        request: PluginWorkspaceFileReadRequest,
    },
    PluginHttpRequest {
        request_id: String,
        package: String,
        digest: String,
        request: PluginHttpRequest,
    },
    PluginProviderList {
        request_id: String,
        package: String,
        digest: String,
    },
    PluginProviderHttpRequest {
        request_id: String,
        package: String,
        digest: String,
        request: PluginProviderHttpRequest,
    },
    PluginQuotaUpsert {
        request_id: String,
        package: String,
        digest: String,
        snapshot: serde_json::Value,
    },
    SetPluginSecret {
        request_id: String,
        package: String,
        digest: String,
        credential: String,
        secret: SecretString,
    },
    ClearPluginSecret {
        request_id: String,
        package: String,
        digest: String,
        credential: String,
    },
    SetPluginCredentialGrant {
        package: String,
        digest: String,
        credential: String,
        origin: String,
        allowed: bool,
    },
    /// Send a question in an ephemeral forked side-channel conversation (`/btw`
    /// or `Side Question`). Reuses the parent session's system prompt, tool
    /// schemas, and history prefix for KV-cache hits, permits only read-only
    /// inspection tools (`Read`, `Grep`, `Glob`, `Lsp`), and never mutates the
    /// parent conversation history or rollout.
    SideQuestionSend {
        session_id: String,
        side_id: String,
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quoted_text: Option<String>,
    },
    /// Cancel an in-flight side-channel question turn without affecting the
    /// parent session.
    SideQuestionInterrupt {
        session_id: String,
        side_id: String,
    },
    /// Cancel and discard an ephemeral side-channel conversation from memory.
    SideQuestionClose {
        session_id: String,
        side_id: String,
    },
    Shutdown,
}
