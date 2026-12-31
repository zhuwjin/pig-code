use super::*;

impl Session {
    pub(crate) async fn select_plugin_tools(
        &mut self,
        config: &ResolvedModel,
        tx: &async_channel::Sender<Event>,
    ) {
        self.plugin_tool_filter = self.plugin_tools.select(config, None, tx).await;
    }

    fn tool_allowed_by_bot(&self, tool_name: &str) -> bool {
        let has_memory_roots = !self.state.memory_rw_roots.is_empty();
        let is_mcp = tool_name.starts_with("mcp__");
        let caps = self.bot_capabilities();
        crate::bots::check_tool_capability(
            tool_name,
            is_mcp,
            caps.as_ref(),
            self.global,
            has_memory_roots,
        )
        .is_ok()
    }

    pub(super) fn memory_tool_scope(&self) -> Option<tool::MemoryToolScope> {
        if !self.memory_enabled {
            return None;
        }
        let bot_id = self.bot_id().map(str::to_string);
        let workspace_cwd = (!self.global && !self.agent.cwd.as_os_str().is_empty())
            .then(|| self.agent.cwd.clone());
        let shared_scope = self.shared_memory_scope.clone();
        if bot_id.is_none() && workspace_cwd.is_none() && shared_scope.is_none() {
            return None;
        }
        Some(tool::MemoryToolScope {
            data_dir: self.data_dir.clone(),
            bot_id,
            workspace_cwd,
            shared_scope,
        })
    }

    pub(super) fn routine_tool_scope(&self) -> Option<tool::RoutineToolScope> {
        let workspace_cwd = (!self.global && !self.agent.cwd.as_os_str().is_empty())
            .then(|| self.agent.cwd.to_string_lossy().to_string());
        let effective_channel_id = self
            .channel_id
            .clone()
            .filter(|id| !id.starts_with("__expert__:"));
        Some(tool::RoutineToolScope {
            data_dir: self.data_dir.clone(),
            channel_id: effective_channel_id,
            bot_id: self.bot_id().map(str::to_string),
            workspace_cwd,
        })
    }

    pub(super) fn task_tool_scope(&self) -> Option<tool::TaskToolScope> {
        let workspace_cwd = (!self.global && !self.agent.cwd.as_os_str().is_empty())
            .then(|| self.agent.cwd.to_string_lossy().to_string());
        let effective_channel_id = self
            .channel_id
            .clone()
            .filter(|id| !id.starts_with("__expert__:"));
        Some(tool::TaskToolScope {
            data_dir: self.data_dir.clone(),
            channel_id: effective_channel_id,
            bot_id: self.bot_id().map(str::to_string),
            session_id: self.event_session_id().to_string(),
            workspace_cwd,
            control_plane: Some(self.control_plane.clone()),
        })
    }

    fn desktop_enabled(&self) -> bool {
        self.state.env.is_local()
            && self
                .runtime
                .as_ref()
                .is_some_and(|rt| rt.config().desktop.enabled)
            && self.tool_allowed_by_bot(tool::DESKTOP_TOOL)
    }

    fn lsp_enabled(&self) -> bool {
        self.state.env.is_local()
            && !self.global
            && self
                .runtime
                .as_ref()
                .is_none_or(|rt| rt.config().lsp.enabled)
            && self.tool_allowed_by_bot(tool::LSP_TOOL)
    }

    pub(crate) fn side_chat_snapshot(&self) -> super::side_question::SideChatSnapshot {
        super::side_question::SideChatSnapshot {
            history: self.agent.history.clone(),
            schemas: self.root_schemas(),
            cwd: self.agent.cwd.clone(),
            global: self.global,
        }
    }

    /// Opt-in model-facing session history tools (`SessionSearch`, `SessionRead`).
    /// Mutually exclusive with Bot `ControlPlane*` session dispatch tools so a
    /// Bot never sees two overlapping sets of session search tools.
    pub(super) fn history_search_scope(&self) -> Option<tool::SessionHistoryToolScope> {
        let enabled = self
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.config().history_search.enabled);
        if !enabled {
            return None;
        }
        if self
            .bot
            .as_ref()
            .is_some_and(|b| b.capabilities.can_dispatch_sessions())
        {
            return None;
        }
        let workspace_cwd = (!self.global && !self.agent.cwd.as_os_str().is_empty())
            .then(|| self.agent.cwd.clone());
        Some(tool::SessionHistoryToolScope {
            store: self.store.clone(),
            data_dir: self.data_dir.clone(),
            session_id: self.event_session_id().to_string(),
            workspace_cwd,
        })
    }

    pub(crate) fn code_mode(&self) -> pig_protocol::CodeMode {
        self.runtime
            .as_ref()
            .map(|rt| rt.config().code_mode)
            .unwrap_or_default()
    }

    /// Collect the tool specs exposed as `tools.<Name>` inside `RunCode`.
    /// Uses the full session plugin tool list (ignoring volatile per-step
    /// `plugin_tool_filter`) so the PTC prompt SDK stays byte-stable across
    /// steps and turns without busting the KV cache.
    pub(crate) fn ptc_tool_specs(&self) -> Vec<crate::ptc::PtcToolSpec> {
        self.ptc_runtime_tools()
            .into_iter()
            .filter(|tool| crate::ptc::is_nested_ptc_tool(tool.name()))
            .map(|tool| crate::ptc::PtcToolSpec::from_tool(tool.as_ref()))
            .collect()
    }

    fn ptc_runtime_tools(&self) -> Vec<Box<dyn tool::Tool>> {
        let mut tools = tool::all_root_with_summary(
            &self.agent.cwd,
            &self.profiles_summary,
            &self.plugin_tools.registry(),
        );
        if self.desktop_enabled() {
            tools.push(Box::new(tool::DesktopTool));
        }
        if let Some(scope) = self.memory_tool_scope() {
            tools.extend(tool::memory_tools(scope));
        }
        if let Some(scope) = self.history_search_scope() {
            tools.extend(tool::session_history_tools(scope));
        }
        if let Some(scope) = self.task_tool_scope() {
            tools.extend(tool::task_tools(scope));
        }
        if let Some(scope) = self.routine_tool_scope() {
            tools.extend(tool::routine_management_tools(scope));
        }
        if let Some(bot) = self.bot.as_ref() {
            let scope = crate::control_plane::ControlPlaneToolScope {
                handle: self.control_plane.clone(),
                caller_session_id: Some(self.event_session_id().to_string()),
                caller_bot_id: Some(bot.bot_id.clone()),
            };
            if bot.capabilities.can_dispatch_sessions() {
                tools.extend(crate::control_plane::session_dispatch_tools_with_scope(
                    scope.clone(),
                ));
            }
            if bot.capabilities.control_plane {
                tools.extend(crate::control_plane::control_plane_admin_tools_with_scope(
                    scope,
                ));
            }
        }
        if self.bot.as_ref().is_none_or(|b| b.capabilities.mcp)
            && let Some(mcp) = &self.mcp
        {
            tools.extend(mcp.tools());
        }
        tools.extend(self.plugin_tools.tools());
        tools.retain(|tool| {
            self.tool_allowed_by_bot(tool.name())
                && (tool.name() != tool::LSP_TOOL || self.lsp_enabled())
        });
        tools
    }

    /// Root session tool set: built-ins + Agent/AgentSwarm + MCP + plugins,
    /// projected through the active Bot's capability boundaries and global-session
    /// workspace isolation.
    /// Subagents narrow built-ins and inherit MCP/plugin tools by the same
    /// read-only rule. Dynamic plugin tools use the current request's selection.
    pub(crate) fn root_tools(&self) -> Vec<Box<dyn tool::Tool>> {
        let mut tools = tool::all_root_with_summary(
            &self.agent.cwd,
            &self.profiles_summary,
            &self.plugin_tools.registry(),
        );
        if self.desktop_enabled() {
            tools.push(Box::new(tool::DesktopTool));
        }
        if let Some(scope) = self.memory_tool_scope() {
            tools.extend(tool::memory_tools(scope));
        }
        if let Some(scope) = self.history_search_scope() {
            tools.extend(tool::session_history_tools(scope));
        }
        if let Some(scope) = self.task_tool_scope() {
            tools.extend(tool::task_tools(scope));
        }
        if let Some(scope) = self.routine_tool_scope() {
            tools.extend(tool::routine_management_tools(scope));
        }
        if let Some(bot) = self.bot.as_ref() {
            let scope = crate::control_plane::ControlPlaneToolScope {
                handle: self.control_plane.clone(),
                caller_session_id: Some(self.event_session_id().to_string()),
                caller_bot_id: Some(bot.bot_id.clone()),
            };
            if bot.capabilities.can_dispatch_sessions() {
                tools.extend(crate::control_plane::session_dispatch_tools_with_scope(
                    scope.clone(),
                ));
            }
            if bot.capabilities.control_plane {
                tools.extend(crate::control_plane::control_plane_admin_tools_with_scope(
                    scope,
                ));
            }
        }
        if self.bot.as_ref().is_none_or(|b| b.capabilities.mcp)
            && let Some(mcp) = &self.mcp
        {
            tools.extend(mcp.tools());
        }
        tools.extend(self.plugin_tools.tools_filtered(&self.plugin_tool_filter));
        tools.retain(|tool| {
            self.tool_allowed_by_bot(tool.name())
                && (tool.name() != tool::LSP_TOOL || self.lsp_enabled())
        });
        tools
    }

    /// Root session tool schema set for sampling and context accounting.
    ///
    /// Built-in tools are exposed directly in `tools[]`. Whenever any runtime
    /// tools (MCP servers or plugins) are available, they are exposed solely
    /// through the fixed `ToolSearch` + `CallTool` proxy pair so `tools[]`
    /// remains byte-identical across turns (zero prefix-cache invalidation).
    pub(crate) fn root_schemas(&self) -> Vec<serde_json::Value> {
        let mut builtins: Vec<Box<dyn tool::Tool>> = tool::all_root_with_summary(
            &self.agent.cwd,
            &self.profiles_summary,
            &self.plugin_tools.registry(),
        );
        if self.desktop_enabled() {
            builtins.push(Box::new(tool::DesktopTool));
        }
        if let Some(scope) = self.memory_tool_scope() {
            builtins.extend(tool::memory_tools(scope));
        }
        if let Some(scope) = self.history_search_scope() {
            builtins.extend(tool::session_history_tools(scope));
        }
        if let Some(scope) = self.task_tool_scope() {
            builtins.extend(tool::task_tools(scope));
        }
        if let Some(scope) = self.routine_tool_scope() {
            builtins.extend(tool::routine_management_tools(scope));
        }
        if let Some(bot) = self.bot.as_ref() {
            let scope = crate::control_plane::ControlPlaneToolScope {
                handle: self.control_plane.clone(),
                caller_session_id: Some(self.event_session_id().to_string()),
                caller_bot_id: Some(bot.bot_id.clone()),
            };
            if bot.capabilities.can_dispatch_sessions() {
                builtins.extend(crate::control_plane::session_dispatch_tools_with_scope(
                    scope.clone(),
                ));
            }
            if bot.capabilities.control_plane {
                builtins.extend(crate::control_plane::control_plane_admin_tools_with_scope(
                    scope,
                ));
            }
        }
        let builtins: Vec<Box<dyn tool::Tool>> = builtins
            .into_iter()
            .filter(|tool| {
                self.tool_allowed_by_bot(tool.name())
                    && (tool.name() != tool::LSP_TOOL || self.lsp_enabled())
            })
            .collect();
        let mut runtime_tools: Vec<Box<dyn tool::Tool>> = Vec::new();
        if self.bot.as_ref().is_none_or(|b| b.capabilities.mcp)
            && let Some(mcp) = &self.mcp
        {
            runtime_tools.extend(mcp.tools());
        }
        runtime_tools.extend(self.plugin_tools.tools_filtered(&self.plugin_tool_filter));
        runtime_tools.retain(|tool| self.tool_allowed_by_bot(tool.name()));

        let entries: Vec<tool::DeferredToolEntry> = runtime_tools
            .iter()
            .map(|t| tool::DeferredToolEntry::from_tool(t.as_ref()))
            .collect();
        let tool_search_schema = {
            let mut deferred = self
                .state
                .deferred_tools
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            deferred.sync_catalog(entries);
            deferred
                .has_runtime_tools()
                .then(|| deferred.tool_search_schema())
        };

        let code_mode = self.code_mode();
        let mut schemas: Vec<serde_json::Value> = Vec::new();
        for builtin in &builtins {
            if code_mode == pig_protocol::CodeMode::CodeOnly
                && crate::ptc::is_nested_ptc_tool(builtin.name())
            {
                continue;
            }
            if builtin.name() == tool::TOOL_SEARCH_TOOL {
                if code_mode != pig_protocol::CodeMode::CodeOnly
                    && let Some(enriched) = &tool_search_schema
                {
                    schemas.push(enriched.clone());
                }
                continue;
            }
            if builtin.name() == tool::CALL_TOOL {
                if code_mode != pig_protocol::CodeMode::CodeOnly && tool_search_schema.is_some() {
                    schemas.push(tool::schema_with_strict(builtin.as_ref()));
                }
                continue;
            }
            schemas.push(tool::schema_with_strict(builtin.as_ref()));
        }
        if code_mode != pig_protocol::CodeMode::Off {
            schemas.push(crate::ptc::run_code_tool_schema());
        }
        schemas
    }
}

/// Argument bundle for settle_cancelled_tool: the currently cancelled call +
/// the remaining unexecuted calls of the same response.
pub(super) struct CancelledTool<'a> {
    pub(super) call: &'a pig_provider::ToolCall,
    /// Tool card summary (persisted with the rollout record)
    pub(super) summary: String,
    pub(super) item_id: &'a str,
    pub(super) turn_id: &'a str,
    /// Calls after the current one in the same response (will not execute;
    /// empty receipts are backfilled to keep tool_use pairing)
    pub(super) rest: &'a [pig_provider::ToolCall],
    /// Internal item ids of `rest`, in the same order (parallel to `rest`).
    pub(super) rest_item_ids: &'a [String],
    /// Agent card metadata (the Agent tool's cancellation path; None for
    /// other tools)
    pub(super) card: Option<crate::rollout::AgentCardRecord>,
    /// Batch agent card metadata (the AgentSwarm tool's cancellation path; an
    /// empty list for other tools)
    pub(super) cards: Vec<crate::rollout::AgentCardRecord>,
}

impl Session {
    /// Reconcile cached PDF costs with the window of the model that will
    /// consume the history. A measured page-tree cost is window-independent
    /// and is left untouched; only the bounded fallback for an unprovable
    /// structure is recomputed from its tag, without reading document bytes.
    pub(super) fn reprice_document_estimates(&mut self, context_window: u64) {
        for document in self
            .agent
            .history
            .iter_mut()
            .flat_map(|message| &mut message.documents)
        {
            if document
                .token_estimate
                .is_some_and(|cost| cost.is_window_fallback())
            {
                document.token_estimate =
                    Some(pig_provider::DocumentTokenEstimate::window_fallback(
                        pig_utils::pdf::unknown_document_token_reserve(context_window),
                        context_window,
                    ));
            }
        }
    }

    pub(super) fn reproject_media(
        &mut self,
        media: tool::MediaCapabilities,
        context_window: u64,
    ) -> Result<(), CoreError> {
        if self.agent.history.is_empty() {
            self.projected_input_image = Some(media.input_image);
            self.projected_input_pdf = Some(media.input_pdf);
            return Ok(());
        }
        let media_dir =
            pig_utils::paths::media_dir(&self.data_dir.join("sessions"), &self.agent.id);
        let records = Rollout::load(
            &self
                .data_dir
                .join("sessions")
                .join(format!("{}.jsonl", self.agent.id)),
        )?;
        let system = self
            .agent
            .history
            .first()
            .and_then(|message| message.content.clone())
            .unwrap_or_default();
        let (history, user_ixs) = crate::rollout::rebuild_history_with_media_root(
            &records,
            system,
            Some(media),
            &media_dir,
            Some(context_window),
        );
        self.agent.history = history;
        self.agent.provider_session.reset();
        self.user_ixs = user_ixs;
        self.io_last_input = Vec::new();
        self.run_state.usage_anchor = None;
        self.projected_input_image = Some(media.input_image);
        self.projected_input_pdf = Some(media.input_pdf);
        Ok(())
    }

    /// Persist images beside the session rollout. A failure removes them from
    /// the live message and appends the same deterministic degradation the
    /// durable record carries, so live and restart projections never diverge.
    pub(super) fn persist_tool_images(
        &self,
        output: &mut String,
        images: &mut Vec<pig_provider::ChatImage>,
    ) -> Vec<crate::rollout::ImageRef> {
        if images.is_empty() {
            return Vec::new();
        }
        let media_dir =
            pig_utils::paths::media_dir(&self.data_dir.join("sessions"), &self.agent.id);
        match crate::rollout::persist_chat_images(&media_dir, images) {
            Ok(refs) if refs.len() == images.len() => refs,
            Ok(_) => {
                tracing::warn!("Failed to persist all tool images; degrading the live message");
                let count = images.len();
                images.clear();
                output.push_str(&format!(
                    "\n\n[{count} image(s) could not be saved and were removed from this tool result]"
                ));
                Vec::new()
            }
            Err(error) => {
                tracing::warn!("Failed to persist tool images: {error}");
                let count = images.len();
                images.clear();
                output.push_str(&format!(
                    "\n\n[{count} image(s) could not be saved and were removed from this tool result]"
                ));
                Vec::new()
            }
        }
    }

    /// Persist documents beside the session rollout. A failure removes them
    /// from the live message and appends the same deterministic degradation a
    /// restart would produce, so the two projections never silently diverge.
    pub(super) fn persist_tool_documents(
        &self,
        output: &mut String,
        documents: &mut Vec<pig_provider::ChatDocument>,
        context_window: u64,
    ) -> Vec<crate::rollout::DocumentRef> {
        if documents.is_empty() {
            return Vec::new();
        }
        let media_dir =
            pig_utils::paths::media_dir(&self.data_dir.join("sessions"), &self.agent.id);
        match crate::rollout::persist_chat_documents(&media_dir, documents, context_window) {
            Ok(refs) if refs.len() == documents.len() => refs,
            Ok(_) => {
                let count = documents.len();
                documents.clear();
                output.push_str(&format!(
                    "\n\n[{count} PDF document(s) could not be saved and were removed from this tool result]"
                ));
                Vec::new()
            }
            Err(error) => {
                tracing::warn!("Failed to persist tool documents: {error}");
                let count = documents.len();
                documents.clear();
                output.push_str(&format!(
                    "\n\n[{count} PDF document(s) could not be saved and were removed from this tool result]"
                ));
                Vec::new()
            }
        }
    }

    /// Recall the last user message: drop it and the whole turn it triggered
    /// from the model context (history truncated at the message's index) and
    /// append the Recall tombstone so resume rebuild/replay reproduces the
    /// exclusion. Usage statistics (TurnStats/StepUsage records, the SQLite
    /// tables) are deliberately untouched, but the in-memory preflight
    /// watermark is re-estimated from the truncated history: the old real
    /// sample measured the recalled request and must not drive the next
    /// preflight into a stale auto-compaction. Rejections (idle/no-message
    /// guards) are the caller's job; this errors only when no recallable user
    /// message exists.
    pub fn recall_last_message(
        &mut self,
        tx: &async_channel::Sender<Event>,
    ) -> Result<(), CoreError> {
        self.recall_messages(1, tx)
    }

    /// Rewind the last `turns` user messages (`turns >= 1`) atomically out of
    /// the model context and UI transcript without touching workspace files.
    pub fn recall_messages(
        &mut self,
        turns: usize,
        tx: &async_channel::Sender<Event>,
    ) -> Result<(), CoreError> {
        if turns == 0 || turns > self.user_ixs.len() {
            return Err(CoreError::NothingToRecall);
        }
        let mut earliest_truncate: Option<usize> = None;
        for _ in 0..turns {
            if let Some(Some(ix)) = self.user_ixs.pop() {
                earliest_truncate = Some(match earliest_truncate {
                    Some(prev) => prev.min(ix),
                    None => ix,
                });
            }
        }
        tracing::info!(
            turns,
            truncate_ix = ?earliest_truncate,
            "rewound conversation messages"
        );
        if let Some(ix) = earliest_truncate {
            self.agent.history.truncate(ix);
            self.agent.provider_session.reset();
            self.io_last_input = Vec::new();
            self.run_state.last_total_tokens = Some(
                crate::session::estimate::estimate_history_tokens(&self.agent.history),
            );
        }
        self.run_state.usage_anchor = None;
        self.reminders = prompt::TurnReminderCursor::default();
        {
            let mut known = self
                .state
                .known_agents_md
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            known.clear();
            for path in prompt::baseline_agents_md_paths(&self.data_dir, &self.agent.cwd) {
                known.insert(path);
            }
        }
        self.notification_reconcile_required = true;
        for _ in 0..turns {
            self.record(&RolloutRecord::Recall);
        }
        self.sync_rollout();
        for _ in 0..turns {
            self.emit(|session_id| Event::MessageRecalled { session_id }, tx);
        }
        self.report_rollout_failure(tx);
        Ok(())
    }

    /// Clear the model's conversation context non-destructively while keeping
    /// visible transcript history and Bot long-term memory intact.
    ///
    /// Persists an append-only `RolloutRecord::ContextReset` so UI replay
    /// restores the divider above subsequent messages while model rebuild
    /// discards everything before the last reset.
    pub fn clear_context(&mut self, tx: &async_channel::Sender<Event>) {
        self.agent.history.clear();
        self.agent.provider_session.reset();
        self.user_ixs.clear();
        self.io_last_input = Vec::new();
        self.run_state.usage_anchor = None;
        self.run_state.last_total_tokens = Some(0);

        // Refresh frozen prompt surfaces (including latest Bot/workspace MEMORY.md)
        // since the prefix cache is intentionally starting fresh anyway.
        self.prompt_text = None;
        self.prompt_memory_enabled = None;
        self.prompt_skills_state = None;
        self.recorded_prompt = None;
        self.date_frozen = prompt::today();
        if self.memory_enabled {
            let workspace_cwd = (!self.global && !self.agent.cwd.as_os_str().is_empty())
                .then_some(self.agent.cwd.as_path());
            self.memory_prompt = crate::memory::layered_memory_section_raw(
                &self.data_dir,
                self.bot_id(),
                workspace_cwd,
                self.shared_memory_scope.as_deref(),
            );
        }
        self.reminders = prompt::TurnReminderCursor::default();
        {
            let mut known = self
                .state
                .known_agents_md
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            known.clear();
            for path in prompt::baseline_agents_md_paths(&self.data_dir, &self.agent.cwd) {
                known.insert(path);
            }
        }
        self.notification_reconcile_required = true;
        self.record(&RolloutRecord::ContextReset);
        self.sync_rollout();
        self.emit(|session_id| Event::ContextCleared { session_id }, tx);
        let breakdown =
            crate::session::estimate::context_breakdown(&self.agent.history, &self.root_schemas());
        self.emit(
            |session_id| Event::ContextBreakdownChanged {
                session_id,
                breakdown,
            },
            tx,
        );
        self.report_rollout_failure(tx);
    }

    /// Unified wrap-up for mid-tool cancellation (user hits stop): the
    /// current call gets a "Stopped" receipt — history (tool_use/tool_result
    /// pairing, so a dangling pair does not get rejected by the API on the
    /// next request), rollout (replay after restart rebuilds the card instead
    /// of it vanishing), ToolCallEnd (settles the live card); calls later in
    /// the same response will not execute, and receive receipts too so
    /// pairing stays complete.
    pub(super) fn stopped_tool_result(call_id: &str) -> ChatMsg {
        ChatMsg::stopped_tool_result(call_id, "Stopped".to_string())
    }

    pub(super) fn settle_cancelled_tool(
        &mut self,
        cancelled: CancelledTool<'_>,
        tx: &async_channel::Sender<Event>,
    ) {
        let rest = cancelled.rest;
        self.agent
            .history
            .push(Self::stopped_tool_result(&cancelled.call.id));
        self.record(&RolloutRecord::ToolCall {
            execution_id: cancelled.item_id.to_string(),
            tool: cancelled.call.name.clone(),
            summary: cancelled.summary,
            arguments: cancelled.call.arguments.clone(),
            output: "Stopped".to_string(),
            is_error: true,
            stopped: true,
            edit: None,
            agent_card: cancelled.card,
            agent_cards: cancelled.cards,
            images: vec![],
            documents: vec![],
            delivered_notification_ids: vec![],
            recovery: None,
        });
        let item_id = cancelled.item_id.to_string();
        self.emit(
            |session_id| Event::ToolCallEnd {
                session_id,
                item_id,
                output: "Stopped".to_string(),
                is_error: true,
                stopped: true,
                edit: None,
                image_nums: vec![],
            },
            tx,
        );
        for (rest_ix, call) in rest.iter().enumerate() {
            let summary = tool::summarize(call);
            let detail = serde_json::from_str::<serde_json::Value>(&call.arguments)
                .map(|value| serde_json::to_string_pretty(&value).unwrap_or_default())
                .unwrap_or_else(|_| call.arguments.clone());
            self.agent.history.push(Self::stopped_tool_result(&call.id));
            self.record(&RolloutRecord::ToolCall {
                execution_id: cancelled
                    .rest_item_ids
                    .get(rest_ix)
                    .expect("every cancelled call owns an execution id")
                    .clone(),
                tool: call.name.clone(),
                summary: summary.clone(),
                arguments: call.arguments.clone(),
                output: "Stopped".to_string(),
                is_error: true,
                stopped: true,
                edit: None,
                agent_card: None,
                agent_cards: vec![],
                images: vec![],
                documents: vec![],
                delivered_notification_ids: vec![],
                recovery: None,
            });
            let item_id = cancelled
                .rest_item_ids
                .get(rest_ix)
                .cloned()
                .unwrap_or_else(|| format!("{}-tool-{}", cancelled.turn_id, call.id));
            self.emit(
                |session_id| Event::ToolCallBegin {
                    session_id,
                    item_id: item_id.clone(),
                    tool: call.name.clone(),
                    input_summary: summary,
                    detail,
                },
                tx,
            );
            self.emit(
                |session_id| Event::ToolCallEnd {
                    session_id,
                    item_id,
                    output: "Stopped".to_string(),
                    is_error: true,
                    stopped: true,
                    edit: None,
                    image_nums: vec![],
                },
                tx,
            );
        }
    }

    /// Turn wrap-up: produce "changes this turn" (persisted to rollout +
    /// pushed to the UI message-stream panel); nothing is emitted if there
    /// are no changes.
    pub(super) fn flush_turn_changes(&mut self, tx: &async_channel::Sender<Event>) {
        let changes = self
            .tracker
            .take_turn_changes_with_fs(self.state.env.fs.as_ref(), &self.agent.cwd);
        if changes.is_empty() {
            return;
        }
        let files: Vec<pig_protocol::EditDiff> = changes.into_iter().map(Into::into).collect();
        self.record(&RolloutRecord::TurnChanges {
            files: files.clone(),
        });
        self.emit(
            |session_id| Event::TurnFileChanges { session_id, files },
            tx,
        );
    }

    pub fn set_permissions(&mut self, permissions: PermissionSettings) {
        self.permissions = permissions;
        self.reviewer = match permissions.reviewer {
            pig_protocol::ApprovalsReviewer::User => {
                Arc::new(UserApprovalReviewer::new(self.pending.clone()))
            }
            pig_protocol::ApprovalsReviewer::Policy => {
                let user = Arc::new(UserApprovalReviewer::new(self.pending.clone()));
                Arc::new(FallbackApprovalReviewer::new(
                    Arc::new(PolicyApprovalReviewer::workspace_policy()),
                    user,
                    std::time::Duration::from_secs(30),
                ))
            }
            pig_protocol::ApprovalsReviewer::Agent => {
                let user = Arc::new(UserApprovalReviewer::new(self.pending.clone()));
                let runtime = self.runtime.clone();
                let selection = self.model_override.clone();
                let resolver = Arc::new(move || {
                    if let Some(rt) = runtime.as_deref() {
                        let sec = &rt.config().security;
                        if let (Some(pid), Some(mid)) = (
                            sec.guardian_provider_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                            sec.guardian_model_id.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                        ) {
                            let guardian_sel = super::ModelSelection {
                                provider_id: pid.to_string(),
                                model_id: mid.to_string(),
                                reasoning_level: None,
                            };
                            if let Ok(resolved) = resolve_runtime_model(Some(rt), Some(&guardian_sel), None) {
                                return Some(resolved);
                            }
                        }
                    }
                    resolve_runtime_model(runtime.as_deref(), selection.as_ref(), None).ok()
                });
                Arc::new(FallbackApprovalReviewer::new(
                    Arc::new(AgentApprovalReviewer::new(resolver).with_store(self.store.clone())),
                    user,
                    std::time::Duration::from_secs(30),
                ))
            }
        };
    }

    /// Canonical permission state (sandbox / approval policy / reviewer).
    pub fn permissions(&self) -> PermissionSettings {
        self.permissions
    }

    pub fn set_plan_mode(&mut self, enabled: bool) {
        self.plan_enabled = enabled;
    }

    pub fn set_model(&mut self, selection: ModelSelection) {
        self.model_override = Some(selection);
    }

    /// The session's single resolved runtime view. `None` = config not loaded
    /// (inheritance-only child resolution and no explicit provider resolution).
    pub(crate) fn runtime_config(&self) -> Option<&crate::config::RuntimeConfig> {
        self.runtime.as_deref()
    }

    /// Shared handle to the same stored runtime for child/swarm resolution,
    /// which must hold it across later mutable borrows of the session.
    pub(crate) fn runtime_config_cloned(&self) -> Option<Arc<crate::config::RuntimeConfig>> {
        self.runtime.clone()
    }

    /// Effective config snapshot for non-model consumers (memory, hooks,
    /// model-io retention). Always derived from the stored runtime, never a
    /// second copy.
    pub(crate) fn config_snapshot(&self) -> Option<&AppConfig> {
        self.runtime.as_deref().map(|runtime| runtime.config())
    }
}
