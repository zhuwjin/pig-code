use super::*;

impl Session {
    /// Shared gated execution (reused by the parent session's general path and the subagent loop):
    /// a thin wrapper — assembles GateCtx from field borrows and forwards to the free function
    /// exec_tool_gated_ctx (foreground and background go through the same gate).
    pub(crate) async fn exec_tool_gated(
        &mut self,
        call: &ToolCall,
        tool: Option<&dyn tool::Tool>,
        item_id: &str,
        turn_id: &str,
        tx: &async_channel::Sender<Event>,
        cancel: &CancellationToken,
    ) -> GatedToolOutcome {
        self.gate_snapshot()
            .exec_tool_gated(call, tool, item_id, turn_id, tx, cancel, &mut self.tracker)
            .await
    }
}

#[derive(Clone)]
pub(super) struct SessionGateSnapshot {
    cwd: PathBuf,
    agent_id: String,
    run_id: Option<String>,
    history: Vec<ChatMsg>,
    user_ixs: Vec<Option<usize>>,
    project_instructions: String,
    session_id: String,
    mcp: Option<Arc<crate::mcp::McpManager>>,
    trust: crate::config::WorkspaceTrust,
    plugin_tools: crate::plugins::PluginToolset,
    plugin_tool_filter: crate::plugins::PluginToolFilter,
    permissions: PermissionSettings,
    media: tool::MediaCapabilities,
    state: crate::job::SessionToolState,
    reviewer: Arc<dyn ApprovalReviewer>,
    permission_rules: Arc<Mutex<crate::permissions::PermissionRules>>,
    always_allowed: Arc<Mutex<HashSet<(String, String)>>>,
    approval_outcomes: ApprovalOutcomes,
    plan_enabled: bool,
    store: Arc<Mutex<Store>>,
    hooks: crate::hooks::HookSet,
    timing: Option<Arc<TurnTiming>>,
    bot_capabilities: Option<pig_protocol::BotCapabilities>,
    bot_id: Option<String>,
    bot: Option<pig_protocol::BotProfile>,
    global_session: bool,
    control_plane: crate::control_plane::ControlPlaneHandle,
    memory_scope: Option<tool::MemoryToolScope>,
    task_scope: Option<tool::TaskToolScope>,
    routine_scope: Option<tool::RoutineToolScope>,
}

impl SessionGateSnapshot {
    pub(super) async fn exec_tool_gated(
        &self,
        call: &ToolCall,
        tool: Option<&dyn tool::Tool>,
        item_id: &str,
        turn_id: &str,
        tx: &async_channel::Sender<Event>,
        cancel: &CancellationToken,
        tracker: &mut ChangeTracker,
    ) -> GatedToolOutcome {
        // MCP and plugin tool lists are held by the session; subagent gating does not go through this wrapper.
        // Skills go through the extra channel (not in the all() static table, looked up by name as a fallback)
        let mut extra = self.mcp.as_ref().map(|mcp| mcp.tools()).unwrap_or_default();
        let trusted = !self.global_session && self.trust.admits(&self.cwd);
        extra.push(Box::new(tool::SkillTool::new_for_bot(
            &self.cwd,
            &self.plugin_tools.registry(),
            trusted,
            self.bot.clone(),
        )));
        // Root-only stateless tools reach the generic executor through the
        // extra channel (all_root is schema-side only)
        extra.push(Box::new(tool::SendMessageTool));
        extra.push(Box::new(tool::RoutineFinishTool));
        if self.state.env.is_local() && self.state.desktop.config().enabled {
            extra.push(Box::new(tool::DesktopTool));
        }
        if let Some(scope) = self.memory_scope.clone() {
            extra.extend(tool::memory_tools(scope));
        }
        if let Some(scope) = self.task_scope.clone() {
            extra.extend(tool::task_tools(scope));
        }
        if let Some(scope) = self.routine_scope.clone() {
            extra.extend(tool::routine_management_tools(scope));
        }
        if let Some(caps) = self.bot_capabilities {
            let scope = crate::control_plane::ControlPlaneToolScope {
                handle: self.control_plane.clone(),
                caller_session_id: Some(self.session_id.clone()),
                caller_bot_id: self.bot_id.clone(),
            };
            if caps.can_dispatch_sessions() {
                extra.extend(crate::control_plane::session_dispatch_tools_with_scope(
                    scope.clone(),
                ));
            }
            if caps.control_plane {
                extra.extend(crate::control_plane::control_plane_admin_tools_with_scope(
                    scope,
                ));
            }
        }
        extra.extend(self.plugin_tools.tools_filtered(&self.plugin_tool_filter));
        self.plugin_tools.dispatcher().set_event_sender(tx.clone());
        let event_session_id = self.session_id.clone();
        let mut gate = GateCtx {
            cwd: &self.cwd,
            agent_id: &self.agent_id,
            run_id: self.run_id.clone(),
            permissions: self.permissions,
            allow_scope_widening: true,
            media: self.media,
            tracker,
            state: &self.state,
            owns_todo_state: true,
            reviewer: self.reviewer.as_ref(),
            permission_rules: &self.permission_rules,
            always_allowed: &self.always_allowed,
            approval_outcomes: &self.approval_outcomes,
            session_id: &event_session_id,
            plan_enabled: self.plan_enabled,
            store: &self.store,
            extra_tools: &extra,
            hooks: &self.hooks,
            history: &self.history,
            user_ixs: &self.user_ixs,
            project_instructions: (!self.project_instructions.is_empty())
                .then_some(self.project_instructions.as_str()),
            inherited_human_instructions: &[],
            is_subagent: false,
            timing: self.timing.clone(),
            bot_capabilities: self.bot_capabilities,
            global_session: self.global_session,
        };
        exec_tool_gated_ctx(&mut gate, call, tool, item_id, turn_id, tx, cancel).await
    }
}

impl Session {
    pub(super) fn gate_snapshot(&self) -> SessionGateSnapshot {
        SessionGateSnapshot {
            cwd: self.agent.cwd.clone(),
            agent_id: self.agent.id.clone(),
            run_id: self.agent.run_id(),
            history: self.agent.history.clone(),
            user_ixs: self.user_ixs.clone(),
            project_instructions: self.agents_prompt.clone(),
            session_id: self.event_session_id().to_string(),
            mcp: self.mcp.clone(),
            trust: self.trust.clone(),
            plugin_tools: self.plugin_tools.clone(),
            plugin_tool_filter: self.plugin_tool_filter.clone(),
            permissions: self.permissions,
            media: tool::MediaCapabilities::new(
                self.projected_input_image.unwrap_or(false),
                self.projected_input_pdf.unwrap_or(false),
            ),
            state: self.state.clone(),
            reviewer: self.reviewer.clone(),
            permission_rules: self.permission_rules.clone(),
            always_allowed: self.always_allowed.clone(),
            approval_outcomes: self.approval_outcomes.clone(),
            plan_enabled: self.plan_enabled,
            store: self.store.clone(),
            hooks: self.hooks.clone(),
            timing: self
                .turn_timing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            bot_capabilities: self.bot_capabilities(),
            bot_id: self.bot.as_ref().map(|b| b.bot_id.clone()),
            bot: self.bot.clone(),
            global_session: self.global,
            control_plane: self.control_plane.clone(),
            memory_scope: self.memory_tool_scope(),
            task_scope: self.task_tool_scope(),
            routine_scope: self.routine_tool_scope(),
        }
    }

    /// The one trust boundary for both a grant and a revoke: install the
    /// resolved runtime and atomically refresh every project-file surface it
    /// admits.
    ///
    /// - project hooks run (grant) or stay skipped with the banner (revoke);
    /// - project permission `allow` rules are loaded under the new decision
    ///   (denials were always loaded);
    /// - project skills and agent profiles enter or leave the prompt (the
    ///   frozen prompt is invalidated deliberately: a trust change is a
    ///   one-time prefix-cache break);
    /// - the project sandbox layer is installed from the same runtime;
    /// - lazy MCP reconnects on the next step with the new project servers.
    ///
    /// `None` means no configuration is loaded: the trust token and project
    /// overlay are cleared rather than left stale. Callers pass a runtime only
    /// after the trust decision has been saved and reloaded successfully, so a
    /// failed save/reload activates nothing.
    /// Re-resolve every plugin-provided surface after the plugin registry
    /// changed (enable/disable, update, runtime contributions): hooks, skills,
    /// agent profiles, tools and MCP servers. The old MCP manager is dropped,
    /// which kills its stdio children; the prompt is rebuilt on the next turn.
    pub(crate) fn refresh_plugin_surfaces(&mut self) {
        let trust = self.trust.clone();
        let config = self
            .runtime_config()
            .map(|runtime| runtime.config().clone());
        let plugins = self.plugin_tools.registry();
        self.plugin_tools.reload(&trust, config.clone());
        self.hooks = crate::hooks::HookSet::load_with_plugins(
            &self.agent.cwd,
            config.as_ref(),
            &plugins,
            &trust,
        );
        self.skills_prompt = if self.bot.as_ref().is_none_or(|b| b.capabilities.skills) {
            crate::plugins::skills_section_for_bot(
                &self.agent.cwd,
                &plugins,
                !self.global && trust.admits(&self.agent.cwd),
                self.bot.as_ref(),
            )
        } else {
            String::new()
        };
        self.profiles_summary =
            crate::agent::agent_description_list(&crate::agent::load_profiles_with_plugins(
                &self.agent.cwd,
                &self.data_dir,
                &trust,
                &plugins,
            ));
        self.mcp = None;
        self.prompt_text = None;
        self.prompt_memory_enabled = None;
        self.prompt_skills_state = None;
    }

    pub(crate) fn apply_trust(&mut self, runtime: Option<Arc<crate::config::RuntimeConfig>>) {
        let trust = runtime
            .as_ref()
            .map(|runtime| runtime.trust().clone())
            .unwrap_or_else(|| crate::config::WorkspaceTrust::untrusted(&self.agent.cwd));
        let trusted = trust.admits(&self.agent.cwd);
        let project_sandbox = runtime
            .as_ref()
            .map(|runtime| runtime.project_sandbox().clone())
            .unwrap_or_default();
        let config = runtime.as_deref().map(|runtime| runtime.config());
        *self
            .permission_rules
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            super::initialization::load_permissions(&self.agent.cwd, &self.data_dir, &trust);
        self.hooks = crate::hooks::HookSet::load_with_plugins(
            &self.agent.cwd,
            config,
            &self.plugin_tools.registry(),
            &trust,
        );
        self.plugin_tools.reload(&trust, config.cloned());
        self.trust = trust;
        self.skills_prompt = if self.bot.as_ref().is_none_or(|b| b.capabilities.skills) {
            crate::plugins::skills_section_for_bot(
                &self.agent.cwd,
                &self.plugin_tools.registry(),
                !self.global && trusted,
                self.bot.as_ref(),
            )
        } else {
            String::new()
        };
        self.profiles_summary =
            crate::agent::agent_description_list(&crate::agent::load_profiles_with_plugins(
                &self.agent.cwd,
                &self.data_dir,
                &self.trust,
                &self.plugin_tools.registry(),
            ));
        // Force the next turn to rebuild the system prompt with the newly
        // admitted listing; the old prompt is no longer the truth.
        self.prompt_text = None;
        self.prompt_memory_enabled = None;
        self.prompt_skills_state = None;
        self.mcp = None;
        self.install_project_sandbox(project_sandbox);
        if let Some(cfg) = runtime.as_ref().map(|r| r.config()) {
            self.state.lsp.set_config(
                cfg.lsp.clone(),
                !self.global && self.state.env.is_local() && trusted,
            );
        }
        self.runtime = runtime;
    }

    /// Install a runtime without reloading project surfaces when the trust
    /// decision is unchanged (config saves, turn boundaries). A trust change
    /// — including `None`, which clears a stale token and project overlay —
    /// goes through the one [`Self::apply_trust`] boundary instead.
    pub(crate) fn set_runtime(&mut self, runtime: Option<Arc<crate::config::RuntimeConfig>>) {
        if let Some(rt) = runtime.as_ref() {
            self.state
                .browser
                .set_defaults(tool::browser_defaults_from_config(&rt.config().browser));
            self.state
                .desktop
                .set_config(tool::desktop_config_from_protocol(&rt.config().desktop));
            self.state.lsp.set_config(
                rt.config().lsp.clone(),
                !self.global
                    && self.state.env.is_local()
                    && rt.trust().admits(&self.agent.cwd),
            );
        }
        let trusted = runtime
            .as_ref()
            .is_some_and(|runtime| runtime.trust().admits(&self.agent.cwd));
        if trusted != self.trust.admits(&self.agent.cwd) {
            self.apply_trust(runtime);
            return;
        }
        let project_sandbox = runtime
            .as_ref()
            .map(|runtime| runtime.project_sandbox().clone())
            .unwrap_or_default();
        self.install_project_sandbox(project_sandbox);
        if let Some(cfg) = runtime.as_ref().map(|r| r.config()) {
            self.state.lsp.set_config(
                cfg.lsp.clone(),
                !self.global && self.state.env.is_local() && trusted,
            );
        }
        self.runtime = runtime;
    }

    /// Install (or clear) the workspace's own sandbox layer on the session
    /// state. The state is shared with every clone the tool path holds, so the
    /// next command picks the change up. A stored runtime already carries the
    /// parsed layer; only a session without one falls back to reading the
    /// workspace file under the live trust decision.
    pub(crate) fn refresh_project_sandbox(&self) {
        let layer = self
            .runtime
            .as_ref()
            .map(|runtime| runtime.project_sandbox().clone())
            .unwrap_or_else(|| {
                crate::config::project_sandbox_layer(
                    &self.agent.cwd,
                    self.trust.admits(&self.agent.cwd),
                )
            });
        self.install_project_sandbox(layer);
    }

    fn install_project_sandbox(&self, layer: crate::config::ProjectSandboxLayer) {
        *self
            .state
            .sandbox_project
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = layer;
    }

    /// The single workspace-trust entry point for the first-open confirmation:
    /// every project-authored surface this decision would admit, not only hooks.
    /// Returns the canonical workspace and how many items await the decision.
    pub(crate) fn pending_project_trust(&self) -> Option<(String, usize)> {
        if self.global
            || !self.state.env.is_local()
            || crate::bots::is_managed_bot_workspace(&self.data_dir, &self.agent.cwd)
            || self.trust.admits(&self.agent.cwd)
        {
            return None;
        }
        let project_dir = self.agent.cwd.join(".pigcode");
        let mut count = self.hooks.project_count;
        count += pig_utils::skills::discover_root(
            &pig_utils::skills::project_root(&self.agent.cwd),
            pig_utils::skills::SkillSource::Project,
        )
        .len();
        count += pig_utils::skills::discover_read_only_root(
            &pig_utils::skills::project_agents_root(&self.agent.cwd),
            pig_utils::skills::SkillSource::Project,
        )
        .len();
        count += crate::agent::load_profiles_with_trust(
            &self.agent.cwd,
            &self.data_dir,
            &crate::config::WorkspaceTrust::new(&self.agent.cwd, true),
        )
        .iter()
        .filter(|profile| profile.source == crate::agent::AgentSource::Project)
        .count();
        for file in ["mcp.json", "permissions.toml", "config.toml"] {
            if project_dir.join(file).is_file() {
                count += 1;
            }
        }
        let trust_target = self
            .worktree_repo_root
            .as_deref()
            .unwrap_or(&self.agent.cwd);
        Some((trust_target.display().to_string(), count))
    }

    /// Hook run context bound to this session (turn-side hook chains)
    pub(crate) fn hook_run_ctx(
        &self,
        tx: &async_channel::Sender<Event>,
        cancel: &CancellationToken,
    ) -> crate::hooks::HookRunCtx {
        crate::hooks::HookRunCtx {
            session_id: self.agent.id.clone(),
            cwd: self.agent.cwd.clone(),
            tx: tx.clone(),
            cancel: cancel.clone(),
        }
    }
}

/// Approval dialog detail (pub so integration tests can assert it directly).
/// Bash detail = the bare command; the dangerous-command warning is carried by
/// ApprovalRequested.danger_key (the GUI localizes the title line by key), no longer embedded in detail.
/// Write/Edit go through the text pipeline: resolve_checked resolves the path (falls back to join on
/// failure), bytes -> pig_utils text::decode -> LF view for the diff (preview matches the real write-back); Edit
/// goes through compute_edit (replace_all-aware; a tolerant-tier hit is noted). Decoding failure falls
/// back to the old direct-read + replacen logic.
pub fn approval_detail(call: &ToolCall, cwd: &std::path::Path) -> String {
    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    match call.name.as_str() {
        name if crate::tool::is_exec_command(name) => {
            args["command"].as_str().unwrap_or("?").to_string()
        }
        tool::APPLY_PATCH_TOOL => {
            let patch = args["patch"].as_str().unwrap_or("");
            tool::preview_patch(cwd, patch)
        }
        "Write" => {
            let path = args["path"].as_str().unwrap_or("?");
            let content = args["content"].as_str().unwrap_or("");
            let full =
                crate::tool::resolve_checked(cwd, path, false).unwrap_or_else(|_| cwd.join(path));
            // "before" uses the LF view (GBK/UTF-16/CRLF same policy as the real write-back); unreadable counts as empty (new file)
            let old = std::fs::read(&full)
                .ok()
                .and_then(|bytes| pig_utils::text::decode(&bytes).ok())
                .map(|doc| doc.text)
                .unwrap_or_else(|| std::fs::read_to_string(&full).unwrap_or_default());
            // "after" is defensively normalized to LF (same diff policy as Write's execution)
            let new = content.replace("\r\n", "\n");
            diff_preview(path, &old, &new)
        }
        "Edit" => {
            let path = args["path"].as_str().unwrap_or("?");
            let old_string = args["old_string"].as_str().unwrap_or("");
            let new_string = args["new_string"].as_str().unwrap_or("");
            let replace_all = args["replace_all"].as_bool().unwrap_or(false);
            let full =
                crate::tool::resolve_checked(cwd, path, false).unwrap_or_else(|_| cwd.join(path));
            let decoded = std::fs::read(&full)
                .ok()
                .and_then(|bytes| pig_utils::text::decode(&bytes).ok());
            match decoded {
                Some(doc) => {
                    match tool::compute_edit(&doc.text, old_string, new_string, replace_all) {
                        Ok(outcome) => {
                            let mut detail = diff_preview(path, &doc.text, &outcome.after);
                            // Tolerant-tier hit annotation (the note itself is shared on the model side, fixed English)
                            if let Some(note) = outcome.tier_note {
                                detail.push_str(&format!("\n\n({note})"));
                            }
                            if replace_all {
                                detail.push_str(&format!(
                                    "\n\n(replace_all: replaced {} occurrences)",
                                    outcome.replaced
                                ));
                            }
                            detail
                        }
                        // No match: degrade to the naive preview (old policy)
                        Err(_) => diff_preview(
                            path,
                            &doc.text,
                            &doc.text.replacen(old_string, new_string, 1),
                        ),
                    }
                }
                // Decoding failure (binary/unknown encoding): old logic as fallback
                None => {
                    let current = std::fs::read_to_string(&full).unwrap_or_default();
                    let new = current.replacen(old_string, new_string, 1);
                    diff_preview(path, &current, &new)
                }
            }
        }
        _ => serde_json::to_string_pretty(&args).unwrap_or_default(),
    }
}
fn diff_preview(path: &str, old: &str, new: &str) -> String {
    let diff = similar::TextDiff::from_lines(old, new);
    let unified = diff
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string();
    format!("{path}\n\n{unified}")
}
