use super::*;
use std::time::Instant;

/// Title seed from the first message: the first non-empty line, trimmed,
/// capped at 30 chars. Multi-line/tabbed content must not leak `\n`/`\t` into
/// the stored title — the sidebar measures titles with gpui's `shape_line`,
/// which debug_assert-panics on embedded newlines (2026-10-08 crash:
/// expanding a workspace whose session title carried the first message's raw
/// newlines killed the app).
fn seed_title(content: &str) -> String {
    content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(30)
        .collect()
}

impl Session {
    /// Lazy MCP connection (once per session): reads `.pigcode/mcp.json` +
    /// `data_dir/mcp.json` under the workspace-trust decision (project servers
    /// are repository content); with no config we get an empty manager at
    /// negligible cost; a single server failure does not affect the others.
    /// A normal step and a manual compaction share this snapshot so both price
    /// and send the same tool schemas.
    pub(crate) async fn ensure_mcp_connected(&mut self, tx: &async_channel::Sender<Event>) {
        if self.bot.as_ref().is_some_and(|b| !b.capabilities.mcp) {
            return;
        }
        if self.mcp.is_none() {
            let elicitation = crate::mcp::build_session_elicitation_handler(
                self.event_session_id().to_string(),
                self.pending_questions.clone(),
                tx.clone(),
                self.turn_timing.clone(),
            );
            let allowed_servers = self.bot.as_ref().and_then(|b| {
                (b.mcp_mode == pig_protocol::BotMcpMode::Selected)
                    .then_some(b.allowed_mcp_servers.as_slice())
            });
            self.mcp = Some(Arc::new(
                crate::mcp::McpManager::connect_filtered_with_trust_and_elicitation(
                    &self.agent.cwd,
                    &self.data_dir,
                    &self.trust,
                    &self.plugin_tools.registry(),
                    Some(elicitation),
                    allowed_servers,
                )
                .await,
            ));
        }
    }

    /// Drop the cached MCP manager so the next step lazily reconnects (e.g.,
    /// after OAuth login or token clearing).
    pub(crate) fn reset_mcp(&mut self) {
        self.mcp = None;
    }

    /// Steer boundary: move every steer-lane item of the pending list into
    /// the conversation as a real user message (rollout record + UserMessage
    /// event — the timeline, resume replay, and the next model request all
    /// see it; steer injections skip UserPromptSubmit hooks). Returns the
    /// number of injected messages. Safe to call at any step boundary; the
    /// manager may concurrently push more items (the lock arbitrates)
    fn drain_steer(
        &mut self,
        pending: &PendingMailbox,
        tx: &async_channel::Sender<Event>,
    ) -> usize {
        // One item per boundary (ZCode semantics): each steer deserves its
        // own model round of reaction, and the earliest steer wins even when
        // queue-lane items sit ahead of it in the shared list
        let drained: Vec<PendingMessage> = {
            let mut list = pending.lock().expect("pending lock");
            let Some(pos) = list.iter().position(|m| m.steer) else {
                return 0;
            };
            vec![list.remove(pos).expect("position checked")]
        };
        for message in drained {
            let history_text =
                pointer_file_references(&self.agent.cwd, &message.text, &message.files);
            // The steered message is admitted now: its send time is this instant
            // (the queue arrival is not recorded, the same as an immediate send)
            let sent_at_ms = crate::model_io::now_ms();
            self.record(&RolloutRecord::User {
                text: message.text.clone(),
                files: message.files.clone(),
                skills: message.skills.clone(),
                images: vec![],
                sent_at_ms,
                sent_text: Some(history_text.clone()),
                sent_images: vec![],
                model_text: None,
                sent_input_image: None,
            });
            self.agent.history.push(ChatMsg::user(history_text.clone()));
            self.user_ixs.push(Some(self.agent.history.len() - 1));
            self.emit(
                |session_id| Event::UserMessage {
                    session_id,
                    text: history_text,
                    files: message.files.clone(),
                    skills: message.skills.clone(),
                    image_nums: vec![],
                    sent_at_ms,
                },
                tx,
            );
        }
        // Authoritative snapshot of the remaining steer lane
        let items = pending
            .lock()
            .expect("pending lock")
            .iter()
            .filter(|m| m.steer)
            .map(|m| pig_protocol::QueueItem {
                id: m.id.clone(),
                text: m.text.clone(),
                permissions: m.permissions,
                skills: m.skills.clone(),
                images: m.images.clone(),
            })
            .collect();
        self.emit(|session_id| Event::SteerChanged { session_id, items }, tx);
        super::persist_pending(&self.store, &self.agent.id, pending);
        1
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_turn(
        &mut self,
        content: String,
        files: Vec<String>,
        skills: Vec<String>,
        images: Vec<pig_protocol::PendingImage>,
        config: &ResolvedModel,
        tx: &async_channel::Sender<Event>,
        control: pig_provider::CallControl,
        pending: PendingMailbox,
        steer_signal: Option<tokio::sync::watch::Sender<u64>>,
        notifications: super::runner::entry::NotificationMailbox,
        notification_only: bool,
    ) -> TurnOutcome {
        let timing = Arc::new(TurnTiming::default());
        *self
            .turn_timing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(timing.clone());
        self.state
            .set_domain_approver(Some(Arc::new(reviewer::SessionDomainApprover::new(
                self.event_session_id().to_string(),
                self.pending.clone(),
                tx.clone(),
            ))));
        self.run_state.timing = timing;
        let started = Instant::now();
        self.run_state.turn_started = Some(started);
        self.steer_signal = steer_signal;
        if !matches!(
            self.agent.run.as_ref().map(|run| run.status),
            Some(AgentRunStatus::Running)
        ) {
            self.begin_root_run(if notification_only {
                pig_protocol::TurnKind::Notification
            } else {
                pig_protocol::TurnKind::Regular
            });
        }
        let cancel = control.cancel_token();
        if let Some(error) = self.durable_history_failure() {
            self.emit(
                |session_id| Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: true,
                },
                tx,
            );
            return self.root_result(crate::session::AgentRunStatus::Failed);
        }
        self.register_run_cancel(cancel);
        // ---- SessionStart hooks (once per Session instance, at the first
        // turn; the turn's cancel token covers the run). Nothing to block at
        // session start — a block decision is logged; contexts stash for the
        // message below ----
        if !self.session_start_hook_ran {
            self.session_start_hook_ran = true;
            if self.hooks.is_active() {
                let payload = crate::hooks::HookPayload::session_start(
                    &self.agent.id,
                    &self.agent.cwd,
                    self.permissions,
                    self.session_start_source,
                )
                .with_transcript(&self.agent.history);
                let run = self.hook_run_ctx(tx, cancel);
                let _hook_timer = self.run_state.timing.guard(TimingKind::Hook);
                let effects = crate::hooks::run_event(
                    &self.hooks,
                    crate::hooks::HookEvent::SessionStart,
                    payload,
                    &run,
                )
                .await;
                if effects.blocked.is_some() {
                    tracing::warn!(
                        "SessionStart hook reported a block; nothing to block at session start, continuing"
                    );
                }
                self.hook_context_stash.extend(effects.additional_contexts);
            }
        }
        // ---- UserPromptSubmit hooks (every real user message; notification
        // turns are exempt). A block stops the turn before it starts: the
        // message is never delivered ----
        if self.hooks.is_active() && !notification_only {
            let payload = crate::hooks::HookPayload::user_prompt(
                &self.agent.id,
                &self.agent.cwd,
                self.permissions,
                &content,
            )
            .with_transcript(&self.agent.history);
            let run = self.hook_run_ctx(tx, cancel);
            let _hook_timer = self.run_state.timing.guard(TimingKind::Hook);
            let effects = crate::hooks::run_event(
                &self.hooks,
                crate::hooks::HookEvent::UserPromptSubmit,
                payload,
                &run,
            )
            .await;
            if let Some(reason) = effects.blocked {
                self.emit(
                    |session_id| Event::Error {
                        session_id: Some(session_id),
                        error: CoreError::HookBlocked { detail: reason },
                        fatal: true,
                    },
                    tx,
                );
                // The turn never started: nothing failed, the queue may drain
                return self.root_result(crate::session::AgentRunStatus::Completed);
            }
            self.hook_context_stash.extend(effects.additional_contexts);
        }
        self.run_state.turn_counter += 1;
        // Each turn starts with an empty repeat streak (Kimi's toolDedupe
        // clears its records when a turn ends).
        self.repeat.reset();
        // Unique across restarts (wall-clock nanos + counter): StepUsage and
        // TurnStats carry it so SQLite usage insertion is idempotent and crash
        // recovery reuses the same identity.
        self.run_state.usage_turn_id = Some(format!(
            "t{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0),
            self.run_state.turn_counter
        ));
        self.run_state.input = 0;
        self.run_state.cache_read = 0;
        self.run_state.output = 0;
        self.run_state.api_ms = 0;
        self.run_state.ttft_ms = 0;
        self.run_state.ttft_steps = 0;
        self.run_state.api_steps = 0;
        self.run_state.tool_ms = 0;
        self.run_state.active = true;
        self.run_state.rate_started_at = None;
        self.run_state.rate_characters = 0;
        self.run_state.overflow_recovered = false;
        // A model switch invalidates the request-shape baseline; compact,
        // media reprojection and recall clear it at their own sites.
        if self
            .run_state
            .usage_anchor
            .as_ref()
            .is_some_and(|anchor| anchor.model_key != model_key(config))
        {
            self.run_state.usage_anchor = None;
        }
        let turn_id = format!("turn-{}", self.run_state.turn_counter);
        let run = self.run_envelope();
        self.emit(
            |session_id| Event::TurnStarted {
                session_id,
                turn_id: turn_id.clone(),
                run,
            },
            tx,
        );

        // A model switch can keep the same media capabilities while changing
        // the context window. Reprice only the window-derived PDF fallbacks so
        // the preflight, request and composition use the new window; measured
        // page-tree costs are never rescanned.
        self.reprice_document_estimates(config.context_window);
        let media = tool::MediaCapabilities::new(config.input_image, config.input_pdf);
        if (self.projected_input_image != Some(media.input_image)
            || self.projected_input_pdf != Some(media.input_pdf))
            && let Err(error) = self.reproject_media(media, config.context_window)
        {
            self.emit(
                |session_id| Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: true,
                },
                tx,
            );
            return self.root_result(crate::session::AgentRunStatus::Failed);
        }
        let skills_enabled = self.bot.as_ref().is_none_or(|b| b.capabilities.skills);
        let code_mode = self.code_mode();
        let ptc_specs = if code_mode != pig_protocol::CodeMode::Off {
            self.ptc_tool_specs()
        } else {
            Vec::new()
        };
        let skills_state = {
            let mut state = if skills_enabled {
                let mut state = skills_state_with_trust(
                    &self.data_dir,
                    !self.global && self.trust.admits(&self.agent.cwd),
                );
                if let Some(bot) = self.bot.as_ref() {
                    let bot_skills_sig: Vec<String> =
                        pig_utils::skills::discover_bot_root(&self.data_dir, &bot.bot_id)
                            .into_iter()
                            .map(|s| format!("{}:{}", s.name, s.description))
                            .collect();
                    state.push_str(&format!(
                        "\nbot={}:{:?}:{:?}:{:?}",
                        bot.bot_id, bot.skill_mode, bot.allowed_skills, bot_skills_sig
                    ));
                }
                state
            } else {
                "disabled".to_string()
            };
            if code_mode != pig_protocol::CodeMode::Off {
                let ptc_names: Vec<&str> = ptc_specs.iter().map(|s| s.name.as_str()).collect();
                state.push_str(&format!("\nptc={code_mode:?}:{}", ptc_names.join(",")));
            }
            state
        };
        let memory_enabled = self.memory_enabled;
        let prompt_text = match (
            &self.prompt_text,
            self.prompt_memory_enabled,
            &self.prompt_skills_state,
        ) {
            (Some(text), Some(memory), Some(state))
                if memory == memory_enabled && state == &skills_state =>
            {
                text.clone()
            }
            _ => {
                if self.prompt_skills_state.as_deref() != Some(&skills_state) {
                    self.skills_prompt = if skills_enabled {
                        crate::plugins::skills_section_for_bot(
                            &self.agent.cwd,
                            &self.plugin_tools.registry(),
                            !self.global && self.trust.admits(&self.agent.cwd),
                            self.bot.as_ref(),
                        )
                    } else {
                        String::new()
                    };
                }
                let bot_persona = self.bot_persona_prompt();
                let mut text = prompt::system_prompt_with_bot(
                    &self.agent.cwd,
                    true,
                    if self.global {
                        None
                    } else {
                        self.git_snapshot.as_deref()
                    },
                    &self.date_frozen,
                    &self.agents_prompt,
                    &self.memory_prompt,
                    &self.skills_prompt,
                    bot_persona.as_deref(),
                    self.global,
                );
                let ptc_section = crate::ptc::build_ptc_prompt_section(code_mode, &ptc_specs);
                if !ptc_section.is_empty() {
                    text.push_str(&ptc_section);
                }
                self.prompt_text = Some(text.clone());
                self.prompt_memory_enabled = Some(memory_enabled);
                self.prompt_skills_state = Some(skills_state);
                text
            }
        };
        let system = ChatMsg::system(prompt_text.clone());
        let system_changed = self
            .agent
            .history
            .first()
            .is_some_and(|message| message.content.as_deref() != Some(prompt_text.as_str()));
        if self.agent.history.is_empty() {
            self.agent.history.push(system);
        } else if self.agent.history[0].role == "system" {
            self.agent.history[0] = system;
        }
        if system_changed {
            // The old usage baseline described the previous rendered system
            // prompt; do not project it onto the new one.
            self.run_state.usage_anchor = None;
        }
        // Turn-boundary reminder (exec mode/plan toggle on first turn or on
        // switch, date rollover, AGENTS.md/memory changes): prepended to the
        // user message — injecting at the tail does not break the
        // system+history prefix cache, nor can it land between a
        // tool_use/tool_result pair; the actual user text and reminder state are
        // persisted below so resume does not have to reconstruct them.
        let fresh_agents = if self.global {
            String::new()
        } else {
            prompt::agents_md(&self.data_dir, &self.agent.cwd)
        };
        // The memory fresh copy is computed whenever memory was enabled at
        // session start (the frozen flag, not the frozen section — the
        // /remember-mid-session case needs the reminder exactly when the
        // frozen section is still empty). A session that started with memory
        // off never computes one: no injection, even after a stray
        // /remember wrote the file
        let fresh_memory = if self.memory_enabled {
            let bot_id = self.bot_id();
            let workspace_cwd = (!self.global).then_some(self.agent.cwd.as_path());
            crate::memory::layered_memory_section_raw(
                &self.data_dir,
                bot_id,
                workspace_cwd,
                self.shared_memory_scope.as_deref(),
            )
        } else {
            String::new()
        };
        let reminder = if notification_only {
            None
        } else {
            prompt::turn_reminder(
                self.permissions,
                self.plan_enabled,
                &self.agent.id,
                &self.agent.cwd,
                &self.state,
                &mut self.permissions_reminded,
                &self.date_frozen,
                &mut self.date_reminded,
                &self.agents_prompt,
                &fresh_agents,
                &mut self.agents_reminded,
                &self.memory_prompt,
                &fresh_memory,
                &mut self.memory_reminded,
            )
        };
        // @-referenced files are injected as pointers (same trade-off as
        // kimi-code): only the path (+ optional line range) is given; the model
        // reads the content on demand with Read — always fresh, a constant one
        // line, no prefix-cache damage
        if !notification_only {
            let mut user_text = pointer_file_references(&self.agent.cwd, &content, &files);
            if self.memory_enabled
                && let Some(bot_id) = self.bot_id()
                && let Some(recall) = crate::memory::recall_bot_topics(
                    &self.data_dir,
                    bot_id,
                    &content,
                    &prompt::today(),
                )
            {
                user_text = format!("{recall}\n\n{user_text}");
            }
            if let Some(reminder) = reminder {
                user_text = format!("{reminder}\n\n{user_text}");
            }
            let first_message = self.agent.history.len() == 1;
            let title_material =
                turn_title_material(&content, &skills, &files, images.len());
            if first_message {
                // First message: seed the title (first 30 chars as fallback); if
                // already generated or manually renamed, do not overwrite it.
                let title = seed_title(&title_material);
                let id = self.agent.id.clone();
                let mut seeded = false;
                self.store
                    .lock()
                    .expect("store lock")
                    .update_session(&id, |meta| {
                        if meta.title_source == pig_protocol::TitleSource::Seed && !title.is_empty()
                        {
                            meta.title = title.clone();
                            seeded = true;
                        }
                        meta.updated_at = now_secs();
                    });
                if seeded {
                    self.emit(
                        |session_id| Event::SessionTitleChanged {
                            session_id,
                            title: title.clone(),
                        },
                        tx,
                    );
                }
            }
            // Rollout stores the original text only (files go in a separate field;
            // the "referenced files" suffix is gone — the UI renders inline chips
            // from files, and on resume the model side converts them to pointer
            // lines via rebuild_history)
            // Pasted images (ZCode-style pipeline): compress → persist into the
            // session media dir → rollout records an ImageRef (no base64 stored) +
            // history gets a ChatImage; images that fail to compress are skipped
            // with a note in the text. File names continue the directory sequence
            // (next_media_index): naming by per-message index would be overwritten
            // by later turns
            let mut image_refs: Vec<crate::rollout::ImageRef> = Vec::new();
            let mut chat_images: Vec<pig_provider::ChatImage> = Vec::new();
            if !images.is_empty() {
                let media_dir =
                    pig_utils::paths::media_dir(&self.data_dir.join("sessions"), &self.agent.id);
                let mut next = crate::rollout::next_media_index(&media_dir);
                for (ix, pending) in images.iter().enumerate() {
                    match crate::tool::compress_image_for_model(&pending.bytes, &pending.mime) {
                        Ok(comp) => {
                            let ext = if comp.media_type == "image/png" {
                                "png"
                            } else {
                                "jpg"
                            };
                            let file = media_dir.join(format!("{next}.{ext}"));
                            if let Err(error) = std::fs::create_dir_all(&media_dir)
                                .and_then(|()| std::fs::write(&file, &comp.bytes))
                            {
                                user_text.push_str(&format!(
                                    "\n[Image {} failed to save: {error}]",
                                    ix + 1
                                ));
                                continue;
                            }
                            // Compression note (kimi-code caption idea): if scaling/
                            // re-encoding changed the image, tell the model in the
                            // text; the original is persisted for ReadMediaFile
                            // region close-ups
                            if let Some(note) =
                                compression_note(ix + 1, pending, &comp, &media_dir, next)
                            {
                                user_text.push_str(&note);
                            }
                            next += 1;
                            image_refs.push(crate::rollout::ImageRef {
                                path: file,
                                media_type: comp.media_type.clone(),
                                width: comp.width,
                                height: comp.height,
                                label: Some(format!("Image {}", ix + 1)),
                            });
                            chat_images.push(pig_provider::ChatImage {
                                media_type: comp.media_type,
                                data_base64: crate::tool::base64_encode(&comp.bytes),
                                label: Some(format!("Image {}", ix + 1)),
                            });
                        }
                        Err(error) => {
                            user_text.push_str(&format!(
                                "\n[Image {} failed to compress: {error}]",
                                ix + 1
                            ));
                        }
                    }
                }
            }
            // Capability projection: model without image input → keep out of
            // ChatMsg.images and inform via a text placeholder (with the media path)
            let model_text = user_text.clone();
            let media_paths: Vec<std::path::PathBuf> =
                image_refs.iter().map(|r| r.path.clone()).collect();
            project_images(
                &mut user_text,
                &mut chat_images,
                &media_paths,
                config.input_image,
            );
            let mut user_msg = ChatMsg::user(std::mem::take(&mut user_text));
            user_msg.images = chat_images;
            let sent_text = user_msg.content.clone();
            let sent_images = if user_msg.images.is_empty() {
                Vec::new()
            } else {
                image_refs.clone()
            };
            // The event and the clean rollout fields carry display text; sent_* preserves the model-facing form.
            let nums = crate::rollout::image_nums(&image_refs);
            // The turn's first user message was accepted just before this point;
            // the stamp follows the record so a reload prints the same time
            let sent_at_ms = crate::model_io::now_ms();
            self.record(&RolloutRecord::User {
                text: content.clone(),
                files: files.clone(),
                skills: skills.clone(),
                images: image_refs,
                sent_at_ms,
                sent_text,
                sent_images,
                model_text: Some(model_text),
                sent_input_image: Some(config.input_image),
            });
            if let Some(error) = self.durable_history_failure() {
                self.emit(
                    |session_id| Event::Error {
                        session_id: Some(session_id),
                        error,
                        fatal: true,
                    },
                    tx,
                );
                return self.root_result(crate::session::AgentRunStatus::Failed);
            }
            self.agent.history.push(user_msg);
            self.user_ixs.push(Some(self.agent.history.len() - 1));
            if !self.is_subagent() && !self.title_tasks.is_in_flight(&self.agent.id) {
                let needs_title = self
                    .store
                    .lock()
                    .expect("store lock")
                    .get_session(&self.agent.id)
                    .is_some_and(|m| m.title_source == pig_protocol::TitleSource::Seed);
                if needs_title {
                    let input = if first_message {
                        TitleInput::SinglePrompt(title_material.clone())
                    } else {
                        let mut turns = self
                            .rollout
                            .as_ref()
                            .map(|r| collect_rollout_title_turns(r.path(), MAX_TITLE_TURNS))
                            .unwrap_or_default();
                        if turns.is_empty() && !title_material.is_empty() {
                            turns.push(TitleTurn {
                                user: title_material.clone(),
                                assistant: None,
                            });
                        }
                        TitleInput::Conversation(turns)
                    };
                    spawn_title_generation(
                        &self.store,
                        &self.title_tasks,
                        &self.agent.id,
                        input,
                        config,
                        false,
                        tx,
                    );
                }
            }
            self.emit(
                |session_id| Event::UserMessage {
                    session_id,
                    text: content.clone(),
                    files: files.clone(),
                    skills: skills.clone(),
                    image_nums: nums,
                    sent_at_ms,
                },
                tx,
            );
        }
        self.record_prompt_snapshot(&prompt_text);
        // Stashed hook contexts (SessionStart/UserPromptSubmit) enter history
        // right after the user message as model-visible HookContext records
        // (resume rebuilds them); the UI timeline shows nothing extra
        for context in std::mem::take(&mut self.hook_context_stash) {
            self.record(&RolloutRecord::HookContext {
                text: context.clone(),
            });
            self.agent.history.push(ChatMsg::user(context));
        }
        // The user message, prompt snapshot and hook contexts must be durable
        // (real sync, not flush) before any model request sees them.
        self.sync_rollout();
        if let Some(error) = self.durable_history_failure() {
            self.emit(
                |session_id| Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: true,
                },
                tx,
            );
            return self.root_result(crate::session::AgentRunStatus::Failed);
        }
        self.report_rollout_failure(tx);

        let mut step = 0usize;
        // Stop-hook continuations this turn (cap 3, ZCode semantics: the 4th
        // hook still runs but no longer continues)
        let mut stop_continuations = 0usize;
        // Anthropic pause_turn continuations this turn (cap 3).
        let mut pause_continuations = 0usize;
        // The next step follows a paused step and must compact without
        // dropping the paused assistant/server replay.
        let mut pause_continuation = false;
        // Index of the paused assistant message. A steer drained at the next
        // boundary starts a later segment; preserve-latest must retain this
        // segment (and therefore the server replay) plus that steer, never the
        // steer alone.
        let mut pause_pin: Option<usize> = None;
        loop {
            self.run_state.turns = step + 1;
            // ---- Steer boundary: inject everything the pending list
            // collected during the previous step. The previous step's tool
            // results are all settled here, so a user message can never land
            // between a tool_use and its tool_result ----
            self.drain_steer(&pending, tx);
            self.drain_ready_notifications(&notifications, tx);
            step += 1;
            match self
                .run_step(
                    turn_id.clone(),
                    step,
                    config,
                    pause_continuation,
                    pause_pin,
                    tx,
                    &control,
                )
                .await
            {
                StepOutcome::TextOnly { finish_reason } => {
                    // The paused step has now been answered; a later steer or
                    // Stop-hook continuation is a new request, not a pause
                    // continuation.
                    pause_continuation = false;
                    pause_pin = None;
                    // Incomplete responses end at a safe boundary rather than
                    // triggering automatic continuation through steer or Stop hooks.
                    let steered = self.drain_steer(&pending, tx) > 0;
                    let notified = self.drain_ready_notifications(&notifications, tx) > 0;
                    if finish_reason.is_none() && (steered || notified) {
                        continue;
                    }
                    if finish_reason.is_none() && self.hooks.is_active() {
                        let last_assistant = self
                            .agent
                            .history
                            .iter()
                            .rev()
                            .find(|msg| msg.role == "assistant" && msg.content.is_some())
                            .and_then(|msg| msg.content.clone())
                            .unwrap_or_default();
                        let payload = crate::hooks::HookPayload::stop(
                            &self.agent.id,
                            &self.agent.cwd,
                            self.permissions,
                            &last_assistant,
                            stop_continuations > 0,
                        )
                        .with_transcript(&self.agent.history);
                        let run = self.hook_run_ctx(tx, cancel);
                        let _hook_timer = self.run_state.timing.guard(TimingKind::Hook);
                        let effects = crate::hooks::run_event(
                            &self.hooks,
                            crate::hooks::HookEvent::Stop,
                            payload,
                            &run,
                        )
                        .await;
                        let contexts = effects.additional_contexts;
                        if effects.stop_signal && !contexts.is_empty() && stop_continuations < 3 {
                            stop_continuations += 1;
                            for context in contexts {
                                self.record(&RolloutRecord::HookContext {
                                    text: context.clone(),
                                });
                                self.agent.history.push(ChatMsg::user(context));
                            }
                            continue;
                        }
                    }
                    let duration_ms = started.elapsed().as_millis() as u64;
                    let stats = self.flush_turn_stats(duration_ms, finish_reason);
                    // The turn's changes panel is emitted before the turn-end
                    // event (durable data before boundary events)
                    self.flush_turn_changes(tx);
                    self.sync_rollout();
                    self.report_rollout_failure(tx);
                    let run = self.run_envelope();
                    let mut outcome = self.root_result(crate::session::AgentRunStatus::Completed);
                    outcome.completion = Some(crate::session::outcome::TurnCompletion {
                        duration_ms,
                        run,
                        stats,
                        finish_reason,
                    });
                    self.touch_index();
                    return outcome;
                }
                StepOutcome::Paused => {
                    if pause_continuations >= MAX_PAUSE_CONTINUATIONS {
                        tracing::warn!(
                            limit = MAX_PAUSE_CONTINUATIONS,
                            "pause_turn continuation limit reached; failing the turn"
                        );
                        let error = pause_limit_error();
                        self.emit(
                            |session_id| Event::Error {
                                session_id: Some(session_id),
                                error,
                                fatal: true,
                            },
                            tx,
                        );
                        let duration_ms = started.elapsed().as_millis() as u64;
                        let _ = self.flush_turn_stats(duration_ms, None);
                        self.flush_turn_changes(tx);
                        self.sync_rollout();
                        self.report_rollout_failure(tx);
                        return self.root_result(crate::session::AgentRunStatus::Failed);
                    }
                    pause_continuations += 1;
                    pause_continuation = true;
                    // Pin the paused user segment: its last message is the
                    // paused assistant, or its completed local tool round
                    // when the pause also requested tools. Compaction retains
                    // the whole containing segment (server replay included).
                    pause_pin = Some(self.agent.history.len().saturating_sub(1));
                    continue;
                }
                // A steer preempted the in-flight request. The paused step it
                // may have been answering is still unanswered, so the pause
                // state stays as it was: the loop injects the steer above and
                // the next step is the same continuation, now with it.
                StepOutcome::Preempted => continue,
                StepOutcome::ToolsExecuted => {
                    pause_continuation = false;
                    pause_pin = None;
                    continue;
                }
                StepOutcome::Ended { aborted } => {
                    // Interrupt/failure wrap-up: the completed steps' usage
                    // still counts toward the statistics (the rollout
                    // TurnStats doubles as the crash-recovery marker). The UI
                    // keeps its interrupted state (TurnAborted was already
                    // emitted), so the returned footer stats are dropped here
                    let duration_ms = started.elapsed().as_millis() as u64;
                    let _ = self.flush_turn_stats(duration_ms, None);
                    // Changes already made this turn still produce a panel
                    self.flush_turn_changes(tx);
                    self.sync_rollout();
                    self.report_rollout_failure(tx);
                    return if aborted {
                        self.root_result(crate::session::AgentRunStatus::Cancelled)
                    } else {
                        self.root_result(crate::session::AgentRunStatus::Failed)
                    };
                }
            }
        }
    }

    /// Mint a unique internal tool execution id. The provider's call id is kept
    /// for diagnostics, but the run id and monotonic sequence make the id unique
    /// even when the provider repeats a call id or the process restarts.
    /// Approval/request ids derive from this value, so duplicates cannot alias.
    pub(super) fn next_tool_item_id(&mut self, turn_id: &str, call_id: &str) -> String {
        self.tool_item_seq += 1;
        let run_id = self.agent.run_id().unwrap_or_else(|| turn_id.to_string());
        format!("{run_id}-tool-{}-{call_id}", self.tool_item_seq)
    }

    /// Claim one item id per call in execution order. Streaming input cards
    /// are matched back to their call by provider id in provider-index order
    /// (FIFO, so duplicate ids keep their own preview); calls without a
    /// preview get a fresh id. Claimed previews are removed from `live` so the
    /// discard pass only sees broken/never-final calls.
    pub(super) fn claim_tool_item_ids(
        &mut self,
        turn_id: &str,
        calls: &[ToolCall],
        live: &mut std::collections::HashMap<usize, (String, String)>,
    ) -> Vec<String> {
        let mut available: Vec<(usize, String, String)> = live
            .iter()
            .map(|(index, (id, item_id))| (*index, id.clone(), item_id.clone()))
            .collect();
        available.sort_by_key(|(index, _, _)| *index);
        let mut by_id: std::collections::HashMap<&str, VecDeque<usize>> =
            std::collections::HashMap::new();
        for (slot, (_, id, _)) in available.iter().enumerate() {
            by_id.entry(id.as_str()).or_default().push_back(slot);
        }
        let mut claimed = vec![false; available.len()];
        let mut item_ids = Vec::with_capacity(calls.len());
        for call in calls {
            let slot = by_id
                .get_mut(call.id.as_str())
                .and_then(VecDeque::pop_front);
            match slot {
                Some(slot) => {
                    claimed[slot] = true;
                    item_ids.push(available[slot].2.clone());
                }
                None => item_ids.push(self.next_tool_item_id(turn_id, &call.id)),
            }
        }
        for (slot, (index, _, _)) in available.iter().enumerate() {
            if claimed[slot] {
                live.remove(index);
            }
        }
        item_ids
    }

    /// Adds one entered step's model time and first-token wait to the turn
    /// totals. Called exactly once per step on every exit that opened a request
    /// cycle — success, failure and cancellation alike, so an interrupted step
    /// still shows up in the turn's model time, TTFT and speed.
    pub(super) fn charge_step_time(
        &mut self,
        started: Instant,
        first_token: Option<Instant>,
        ended: Option<Instant>,
    ) {
        let ended = ended.unwrap_or_else(Instant::now).max(started);
        let elapsed_ms = ended.duration_since(started).as_millis() as u64;
        self.run_state
            .timing
            .record(TimingKind::Api, started, ended);
        self.run_state.api_ms += elapsed_ms;
        self.run_state.ttft_ms += first_token
            .map(|at| at.duration_since(started).as_millis() as u64)
            .unwrap_or(0)
            .min(elapsed_ms);
        if first_token.is_some() {
            self.run_state.ttft_steps += 1;
        }
    }

    /// Run one model step. The provider request/stream is the shared
    /// `engine::stream_attempt`; this method owns the root policy around it
    /// (MCP/plugins, preflight compaction, rollout/events, tool execution).
    #[allow(clippy::too_many_arguments)]
    async fn run_step(
        &mut self,
        turn_id: String,
        step: usize,
        config: &ResolvedModel,
        preserve_latest: bool,
        pause_pin: Option<usize>,
        tx: &async_channel::Sender<Event>,
        control: &pig_provider::CallControl,
    ) -> StepOutcome {
        let mut runtime = super::engine::StepRuntime::root(
            turn_id,
            config.clone(),
            control.clone(),
            preserve_latest,
            pause_pin,
            // Subscribed per step: only a steer admitted after this point can
            // preempt this request.
            self.steer_signal.as_ref().map(|signal| signal.subscribe()),
        );
        match super::engine::run_step(self, &mut runtime, step, tx, control.cancel_token()).await {
            super::engine::StepOutcome::Continue => StepOutcome::ToolsExecuted,
            super::engine::StepOutcome::TextOnly { finish_reason } => {
                StepOutcome::TextOnly { finish_reason }
            }
            super::engine::StepOutcome::Paused => StepOutcome::Paused,
            super::engine::StepOutcome::Preempted => StepOutcome::Preempted,
            super::engine::StepOutcome::Cancelled => StepOutcome::Ended { aborted: true },
            super::engine::StepOutcome::Failed => StepOutcome::Ended { aborted: false },
        }
    }

    /// Execute one step's root tool calls. Kept on Session (not on the host
    /// struct) because it reads session policy: permissions, hooks, plan mode,
    /// approvals, turn changes and the parallel mask.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn execute_root_tools(
        &mut self,
        tool_calls: &[ToolCall],
        item_ids: &[String],
        turn_id: &str,
        paused: bool,
        media: tool::MediaCapabilities,
        config: &ResolvedModel,
        tx: &async_channel::Sender<Event>,
        cancel: &CancellationToken,
    ) -> engine::StepOutcome {
        debug_assert_eq!(
            item_ids.len(),
            tool_calls.len(),
            "every final call owns one internal item id"
        );
        let tools = self.root_tools();
        // Path-aware concurrency scheduling (modeled on Kimi Code ToolAccesses):
        // consecutive calls that are approval-free, hook-free, and operate on
        // non-overlapping filesystem paths (including disjoint Write/Edit/
        // ApplyPatch and Read/Grep/Glob) execute concurrently in waves; any
        // conflicting path or exclusive tool creates a wave barrier.
        let parallel_ranges: HashMap<usize, usize> = {
            let rules = self
                .permission_rules
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let plans: Vec<scheduler::ToolAccessPlan> = tool_calls
                .iter()
                .map(|call| {
                    scheduler::classify_tool_access(
                        call,
                        &tools,
                        self.permissions,
                        self.plan_enabled,
                        media,
                        &rules,
                        &self.state,
                        &self.agent.cwd,
                        &self.hooks,
                    )
                })
                .collect();
            scheduler::plan_execution_waves(&plans)
                .into_iter()
                .filter_map(|wave| match wave {
                    scheduler::ExecutionWave::Parallel(range) => Some((range.start, range.end)),
                    scheduler::ExecutionWave::Serial(_) => None,
                })
                .collect()
        };
        let mut next_ix = 0usize;
        for (call_ix, call) in tool_calls.iter().enumerate() {
            if call_ix < next_ix {
                continue; // already executed with an earlier parallel group
            }
            if let Some(&group_end) = parallel_ranges.get(&call_ix) {
                next_ix = group_end;
                if let Err(error) =
                    self.persist_root_tool_starts(tool_calls, item_ids, call_ix, group_end)
                {
                    self.emit(
                        |session_id| Event::Error {
                            session_id: Some(session_id),
                            error,
                            fatal: true,
                        },
                        tx,
                    );
                    return engine::StepOutcome::Failed;
                }
                // Cancellation wrap-up (receipts + TurnAborted) happens inside
                // the group; false means the turn ends
                if !self
                    .run_parallel_group(
                        &tool_calls,
                        &item_ids,
                        call_ix,
                        group_end,
                        turn_id,
                        config.context_window,
                        tx,
                        cancel,
                    )
                    .await
                {
                    return engine::StepOutcome::Cancelled;
                }
                continue;
            }
            // Repeat breaker: this call counts in model order (a different
            // call resets the streak); only a gated result carries the reminder.
            // A wave counts its own members, and a lone parallel-safe call is a
            // one-member wave, so this must stay below the wave branch.
            let repeat_streak = self.repeat.observe(call);
            let item_id = item_ids[call_ix].clone();
            if let Err(error) =
                self.persist_root_tool_starts(tool_calls, item_ids, call_ix, call_ix + 1)
            {
                self.emit(
                    |session_id| Event::Error {
                        session_id: Some(session_id),
                        error,
                        fatal: true,
                    },
                    tx,
                );
                return engine::StepOutcome::Failed;
            }
            let summary = tool::summarize(call);
            // ExitPlanMode's begin is emitted inside the interception block
            // (detail rewritten with the effective plan — when the argument is
            // omitted, core reads the plan file; the UI plan card and replay
            // restore share one data source)
            if call.name != "ExitPlanMode" {
                let detail = serde_json::from_str::<serde_json::Value>(&call.arguments)
                    .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default())
                    .unwrap_or_else(|_| call.arguments.clone());
                self.emit(
                    |session_id| Event::ToolCallBegin {
                        session_id,
                        item_id: item_id.clone(),
                        tool: call.name.clone(),
                        input_summary: summary.clone(),
                        detail,
                    },
                    tx,
                );
            }

            let tool_ref = tools.iter().find(|t| t.name() == call.name.as_str());
            let read_only = if call.name == tool::CALL_TOOL {
                match tool::unwrap_call_tool(call) {
                    Some(Ok((target_name, _))) => tools
                        .iter()
                        .find(|t| t.name() == target_name.as_str())
                        .is_some_and(|t| t.read_only()),
                    _ => false,
                }
            } else {
                tool_ref.is_some_and(|t| t.read_only())
            };

            // ExitPlanMode: intercepted before the plan-mode hard rejection (it
            // is the only way out of plan mode; force a popup for user
            // confirmation; reuses the ApprovalRequested channel so the UI
            // needs no new component). kimi semantics: the plan argument is
            // optional — when omitted, core reads the plan file
            if call.name == "ExitPlanMode" {
                let args: serde_json::Value =
                    serde_json::from_str(&call.arguments).unwrap_or_default();
                let mut plan = args["plan"].as_str().unwrap_or("").to_string();
                if plan.trim().is_empty() {
                    plan = read_plan_file(&self.agent.cwd, &self.agent.id).unwrap_or_default();
                }
                // begin is rewritten with the effective plan (replay restores
                // the same full text via the rollout arguments)
                let enriched_args = serde_json::json!({ "plan": plan }).to_string();
                let detail = serde_json::to_string_pretty(
                    &serde_json::from_str::<serde_json::Value>(&enriched_args).unwrap_or_default(),
                )
                .unwrap_or_default();
                self.emit(
                    |session_id| Event::ToolCallBegin {
                        session_id,
                        item_id: item_id.clone(),
                        tool: call.name.clone(),
                        input_summary: summary.clone(),
                        detail,
                    },
                    tx,
                );
                let (note, is_error);
                if !self.plan_enabled {
                    note = "Only available in plan mode.".to_string();
                    is_error = true;
                } else if plan.trim().is_empty() {
                    // Same as kimi exitPlanModeTool: when the plan file is empty
                    // or missing, no approval popup — guide the model to write
                    // the plan file first
                    note = format!(
                        "The plan file is empty or missing: write the plan to `.pigcode/plans/plan-{}.md` with Write first, then call ExitPlanMode.",
                        self.agent.id
                    );
                    is_error = true;
                } else {
                    let request_id = format!("{}-{turn_id}-exitplan-{item_id}", self.agent.id);
                    // Plan confirmation is a one-shot per-request popup; it is
                    // never coalesced with another approval.
                    // kimi semantics: persist the plan before requesting
                    // approval (rewriting the same content on approval is
                    // idempotent; after rejection the file stays, and the next
                    // ExitPlanMode overwrites it once revised)
                    write_plan_file(&self.agent.cwd, &self.agent.id, &plan);
                    // The full plan goes into the popup (the kimi plan approval
                    // panel has its own title; detail = the plain plan full
                    // text — truncation would hide the full text from the user
                    // before approval)
                    let review = self.reviewer.review(
                        ApprovalRequest {
                            session_id: self.agent.id.clone(),
                            agent_id: self.agent.id.clone(),
                            run_id: self.agent.run_id(),
                            turn_id: Some(turn_id.to_string()),
                            call_id: call.id.clone(),
                            request_id,
                            cwd: self.agent.cwd.clone(),
                            permissions: self.permissions,
                            tool: call.name.clone(),
                            action: serde_json::from_str(&call.arguments).unwrap_or_else(|_| {
                                serde_json::Value::String(call.arguments.clone())
                            }),
                            detail: plan.to_string(),
                            danger_key: None,
                            requested_write_roots: Vec::new(),
                            available_decisions: vec![
                                ApprovalDecision::Allow,
                                ApprovalDecision::Reject,
                            ],
                            timing: Some(self.run_state.timing.clone()),
                            review_context: None,
                        },
                        tx.clone(),
                    );
                    let ApprovalReply { decision, feedback, .. } = tokio::select! {
                            result = review => match result {
                                Ok(reply) => reply,
                                Err(error) => ApprovalReply {
                                    decision: ApprovalDecision::Reject,
                                    feedback: Some(format!("Approval review failed: {}", error.detail)),
                                    source: ApprovalSource::Automated,
                                },
                            },
                            _ = cancel.cancelled() => {
                                self.settle_cancelled_tool(
                                    CancelledTool {
                                        call,
                                        summary,
                                        item_id: &item_id,
                                        turn_id: turn_id,
                                        rest: &tool_calls[call_ix + 1..],
                                        rest_item_ids: &item_ids[call_ix + 1..],
                                        card: None,
                                        cards: vec![],
                                    },
                                    tx,
                                );
                                self.emit_turn_aborted(tx);
                    return engine::StepOutcome::Cancelled;
                            }
                        };
                    if decision == ApprovalDecision::Abort {
                        self.settle_cancelled_tool(
                            CancelledTool {
                                call,
                                summary,
                                item_id: &item_id,
                                turn_id,
                                rest: &tool_calls[call_ix + 1..],
                                rest_item_ids: &item_ids[call_ix + 1..],
                                card: None,
                                cards: vec![],
                            },
                            tx,
                        );
                        self.emit_turn_aborted(tx);
                        return engine::StepOutcome::Cancelled;
                    }
                    match decision {
                        ApprovalDecision::Abort => unreachable!("abort returned above"),
                        ApprovalDecision::Allow
                        | ApprovalDecision::ApprovedForProject
                        | ApprovalDecision::ApprovedForSession => {
                            // Approved = turn off the plan toggle + persist the
                            // plan (already written before the popup; idempotent
                            // overwrite here). Exiting only flips the plan
                            // toggle — the exec mode is an independent dimension
                            // and stays as-is
                            write_plan_file(&self.agent.cwd, &self.agent.id, &plan);
                            self.plan_enabled = false;
                            let session_id = self.agent.id.clone();
                            self.store.lock().expect("store lock").update_session(
                                &session_id,
                                |m| {
                                    m.plan_enabled = false;
                                },
                            );
                            self.emit(
                                |session_id| Event::PlanModeChanged {
                                    session_id,
                                    enabled: false,
                                    deferred: false,
                                },
                                tx,
                            );
                            note = "Plan approved; plan mode is now off. Start executing the plan."
                                .to_string();
                            is_error = false;
                        }
                        ApprovalDecision::DeferToUser => {
                            note = "Approval review deferred to a user, but no user fallback returned a decision.".to_string();
                            is_error = true;
                        }
                        ApprovalDecision::Reject => {
                            // kimi Revise: a rejection may carry feedback the
                            // model uses to revise and resubmit
                            note = match feedback.filter(|f| !f.trim().is_empty()) {
                                Some(f) => format!(
                                    "The user declined to exit plan mode. Feedback: {}\nRevise the plan accordingly and resubmit.",
                                    f.trim()
                                ),
                                None => {
                                    "The user declined to exit plan mode. Continue refining the plan or answer open questions.".to_string()
                                }
                            };
                            is_error = true;
                        }
                    }
                }
                self.agent
                    .history
                    .push(ChatMsg::tool_result(&call.id, note.clone()).with_error(is_error));
                self.record(&RolloutRecord::ToolCall {
                    execution_id: item_id.clone(),
                    tool: call.name.clone(),
                    summary,
                    // Persist the effective plan (file content when the
                    // argument is omitted): replay restores the plan card's full
                    // text from it
                    arguments: enriched_args,
                    output: note.clone(),
                    is_error,
                    stopped: false,
                    edit: None,
                    agent_card: None,
                    agent_cards: vec![],
                    images: vec![],
                    documents: vec![],
                    delivered_notification_ids: vec![],
                    recovery: None,
                });
                self.emit(
                    |session_id| Event::ToolCallEnd {
                        session_id,
                        item_id,
                        output: note,
                        is_error,
                        stopped: false,
                        edit: None,
                        image_nums: vec![],
                    },
                    tx,
                );
                continue;
            }

            // EnterPlanMode: entering plan mode is self-tightening (read-only),
            // so switch directly without a popup. The plan toggle is orthogonal
            // to the exec mode — only plan_enabled flips; the permission tier
            // stays.
            if call.name == "EnterPlanMode" {
                let (note, is_error) = if self.plan_enabled {
                    (
                        "Already in plan mode; continue researching and write the plan."
                            .to_string(),
                        false,
                    )
                } else {
                    self.plan_enabled = true;
                    let session_id = self.agent.id.clone();
                    self.store
                        .lock()
                        .expect("store lock")
                        .update_session(&session_id, |m| {
                            m.plan_enabled = true;
                        });
                    self.emit(
                        |session_id| Event::PlanModeChanged {
                            session_id,
                            enabled: true,
                            deferred: false,
                        },
                        tx,
                    );
                    (
                        format!(
                            "Plan mode is on. Research with read-only tools from here; when the plan is ready, write it with Write to the plan file `.pigcode/plans/plan-{}.md` (the only writable path), then call ExitPlanMode to ask the user to confirm execution.",
                            self.agent.id
                        ),
                        false,
                    )
                };
                self.agent
                    .history
                    .push(ChatMsg::tool_result(&call.id, note.clone()).with_error(is_error));
                self.record(&RolloutRecord::ToolCall {
                    execution_id: item_id.clone(),
                    tool: call.name.clone(),
                    summary,
                    arguments: call.arguments.clone(),
                    output: note.clone(),
                    is_error,
                    stopped: false,
                    edit: None,
                    agent_card: None,
                    agent_cards: vec![],
                    images: vec![],
                    documents: vec![],
                    delivered_notification_ids: vec![],
                    recovery: None,
                });
                self.emit(
                    |session_id| Event::ToolCallEnd {
                        session_id,
                        item_id,
                        output: note,
                        is_error,
                        stopped: false,
                        edit: None,
                        image_nums: vec![],
                    },
                    tx,
                );
                continue;
            }

            // Agent: delegate a subagent (synchronous, foreground).
            // Intercepted before the ReadMediaFile gate and the plan hard
            // rejection — the plan rejection message comes from inside
            // run_subagent (more fitting than the generic hard rejection).
            // Child tool calls emit no top-level ToolCallBegin/End: the parent
            // timeline has only one Agent card; live progress goes through
            // SubagentProgress, approvals still pop up (the subagent's writes
            // pass the approval gate themselves).
            if call.name == "Agent" {
                let outcome = {
                    let _tool_phase = self.run_state.timing.guard(TimingKind::ToolPhase);
                    self.run_subagent(call, turn_id, &item_id, config, tx, cancel)
                        .await
                };
                match outcome {
                    SubagentOutcome::Finished {
                        note,
                        is_error,
                        card,
                        cards,
                    } => {
                        self.agent.history.push(
                            ChatMsg::tool_result(&call.id, note.clone()).with_error(is_error),
                        );
                        self.record(&RolloutRecord::ToolCall {
                            execution_id: item_id.clone(),
                            tool: call.name.clone(),
                            summary,
                            arguments: call.arguments.clone(),
                            output: note.clone(),
                            is_error,
                            stopped: false,
                            edit: None,
                            // Agent card metadata is persisted with the record:
                            // replay rebuilds the agent card from it
                            agent_card: card,
                            agent_cards: cards,
                            images: vec![],
                            documents: vec![],
                            delivered_notification_ids: vec![],
                            recovery: None,
                        });
                        self.emit(
                            |session_id| Event::ToolCallEnd {
                                session_id,
                                item_id,
                                output: note,
                                is_error,
                                stopped: false,
                                edit: None,
                                image_nums: vec![],
                            },
                            tx,
                        );
                        continue;
                    }
                    SubagentOutcome::Cancelled { card, cards } => {
                        self.settle_cancelled_tool(
                            CancelledTool {
                                call,
                                summary,
                                item_id: &item_id,
                                turn_id: turn_id,
                                rest: &tool_calls[call_ix + 1..],
                                rest_item_ids: &item_ids[call_ix + 1..],
                                card,
                                cards,
                            },
                            tx,
                        );
                        self.emit_turn_aborted(tx);
                        return engine::StepOutcome::Cancelled;
                    }
                }
            }

            // AgentSwarm: batch parallel subagents. By default it blocks in the
            // foreground until all finish; with run_in_background it dispatches
            // each to the background and returns receipts immediately
            // (terminal facts reach the parent through SessionNotificationBatch).
            // Intercepted at the same point as Agent — the plan rejection
            // message comes from inside run_swarm; each subagent's writes still
            // pass the approval gate.
            if call.name == "AgentSwarm" {
                let outcome = {
                    let _tool_phase = self.run_state.timing.guard(TimingKind::ToolPhase);
                    self.run_swarm(call, &item_id, config, tx, cancel).await
                };
                match outcome {
                    SubagentOutcome::Finished {
                        note,
                        is_error,
                        card,
                        cards,
                    } => {
                        self.agent.history.push(
                            ChatMsg::tool_result(&call.id, note.clone()).with_error(is_error),
                        );
                        self.record(&RolloutRecord::ToolCall {
                            execution_id: item_id.clone(),
                            tool: call.name.clone(),
                            summary,
                            arguments: call.arguments.clone(),
                            output: note.clone(),
                            is_error,
                            stopped: false,
                            edit: None,
                            agent_card: card,
                            agent_cards: cards,
                            images: vec![],
                            documents: vec![],
                            delivered_notification_ids: vec![],
                            recovery: None,
                        });
                        self.emit(
                            |session_id| Event::ToolCallEnd {
                                session_id,
                                item_id,
                                output: note,
                                is_error,
                                stopped: false,
                                edit: None,
                                image_nums: vec![],
                            },
                            tx,
                        );
                        continue;
                    }
                    SubagentOutcome::Cancelled { card, cards } => {
                        self.settle_cancelled_tool(
                            CancelledTool {
                                call,
                                summary,
                                item_id: &item_id,
                                turn_id: turn_id,
                                rest: &tool_calls[call_ix + 1..],
                                rest_item_ids: &item_ids[call_ix + 1..],
                                card,
                                cards,
                            },
                            tx,
                        );
                        self.emit_turn_aborted(tx);
                        return engine::StepOutcome::Cancelled;
                    }
                }
            }

            // ReadMediaFile capability gate: when the current model supports
            // neither image nor PDF input, guide toward switching models (no
            // execution, no approval popup; always visible in schemas, and
            // calling it triggers the guidance). A one-sided capability is
            // projected per file after execution.
            if call.name == "ReadMediaFile" && !media.any() {
                let note =
                    "The current model supports neither image nor PDF input; switch the model or enable the media-input capability in Settings.".to_string();
                self.agent
                    .history
                    .push(ChatMsg::tool_result(&call.id, note.clone()).with_error(true));
                self.record(&RolloutRecord::ToolCall {
                    execution_id: item_id.clone(),
                    tool: call.name.clone(),
                    summary,
                    arguments: call.arguments.clone(),
                    output: note.clone(),
                    is_error: true,
                    stopped: false,
                    edit: None,
                    agent_card: None,
                    agent_cards: vec![],
                    images: vec![],
                    documents: vec![],
                    delivered_notification_ids: vec![],
                    recovery: None,
                });
                self.emit(
                    |session_id| Event::ToolCallEnd {
                        session_id,
                        item_id,
                        output: note,
                        is_error: true,
                        stopped: false,
                        edit: None,
                        image_nums: vec![],
                    },
                    tx,
                );
                continue;
            }

            // Programmatic Tool Calling (RunCode): executes a JS program in an
            // isolated QuickJS sandbox; every nested `tools.<Name>(args)` call
            // routes through the session's permission gate under a read-write
            // barrier (parallel reads, strictly serial writes) and enforces
            // Plan mode per nested call.
            if call.name == crate::ptc::RUN_CODE_TOOL {
                let code_mode = self.code_mode();
                let (note, is_error, was_cancelled) = if code_mode == pig_protocol::CodeMode::Off {
                    (
                        "RunCode is disabled because Code Mode is set to Off.".to_string(),
                        true,
                        false,
                    )
                } else {
                    let args: serde_json::Value =
                        serde_json::from_str(&call.arguments).unwrap_or_default();
                    let code = args["code"].as_str().unwrap_or_default().to_string();
                    let timeout_ms = args["timeout_ms"].as_u64();
                    if code.trim().is_empty() {
                        (
                            "Invalid RunCode arguments: `code` must be a non-empty JavaScript string."
                                .to_string(),
                            true,
                            false,
                        )
                    } else {
                        let available_tools = self.ptc_tool_specs();
                        self.plugin_tools.dispatcher().set_event_sender(tx.clone());
                        let gate = self.gate_snapshot();
                        let shared_tracker = self.tracker.foreground_child();
                        let root_tools = Arc::new(self.root_tools());
                        let plan_enabled = self.plan_enabled;
                        let cwd = self.agent.cwd.clone();
                        let session_agent_id = self.agent.id.clone();
                        let parent_call_id = call.id.clone();
                        let parent_item_id = item_id.clone();
                        let turn_id_owned = turn_id.to_string();
                        let event_tx = tx.clone();
                        let cancel_token = cancel.clone();
                        let sub_seq = Arc::new(std::sync::atomic::AtomicUsize::new(0));

                        let dispatcher: crate::ptc::NestedToolDispatcher =
                            Arc::new(move |tool_name, args_json| {
                                let gate = gate.clone();
                                let mut tracker = shared_tracker.foreground_child();
                                let root_tools = root_tools.clone();
                                let cwd = cwd.clone();
                                let session_agent_id = session_agent_id.clone();
                                let parent_call_id = parent_call_id.clone();
                                let parent_item_id = parent_item_id.clone();
                                let turn_id_owned = turn_id_owned.clone();
                                let event_tx = event_tx.clone();
                                let cancel_token = cancel_token.clone();
                                let seq = sub_seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                                    + 1;
                                Box::pin(async move {
                                    let Some(tool_ref) =
                                        root_tools.iter().find(|t| t.name() == tool_name)
                                    else {
                                        return crate::ptc::NestedToolOutcome {
                                            output: format!("Unknown nested tool `{tool_name}`."),
                                            is_error: true,
                                            cancelled: false,
                                        };
                                    };
                                    let nested_call = ToolCall {
                                        id: format!("{parent_call_id}:ptc:{seq}"),
                                        name: tool_name.clone(),
                                        arguments: args_json.clone(),
                                    };
                                    if plan_enabled
                                        && !tool_ref.read_only()
                                        && !tool::is_plan_file_write(&cwd, &args_json)
                                        && !tool::is_desktop_readonly_call(&nested_call)
                                    {
                                        return crate::ptc::NestedToolOutcome {
                                            output: format!(
                                                "Plan mode: modifying tool `{tool_name}` is disabled (only `.pigcode/plans/plan-{session_agent_id}.md` may be written)."
                                            ),
                                            is_error: true,
                                            cancelled: false,
                                        };
                                    }
                                    let nested_item_id = format!("{parent_item_id}:ptc:{seq}");
                                    let gated = gate
                                        .exec_tool_gated(
                                            &nested_call,
                                            Some(tool_ref.as_ref()),
                                            &nested_item_id,
                                            &turn_id_owned,
                                            &event_tx,
                                            &cancel_token,
                                            &mut tracker,
                                        )
                                        .await;
                                    match gated {
                                        GatedToolOutcome::Executed {
                                            output, is_error, ..
                                        } => crate::ptc::NestedToolOutcome {
                                            output,
                                            is_error,
                                            cancelled: false,
                                        },
                                        GatedToolOutcome::Rejected { note } => {
                                            crate::ptc::NestedToolOutcome {
                                                output: note,
                                                is_error: true,
                                                cancelled: false,
                                            }
                                        }
                                        GatedToolOutcome::Cancelled => {
                                            crate::ptc::NestedToolOutcome {
                                                output: "Cancelled".to_string(),
                                                is_error: true,
                                                cancelled: true,
                                            }
                                        }
                                    }
                                })
                            });

                        let limits = crate::ptc::PtcLimits::default().with_timeout_ms(timeout_ms);
                        let tool_started = Instant::now();
                        let outcome = {
                            let _tool_phase = self.run_state.timing.guard(TimingKind::ToolPhase);
                            crate::ptc::run_code_program(
                                code,
                                available_tools,
                                limits,
                                cancel.clone(),
                                dispatcher,
                            )
                            .await
                        };
                        self.run_state.tool_ms += tool_started.elapsed().as_millis() as u64;
                        (outcome.output, outcome.is_error, outcome.cancelled)
                    }
                };

                if was_cancelled {
                    self.settle_cancelled_tool(
                        CancelledTool {
                            call,
                            summary,
                            item_id: &item_id,
                            turn_id,
                            rest: &tool_calls[call_ix + 1..],
                            rest_item_ids: &item_ids[call_ix + 1..],
                            card: None,
                            cards: vec![],
                        },
                        tx,
                    );
                    self.emit_turn_aborted(tx);
                    return engine::StepOutcome::Cancelled;
                }

                let mut final_note = note;
                super::repeat::append_reminder(repeat_streak, &mut final_note);
                self.agent
                    .history
                    .push(ChatMsg::tool_result(&call.id, final_note.clone()).with_error(is_error));
                self.record(&RolloutRecord::ToolCall {
                    execution_id: item_id.clone(),
                    tool: call.name.clone(),
                    summary,
                    arguments: call.arguments.clone(),
                    output: final_note.clone(),
                    is_error,
                    stopped: false,
                    edit: None,
                    agent_card: None,
                    agent_cards: vec![],
                    images: vec![],
                    documents: vec![],
                    delivered_notification_ids: vec![],
                    recovery: None,
                });
                self.emit(
                    |session_id| Event::ToolCallEnd {
                        session_id,
                        item_id,
                        output: final_note,
                        is_error,
                        stopped: false,
                        edit: None,
                        image_nums: vec![],
                    },
                    tx,
                );
                continue;
            }

            // In Code-only mode, standard nested tools must be invoked via
            // `await tools.<Name>(args)` inside `RunCode`.
            if self.code_mode() == pig_protocol::CodeMode::CodeOnly
                && crate::ptc::is_nested_ptc_tool(&call.name)
            {
                let note = format!(
                    "Code-only mode is active: `{}` cannot be called directly. Invoke it via `await tools.{}(...)` inside `RunCode`.",
                    call.name, call.name
                );
                self.agent
                    .history
                    .push(ChatMsg::tool_result(&call.id, note.clone()).with_error(true));
                self.record(&RolloutRecord::ToolCall {
                    execution_id: item_id.clone(),
                    tool: call.name.clone(),
                    summary,
                    arguments: call.arguments.clone(),
                    output: note.clone(),
                    is_error: true,
                    stopped: false,
                    edit: None,
                    agent_card: None,
                    agent_cards: vec![],
                    images: vec![],
                    documents: vec![],
                    delivered_notification_ids: vec![],
                    recovery: None,
                });
                self.emit(
                    |session_id| Event::ToolCallEnd {
                        session_id,
                        item_id,
                        output: note,
                        is_error: true,
                        stopped: false,
                        edit: None,
                        image_nums: vec![],
                    },
                    tx,
                );
                continue;
            }

            // Plan-mode hard rejection (allowlist-based, stricter than
            // kimi-code's blocklist): read-only tools + plan file writes (kimi
            // writesOnlyPlanFile) pass; all other modifying tools are rejected
            // outright — independent of the permission tier, "full access +
            // plan" is rejected too
            if self.plan_enabled
                && !read_only
                && !tool::is_plan_file_write(&self.agent.cwd, &call.arguments)
                && !tool::is_desktop_readonly_call(call)
            {
                let note = format!(
                    "Plan mode: modifying tools are disabled (the only exception is writing the plan file `.pigcode/plans/plan-{}.md`). Research with read-only tools, write the plan into the plan file, then call ExitPlanMode to ask the user for confirmation.",
                    self.agent.id
                );
                self.agent
                    .history
                    .push(ChatMsg::tool_result(&call.id, note.clone()).with_error(true));
                self.record(&RolloutRecord::ToolCall {
                    execution_id: item_id.clone(),
                    tool: call.name.clone(),
                    summary,
                    arguments: call.arguments.clone(),
                    output: note.clone(),
                    is_error: true,
                    stopped: false,
                    edit: None,
                    agent_card: None,
                    agent_cards: vec![],
                    images: vec![],
                    documents: vec![],
                    delivered_notification_ids: vec![],
                    recovery: None,
                });
                self.emit(
                    |session_id| Event::ToolCallEnd {
                        session_id,
                        item_id,
                        output: note,
                        is_error: true,
                        stopped: false,
                        edit: None,
                        image_nums: vec![],
                    },
                    tx,
                );
                continue;
            }

            // AskUserQuestion: structured questions are intercepted and
            // executed at the session layer (the tool itself only registers a
            // schema). Read-only, no approval needed; an Esc skip (None) is not
            // an error.
            if call.name == "AskUserQuestion" {
                let args: serde_json::Value =
                    serde_json::from_str(&call.arguments).unwrap_or_default();
                let questions = match tool::parse_questions(&args) {
                    Ok(questions) => questions,
                    Err(error) => {
                        let note = format!("Invalid AskUserQuestion arguments: {error}");
                        self.agent
                            .history
                            .push(ChatMsg::tool_result(&call.id, note.clone()).with_error(true));
                        self.record(&RolloutRecord::ToolCall {
                            execution_id: item_id.clone(),
                            tool: call.name.clone(),
                            summary,
                            arguments: call.arguments.clone(),
                            output: note.clone(),
                            is_error: true,
                            stopped: false,
                            edit: None,
                            agent_card: None,
                            agent_cards: vec![],
                            images: vec![],
                            documents: vec![],
                            delivered_notification_ids: vec![],
                            recovery: None,
                        });
                        self.emit(
                            |session_id| Event::ToolCallEnd {
                                session_id,
                                item_id,
                                output: note,
                                is_error: true,
                                stopped: false,
                                edit: None,
                                image_nums: vec![],
                            },
                            tx,
                        );
                        continue;
                    }
                };
                let request_id = format!("{}-{turn_id}-question-{item_id}", self.agent.id);
                let (reply_tx, reply_rx) = oneshot::channel();
                self.pending_questions
                    .lock()
                    .expect("pending questions lock")
                    .insert(request_id.clone(), reply_tx);
                self.emit(
                    |session_id| Event::QuestionRequested {
                        session_id,
                        request_id: request_id.clone(),
                        questions: questions.clone(),
                    },
                    tx,
                );
                let wait_timer = self.run_state.timing.guard(TimingKind::UserWait);
                let reply = tokio::select! {
                    // sender dropped (replier gone) is treated as skip
                    reply = reply_rx => reply.unwrap_or(None),
                    _ = cancel.cancelled() => {
                        self.pending_questions
                            .lock()
                            .expect("pending questions lock")
                            .remove(&request_id);
                        self.emit(
                            |session_id| Event::QuestionResolved {
                                session_id,
                                request_id: request_id.clone(),
                            },
                            tx,
                        );
                        self.settle_cancelled_tool(
                            CancelledTool {
                                call,
                                summary,
                                item_id: &item_id,
                                turn_id: turn_id,
                                        rest: &tool_calls[call_ix + 1..],
                                        rest_item_ids: &item_ids[call_ix + 1..],
                                card: None,
                                cards: vec![],
                            },
                            tx,
                        );
                        self.emit_turn_aborted(tx);
                return engine::StepOutcome::Cancelled;
                    }
                };
                drop(wait_timer);
                self.emit(
                    |session_id| Event::QuestionResolved {
                        session_id,
                        request_id: request_id.clone(),
                    },
                    tx,
                );
                let note = match &reply {
                    Some(answers) => {
                        let mut text = "The user answered:\n".to_string();
                        for (ix, question) in questions.iter().enumerate() {
                            let labels = answers
                                .get(ix)
                                .map(|labels| labels.join(", "))
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| "(no selection)".to_string());
                            text.push_str(&format!(
                                "{}. {}: {}\n",
                                ix + 1,
                                question.question,
                                labels
                            ));
                        }
                        text
                    }
                    None => "The user chose not to answer; decide from context and continue."
                        .to_string(),
                };
                self.agent
                    .history
                    .push(ChatMsg::tool_result(&call.id, note.clone()));
                self.record(&RolloutRecord::ToolCall {
                    execution_id: item_id.clone(),
                    tool: call.name.clone(),
                    summary,
                    arguments: call.arguments.clone(),
                    output: note.clone(),
                    is_error: false,
                    stopped: false,
                    edit: None,
                    agent_card: None,
                    agent_cards: vec![],
                    images: vec![],
                    documents: vec![],
                    delivered_notification_ids: vec![],
                    recovery: None,
                });
                self.emit(
                    |session_id| Event::ToolCallEnd {
                        session_id,
                        item_id,
                        output: note,
                        is_error: false,
                        stopped: false,
                        edit: None,
                        image_nums: vec![],
                    },
                    tx,
                );
                continue;
            }

            // Generic path: danger blocklist/project permission rules/approval
            // gate/execution/session-level side effects all live in
            // exec_tool_gated (the subagent loop reuses the same gate); this
            // spot only finalizes history/rollout/ToolCallEnd (the parent
            // session's own history and rollout). The span covers the gate —
            // approval wait included — plus execution, the same basis as the
            // harness's per-call tool time.
            let tool_started = Instant::now();
            let gated = self
                .exec_tool_gated(
                    call,
                    tool_ref.map(|t| t.as_ref()),
                    &item_id,
                    turn_id,
                    tx,
                    cancel,
                )
                .await;
            self.run_state.tool_ms += tool_started.elapsed().as_millis() as u64;
            match gated {
                GatedToolOutcome::Rejected { mut note } => {
                    super::repeat::append_reminder(repeat_streak, &mut note);
                    self.agent
                        .history
                        .push(ChatMsg::tool_result(&call.id, note.clone()).with_error(true));
                    self.record(&RolloutRecord::ToolCall {
                        execution_id: item_id.clone(),
                        tool: call.name.clone(),
                        summary,
                        arguments: call.arguments.clone(),
                        output: note.clone(),
                        is_error: true,
                        stopped: false,
                        edit: None,
                        agent_card: None,
                        agent_cards: vec![],
                        images: vec![],
                        documents: vec![],
                        delivered_notification_ids: vec![],
                        recovery: None,
                    });
                    self.emit(
                        |session_id| Event::ToolCallEnd {
                            session_id,
                            item_id,
                            output: note,
                            is_error: true,
                            stopped: false,
                            edit: None,
                            image_nums: vec![],
                        },
                        tx,
                    );
                }
                GatedToolOutcome::Cancelled => {
                    self.settle_cancelled_tool(
                        CancelledTool {
                            call,
                            summary,
                            item_id: &item_id,
                            turn_id: turn_id,
                            rest: &tool_calls[call_ix + 1..],
                            rest_item_ids: &item_ids[call_ix + 1..],
                            card: None,
                            cards: vec![],
                        },
                        tx,
                    );
                    self.emit_turn_aborted(tx);
                    return engine::StepOutcome::Cancelled;
                }
                GatedToolOutcome::Executed {
                    mut output,
                    is_error,
                    edit,
                    mut images,
                    mut documents,
                    delivered_notification_ids,
                } => {
                    let image_refs = self.persist_tool_images(&mut output, &mut images);
                    let document_refs = self.persist_tool_documents(
                        &mut output,
                        &mut documents,
                        config.context_window,
                    );
                    super::repeat::append_reminder(repeat_streak, &mut output);
                    let mut message =
                        ChatMsg::tool_result_with_images(&call.id, output.clone(), images)
                            .with_error(is_error);
                    message.documents = documents;
                    self.agent.history.push(message);
                    self.delivery_receipts
                        .lock()
                        .expect("notification receipt lock")
                        .extend(delivered_notification_ids.iter().map(|id| {
                            (
                                id.clone(),
                                crate::job::notification::DeliveryReceipt {
                                    channel: pig_protocol::DeliveryChannel::JobWait,
                                    confirmed: false,
                                },
                            )
                        }));
                    let image_nums = crate::rollout::image_nums(&image_refs);
                    self.record(&RolloutRecord::ToolCall {
                        execution_id: item_id.clone(),
                        tool: call.name.clone(),
                        summary,
                        arguments: call.arguments.clone(),
                        output: output.clone(),
                        is_error,
                        stopped: false,
                        edit: edit.clone(),
                        agent_card: None,
                        agent_cards: vec![],
                        images: image_refs,
                        documents: document_refs,
                        delivered_notification_ids,
                        recovery: None,
                    });
                    self.emit(
                        |session_id| Event::ToolCallEnd {
                            session_id,
                            item_id,
                            output,
                            is_error,
                            stopped: false,
                            edit,
                            image_nums,
                        },
                        tx,
                    );
                }
            }
        }
        // The whole batch is durable (every tool_use has its result), so the
        // trip ends the turn at a clean boundary instead of dropping receipts.
        if let Some(stopped) = self.repeat.tripped() {
            let error = super::repeat::repeat_stop_error(stopped);
            self.emit(
                move |session_id| Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: true,
                },
                tx,
            );
            return engine::StepOutcome::Failed;
        }
        if paused {
            engine::StepOutcome::Paused
        } else {
            engine::StepOutcome::Continue
        }
    }

    async fn run_parallel_group(
        &mut self,
        tool_calls: &[ToolCall],
        item_ids: &[String],
        start: usize,
        end: usize,
        turn_id: &str,
        context_window: u64,
        tx: &async_channel::Sender<Event>,
        cancel: &CancellationToken,
    ) -> bool {
        // Emit Begin for all group members in original order and precompute
        // card info (summary is persisted with the rollout). Item ids were
        // claimed per invocation, so duplicate provider call ids stay distinct.
        let group = &tool_calls[start..end];
        let mut cards: Vec<ParallelCall> = Vec::with_capacity(group.len());
        for (offset, call) in group.iter().enumerate() {
            let item_id = item_ids[start + offset].clone();
            let detail = serde_json::from_str::<serde_json::Value>(&call.arguments)
                .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default())
                .unwrap_or_else(|_| call.arguments.clone());
            let summary = tool::summarize(call);
            self.emit(
                |session_id| Event::ToolCallBegin {
                    session_id,
                    item_id: item_id.clone(),
                    tool: call.name.clone(),
                    input_summary: summary.clone(),
                    detail,
                },
                tx,
            );
            cards.push(ParallelCall {
                call: call.clone(),
                item_id,
                summary,
            });
        }
        // Repeat breaker: count the whole wave in model order up front, so the
        // reminder a member earns never depends on completion order.
        let repeat_streaks: Vec<u32> = cards
            .iter()
            .map(|card| self.repeat.observe(&card.call))
            .collect();

        // Concurrent execution: path-conflict scheduling guarantees no two
        // calls in this wave write overlapping paths or read a path written by
        // a sibling; ChangeTracker::foreground_child() shares the session
        // originals/dirty/turn_originals maps behind Arc<Mutex>, and
        // gate.exec_tool_gated persists FileChanged and file_originals safely.
        self.plugin_tools.dispatcher().set_event_sender(tx.clone());
        let gate = self.gate_snapshot();
        let shared_tracker = self.tracker.foreground_child();
        // A read that started during the stream joins its member here instead
        // of running twice; taken before the batch so the closures below never
        // both need the session.
        let mut early: Vec<Option<super::early::EarlyTask>> = cards
            .iter()
            .map(|card| self.take_early_task(&card.call))
            .collect();
        let tools = tool::all();
        let tools = &tools;
        let mut slots: Vec<Option<ParallelOutput>> = Vec::new();
        slots.resize_with(cards.len(), || None);
        let cancelled = super::batch::run_tool_batch(
            cards.len(),
            cancel,
            |index| {
                let call = cards[index].call.clone();
                let item_id = cards[index].item_id.clone();
                let gate = gate.clone();
                let mut tracker = shared_tracker.foreground_child();
                let early = early[index].take();
                async move {
                    let tool = tools
                        .iter()
                        .find(|tool| tool.name() == call.name)
                        .map(|tool| tool.as_ref());
                    let tool_started = Instant::now();
                    let joined = match early {
                        Some(task) => task.await.ok(),
                        None => None,
                    };
                    let (outcome, elapsed_ms) = match joined {
                        Some(joined) => joined,
                        None => {
                            let outcome = gate
                                .exec_tool_gated(
                                    &call,
                                    tool,
                                    &item_id,
                                    turn_id,
                                    tx,
                                    cancel,
                                    &mut tracker,
                                )
                                .await;
                            (outcome, tool_started.elapsed().as_millis() as u64)
                        }
                    };
                    let empty = |stopped| ParallelOutput {
                        output: String::new(),
                        is_error: true,
                        edit: None,
                        images: vec![],
                        image_refs: vec![],
                        documents: vec![],
                        document_refs: vec![],
                        stopped,
                        elapsed_ms,
                    };
                    match outcome {
                        GatedToolOutcome::Executed {
                            output,
                            is_error,
                            edit,
                            images,
                            documents,
                            ..
                        } => ParallelOutput {
                            output,
                            is_error,
                            edit,
                            images,
                            image_refs: vec![],
                            documents,
                            document_refs: vec![],
                            stopped: false,
                            elapsed_ms,
                        },
                        GatedToolOutcome::Rejected { note } => ParallelOutput {
                            output: note,
                            ..empty(false)
                        },
                        GatedToolOutcome::Cancelled => {
                            cancel.cancel();
                            ParallelOutput {
                                output: "Stopped".to_string(),
                                ..empty(true)
                            }
                        }
                    }
                }
            },
            |index, mut out| {
                out.image_refs = self.persist_tool_images(&mut out.output, &mut out.images);
                out.document_refs = self.persist_tool_documents(
                    &mut out.output,
                    &mut out.documents,
                    context_window,
                );
                if !out.stopped {
                    super::repeat::append_reminder(repeat_streaks[index], &mut out.output);
                }
                let image_nums = crate::rollout::image_nums(&out.image_refs);
                self.emit(
                    |session_id| Event::ToolCallEnd {
                        session_id,
                        item_id: cards[index].item_id.clone(),
                        output: out.output.clone(),
                        is_error: out.is_error,
                        stopped: out.stopped,
                        edit: out.edit.clone(),
                        image_nums,
                    },
                    tx,
                );
                slots[index] = Some(out);
            },
        )
        .await;

        // Unified wrap-up (strictly original order): history and rollout are
        // backfilled by original index
        for (index, card) in cards.iter().enumerate() {
            match slots[index].take() {
                Some(out) => {
                    self.run_state.tool_ms += out.elapsed_ms;
                    let ParallelOutput {
                        output,
                        is_error,
                        edit,
                        images,
                        documents,
                        image_refs,
                        document_refs,
                        stopped,
                        ..
                    } = out;
                    let mut message =
                        ChatMsg::tool_result_with_images(&card.call.id, output.clone(), images)
                            .with_error(is_error);
                    message.stopped = stopped;
                    message.documents = documents;
                    self.agent.history.push(message);
                    self.record(&RolloutRecord::ToolCall {
                        execution_id: card.item_id.clone(),
                        tool: card.call.name.clone(),
                        summary: card.summary.clone(),
                        arguments: card.call.arguments.clone(),
                        output,
                        is_error,
                        stopped,
                        edit,
                        agent_card: None,
                        agent_cards: vec![],
                        images: image_refs,
                        documents: document_refs,
                        delivered_notification_ids: vec![],
                        recovery: None,
                    });
                }
                None if cancelled => {
                    // Cancelled: every group member already got a Begin, so
                    // settle each card as "Stopped" (rest semantics handled
                    // uniformly below)
                    self.settle_cancelled_tool(
                        CancelledTool {
                            call: &card.call,
                            summary: card.summary.clone(),
                            item_id: &card.item_id,
                            turn_id,
                            rest: &[],
                            rest_item_ids: &[],
                            card: None,
                            cards: vec![],
                        },
                        tx,
                    );
                }
                None => {
                    // Empty slot on the normal path = task panic: backfill an
                    // error receipt to keep tool_use pairing complete
                    let note = "Internal tool execution error (the task terminated unexpectedly)"
                        .to_string();
                    self.agent
                        .history
                        .push(ChatMsg::tool_result(&card.call.id, note.clone()).with_error(true));
                    self.record(&RolloutRecord::ToolCall {
                        execution_id: card.item_id.clone(),
                        tool: card.call.name.clone(),
                        summary: card.summary.clone(),
                        arguments: card.call.arguments.clone(),
                        output: note.clone(),
                        is_error: true,
                        stopped: false,
                        edit: None,
                        agent_card: None,
                        agent_cards: vec![],
                        images: vec![],
                        documents: vec![],
                        delivered_notification_ids: vec![],
                        recovery: None,
                    });
                    self.emit(
                        |session_id| Event::ToolCallEnd {
                            session_id,
                            item_id: card.item_id.clone(),
                            output: note,
                            is_error: true,
                            stopped: false,
                            edit: None,
                            image_nums: vec![],
                        },
                        tx,
                    );
                }
            }
        }

        if cancelled {
            for (offset, rest) in tool_calls[end..].iter().enumerate() {
                let item_id = item_ids[end + offset].clone();
                let summary = tool::summarize(rest);
                let detail = serde_json::from_str::<serde_json::Value>(&rest.arguments)
                    .map(|value| serde_json::to_string_pretty(&value).unwrap_or_default())
                    .unwrap_or_else(|_| rest.arguments.clone());
                self.emit(
                    |session_id| Event::ToolCallBegin {
                        session_id,
                        item_id: item_id.clone(),
                        tool: rest.name.clone(),
                        input_summary: summary.clone(),
                        detail,
                    },
                    tx,
                );
                self.settle_cancelled_tool(
                    CancelledTool {
                        call: rest,
                        summary,
                        item_id: &item_id,
                        turn_id,
                        rest: &[],
                        rest_item_ids: &[],
                        card: None,
                        cards: vec![],
                    },
                    tx,
                );
            }
            self.emit_turn_aborted(tx);
        }
        !cancelled
    }
}

/// Pointer line for @-referenced files: injects only the path and size — no
/// content read, no reading guidance (kimi-code TUI's minimal form: @ is an
/// attention guide; "call tools proactively when needed" is a standing system-
/// prompt instruction and the tool list is right there, so per-file hints are
/// noise). Paths still go through resolve_checked validation (inside the
/// workspace, non-sensitive); images are annotated with their kind only.
pub(crate) fn pointer_file_references(cwd: &Path, content: &str, files: &[String]) -> String {
    let mut text = content.to_string();
    for file in files {
        let block = match tool::resolve_checked(cwd, file, false) {
            Ok(full) => {
                let size = std::fs::metadata(&full).ok().map(|m| m.len());
                let kind = if is_image_path(file) { ", image" } else { "" };
                match size {
                    Some(bytes) => {
                        format!("\n\n[Referenced file {file} ({}{kind})]", human_size(bytes))
                    }
                    None => format!("\n\n[Referenced file {file}{kind}]"),
                }
            }
            Err(error) => format!("\n\n[Cannot reference file {file}: {error}]"),
        };
        text.push_str(&block);
    }
    text
}

/// Reads the plan file (when ExitPlanMode's plan argument is omitted): None if
/// missing or unreadable
fn read_plan_file(cwd: &Path, session_id: &str) -> Option<String> {
    std::fs::read_to_string(
        cwd.join(".pigcode")
            .join("plans")
            .join(format!("plan-{session_id}.md")),
    )
    .ok()
}

/// Persists the plan (same as ZCode plan-file-continuity): when ExitPlanMode
/// is approved, atomically write the full plan to
/// `<cwd>/.pigcode/plans/plan-<session_id>.md` (tmp+rename). Failure only logs
/// and does not block execution — the plan already lives in the conversation
/// history and rollout
fn write_plan_file(cwd: &Path, session_id: &str, plan: &str) {
    let dir = cwd.join(".pigcode").join("plans");
    let path = dir.join(format!("plan-{session_id}.md"));
    let tmp = dir.join(format!("plan-{session_id}.md.tmp"));
    let result = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&tmp, plan))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(error) = result {
        tracing::warn!("failed to persist plan {}: {error}", path.display());
    }
}

fn is_image_path(path: &str) -> bool {
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Precomputed card info for one call in a parallel read-only group (Begin sent
/// first, End arrives on completion)
struct ParallelCall {
    call: ToolCall,
    item_id: String,
    summary: String,
}

/// Execution product of one call in a parallel wave.
struct ParallelOutput {
    output: String,
    is_error: bool,
    edit: Option<pig_protocol::EditDiff>,
    images: Vec<pig_provider::ChatImage>,
    /// Refs persisted before the completion event is emitted
    image_refs: Vec<crate::rollout::ImageRef>,
    documents: Vec<pig_provider::ChatDocument>,
    /// Refs persisted before the completion event is emitted
    document_refs: Vec<crate::rollout::DocumentRef>,
    stopped: bool,
    /// This call's own span (concurrent calls overlap, so the turn sums them
    /// the way the harness sums per-call tool spans rather than using the
    /// segment's wall time)
    elapsed_ms: u64,
}

#[allow(clippy::too_many_arguments)]
fn parallel_safe(
    call: &ToolCall,
    tools: &[Box<dyn tool::Tool>],
    permissions: pig_protocol::PermissionSettings,
    media: tool::MediaCapabilities,
    permission_rules: &crate::permissions::PermissionRules,
    state: &crate::job::SessionToolState,
    cwd: &std::path::Path,
    hooks: &crate::hooks::HookSet,
) -> bool {
    match scheduler::classify_tool_access(
        call,
        tools,
        permissions,
        false,
        media,
        permission_rules,
        state,
        cwd,
        hooks,
    ) {
        scheduler::ToolAccessPlan::Stateless => true,
        scheduler::ToolAccessPlan::Paths(paths) => paths
            .iter()
            .all(|access| access.kind != scheduler::PathAccessKind::Write),
        scheduler::ToolAccessPlan::Exclusive => false,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parallel_mask(
    calls: &[ToolCall],
    tools: &[Box<dyn tool::Tool>],
    permissions: pig_protocol::PermissionSettings,
    media: tool::MediaCapabilities,
    permission_rules: &crate::permissions::PermissionRules,
    state: &crate::job::SessionToolState,
    cwd: &std::path::Path,
    hooks: &crate::hooks::HookSet,
) -> Vec<bool> {
    calls
        .iter()
        .map(|call| {
            parallel_safe(
                call,
                tools,
                permissions,
                media,
                permission_rules,
                state,
                cwd,
                hooks,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pig_protocol::ExecMode;

    /// Title seed: the first non-empty line, trimmed, capped at 30 chars. Raw
    /// `\n`/`\t` must never reach the stored title — the sidebar measures
    /// titles with gpui's `shape_line`, which debug_assert-panics on embedded
    /// newlines (2026-10-08 crash: expanding a workspace whose session title
    /// carried the multi-line message's raw newlines killed the app).
    #[test]
    fn seed_title_takes_first_line_without_control_chars() {
        // The real crash message's head: multi-line, tab-separated fields
        assert_eq!(
            seed_title("产成品入库接口\n基本信息\n项目\t内容\n接口名称\t产成品入库生单接口"),
            "产成品入库接口"
        );
        // Leading blank lines are skipped
        assert_eq!(seed_title("\n\n  \nsecond line\n"), "second line");
        // Single-line messages keep the old behavior (first 30 chars)
        let long = "字".repeat(45);
        assert_eq!(seed_title(&long), "字".repeat(30));
        assert_eq!(seed_title("你好"), "你好");
        // Whitespace-only content seeds empty (placeholder renders)
        assert_eq!(seed_title(" \n\t "), "");
    }

    /// Out-of-workspace WRITE targets demote to serial sync points (only the
    /// gate can pop the approval). Reads outside the workspace are not gated —
    /// full-disk read is the sandbox policy — so they stay parallel-eligible.
    #[test]
    fn parallel_mask_demotes_outside_writes_only() {
        let marker = format!("pig-mask-out-{}", std::process::id());
        let ws = std::env::temp_dir().join(format!("ws-{marker}"));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let outside = std::env::temp_dir().join(format!("outside-{marker}"));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        let outside_str = outside.display().to_string().replace("\\", "/");
        let (task_notify, _t) = async_channel::bounded(1024);
        let state =
            crate::job::SessionToolState::new("mask-out".to_string(), task_notify, vec![], vec![]);
        let tools = tool::all();
        let rules = crate::permissions::PermissionRules::default();
        let empty_hooks = crate::hooks::HookSet::empty();
        let call = |name: &str, path: &str| ToolCall {
            id: "c1".to_string(),
            name: name.to_string(),
            arguments: format!("{{\"path\": \"{path}\"}}"),
        };
        assert!(
            !parallel_safe(
                &call("Write", &format!("{outside_str}/new.txt")),
                &tools,
                ExecMode::Auto.permissions(),
                tool::MediaCapabilities::new(true, false),
                &rules,
                &state,
                &ws,
                &empty_hooks,
            ),
            "an outside WRITE must fall to the serial gate for its approval"
        );
        assert!(
            parallel_safe(
                &call("Read", "README.mock.md"),
                &tools,
                ExecMode::Auto.permissions(),
                tool::MediaCapabilities::new(true, false),
                &rules,
                &state,
                &ws,
                &empty_hooks,
            ),
            "an inside read stays parallel-eligible"
        );
    }

    #[test]
    fn hooks_only_serialize_tools_matching_a_tool_hook() {
        let mut config = pig_protocol::AppConfig::default();
        config.hooks.enabled = true;
        config.hooks.stop.push(pig_protocol::HookEntry {
            kind: pig_protocol::HookKind::Command,
            command: "true".into(),
            args: vec![],
            shell: pig_protocol::HookShell::Auto,
            matcher: None,
            timeout_ms: None,
            r#async: false,
            enabled: true,
            status_message: None,
            source: None,
            custom: Default::default(),
        });
        config.hooks.pre_tool_use.push(pig_protocol::HookEntry {
            kind: pig_protocol::HookKind::Command,
            command: "true".into(),
            args: vec![],
            shell: pig_protocol::HookShell::Auto,
            matcher: Some("ExecCommand|FetchURL".into()),
            timeout_ms: None,
            r#async: false,
            enabled: true,
            status_message: None,
            source: None,
            custom: Default::default(),
        });
        let ws = std::env::temp_dir();
        let hooks = crate::hooks::HookSet::load(&ws, Some(&config));
        let tools = tool::all();
        let rules = crate::permissions::PermissionRules::default();
        let state = crate::job::SessionToolState::for_test();
        let calls = vec![
            ToolCall {
                id: "1".into(),
                name: "Read".into(),
                arguments: r#"{"path":"a.txt"}"#.into(),
            },
            ToolCall {
                id: "2".into(),
                name: "Grep".into(),
                arguments: r#"{"pattern":"x"}"#.into(),
            },
            ToolCall {
                id: "3".into(),
                name: "FetchURL".into(),
                arguments: r#"{"url":"https://example.com"}"#.into(),
            },
        ];
        let mask = parallel_mask(
            &calls,
            &tools,
            ExecMode::Auto.permissions(),
            tool::MediaCapabilities::new(true, false),
            &rules,
            &state,
            &ws,
            &hooks,
        );
        assert_eq!(
            mask,
            vec![true, true, false],
            "unmatched read-only tools stay parallel while matched FetchURL serializes"
        );
    }

    fn mask_of(names: &[&str], mode: ExecMode, input_image: bool) -> Vec<bool> {
        mask_with(names, &tool::all(), mode, input_image, "no-rules")
    }

    /// Mask with tool set and permission rules: rules is permissions.toml text
    /// ("no-rules" is the special case = empty rules)
    fn mask_with(
        names: &[&str],
        tools: &[Box<dyn tool::Tool>],
        mode: ExecMode,
        input_image: bool,
        rules_toml: &str,
    ) -> Vec<bool> {
        let calls: Vec<ToolCall> = names
            .iter()
            .map(|name| ToolCall {
                id: format!("id-{name}"),
                name: name.to_string(),
                arguments: "{}".to_string(),
            })
            .collect();
        let (task_notify, _t_rx) = async_channel::bounded(1024);
        let state = crate::job::SessionToolState::new(
            "mask-test".to_string(),
            task_notify,
            vec![],
            vec![],
        );
        let permissions = if rules_toml == "no-rules" {
            crate::permissions::PermissionRules::default()
        } else {
            crate::permissions::PermissionRules::parse(rules_toml).expect("rules should parse")
        };
        parallel_mask(
            &calls,
            tools,
            mode.permissions(),
            tool::MediaCapabilities::new(input_image, false),
            &permissions,
            &state,
            std::path::Path::new("/ws"),
            &crate::hooks::HookSet::empty(),
        )
    }

    /// Build an MCP tool (for_test fake connection; only the name/read_only
    /// classification matters)
    fn mcp_tool(tool_name: &str, read_only: bool) -> Box<dyn tool::Tool> {
        let spec = crate::mcp::McpToolSpec {
            name: tool_name.to_string(),
            description: None,
            input_schema: serde_json::json!({"type": "object"}),
            annotations: crate::mcp::McpToolAnnotations {
                read_only_hint: Some(read_only),
                ..Default::default()
            },
        };
        Box::new(crate::mcp::McpTool::new(
            "srv",
            spec,
            crate::mcp::McpClient::for_test("srv"),
        ))
    }

    #[test]
    fn readonly_calls_parallel_safe_in_all_modes() {
        for mode in [
            ExecMode::ReadOnly,
            ExecMode::Auto,
            ExecMode::Auto,
            ExecMode::Full,
        ] {
            let mask = mask_of(
                &["Read", "Grep", "Glob", "FetchURL", "JobList", "JobOutput"],
                mode,
                false,
            );
            assert!(mask.iter().all(|m| *m), "{mode:?}: {mask:?}");
        }
    }

    #[test]
    fn writes_shell_and_intercepted_tools_are_sync_points() {
        let mask = mask_of(
            &[
                "Write",
                "Edit",
                "ExecCommand",
                "TodoList",
                "JobStop",
                "Agent",
                "AskUserQuestion",
                "EnterPlanMode",
                "ExitPlanMode",
                "NoSuchTool",
            ],
            ExecMode::Full,
            true,
        );
        assert!(mask.iter().all(|m| !*m), "{mask:?}");
    }

    #[test]
    fn read_media_file_needs_image_capability() {
        assert_eq!(mask_of(&["ReadMediaFile"], ExecMode::Auto, true), [true]);
        assert_eq!(mask_of(&["ReadMediaFile"], ExecMode::Auto, false), [false]);
    }

    #[test]
    fn segments_split_on_sync_points() {
        // Read Read | Write | Grep Glob | Bash | Read — writes/shell split
        // segments
        let mask = mask_of(
            &[
                "Read",
                "Read",
                "Write",
                "Grep",
                "Glob",
                "ExecCommand",
                "Read",
            ],
            ExecMode::Auto,
            false,
        );
        assert_eq!(mask, [true, true, false, true, true, false, true]);
    }

    // ---------- MCP tools joining parallel groups ----------

    #[test]
    fn mcp_readonly_parallel_safe_in_all_modes() {
        let tools: Vec<Box<dyn tool::Tool>> = tool::all()
            .into_iter()
            .chain(vec![mcp_tool("read", true), mcp_tool("write", false)])
            .collect();
        for mode in [
            ExecMode::ReadOnly,
            ExecMode::Auto,
            ExecMode::Auto,
            ExecMode::Full,
        ] {
            let mask = mask_with(
                &["mcp__srv__read", "mcp__srv__write"],
                &tools,
                mode,
                false,
                "no-rules",
            );
            assert_eq!(
                mask,
                [true, false],
                "{mode:?}: read-only MCP tools run concurrently, writing MCP is a sync point"
            );
        }
    }

    #[test]
    fn mcp_denied_by_project_rule_falls_back_to_serial() {
        let tools: Vec<Box<dyn tool::Tool>> = tool::all()
            .into_iter()
            .chain(vec![mcp_tool("read", true)])
            .collect();
        // deny rule hit (full tool name as subject, same as the serial gate) →
        // back to serial
        let mask = mask_with(
            &["mcp__srv__read"],
            &tools,
            ExecMode::Full,
            false,
            "deny = [\"mcp__srv__read(*)\"]",
        );
        assert_eq!(
            mask,
            [false],
            "MCP tools matched by deny cannot run concurrently"
        );
    }

    #[test]
    fn mcp_unknown_tool_not_parallel() {
        // An mcp__ name absent from the tool set (not connected/not
        // inherited) → sync point
        let mask = mask_of(&["mcp__ghost__read"], ExecMode::Full, false);
        assert_eq!(mask, [false]);
    }

    fn pointer_test_dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pig-pointer-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn parallel_group_executes_plugin_tools() {
        let dir = std::env::temp_dir().join(format!(
            "pig-parallel-plugin-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let data_dir = dir.join("data");
        let package_root = data_dir.join("plugins/demo");
        std::fs::create_dir_all(&package_root).expect("plugin fixture");
        std::fs::write(
            package_root.join("pig-plugin.json"),
            r#"{
              "apiVersion": 1,
              "id": "demo",
              "name": "Demo",
              "version": "1.0.0",
              "build": 1,
              "backend": "backend.ts",
              "minHostVersion": "1.0.0",
              "protocols": {"ui": 1, "services": 1},
              "capabilities": [],
              "contributions": {
                "tools": [{
                  "name": "DemoRead",
                  "description": "Read demo data",
                  "parameters": {"type": "object"},
                  "read_only": true
                }],
                "actions": ["provide_tools"]
              }
            }"#,
        )
        .expect("plugin manifest");
        std::fs::write(package_root.join("backend.ts"), "export {};\n").expect("backend entry");
        let mut registry = crate::plugins::PluginRegistry::new(data_dir.clone());
        let snapshot = registry.sync(vec![pig_protocol::PluginPackageSource {
            root: package_root,
            source: pig_protocol::PluginSource::User,
        }]);
        registry
            .set_enabled("demo", &snapshot.packages[0].digest, true)
            .expect("enable plugin");

        let sessions_dir = data_dir.join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
        let store = Arc::new(Mutex::new(
            crate::store::Store::open(&data_dir).expect("store"),
        ));
        let (task_tx, _) = async_channel::bounded(1024);
        let meta = SessionMeta {
            id: "s-plugin".into(),
            title: String::new(),
            title_source: pig_protocol::TitleSource::Seed,
            cwd: dir.clone(),
            created_at: 1,
            updated_at: 1,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: PermissionSettings::default(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: None,
            worktree_branch: None,
        };
        let mut session = Session::create(
            meta,
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(Mutex::new(HashMap::new())),
            store,
            &sessions_dir,
            data_dir.clone(),
            task_tx,
            &registry.into_shared(),
            None,
        )
        .expect("session");
        let dispatcher = session.plugin_tools.dispatcher();
        let (tx, rx) = async_channel::unbounded();
        let cancel = CancellationToken::new();
        let running = tokio::spawn(async move {
            session
                .run_parallel_group(
                    &[ToolCall {
                        id: "call-plugin".into(),
                        name: "DemoRead".into(),
                        arguments: "{}".into(),
                    }],
                    &["item-plugin".into()],
                    0,
                    1,
                    "turn-plugin",
                    128_000,
                    &tx,
                    &cancel,
                )
                .await
        });
        let output = loop {
            match rx.recv().await.expect("plugin event") {
                Event::PluginToolCall { call } => {
                    dispatcher.resolve(pig_protocol::PluginToolResult {
                        request_id: call.request_id,
                        session_id: call.session_id,
                        package: call.package,
                        digest: call.digest,
                        result: Ok("parallel-ok".into()),
                    });
                }
                Event::ToolCallEnd { output, .. } => break output,
                _ => {}
            }
        };
        assert_eq!(output, "parallel-ok");
        assert!(running.await.expect("parallel group"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Pointer line: path + size only (images annotated with kind), no reading
    /// guidance, no file content
    #[test]
    fn pointer_references_never_inline_content() {
        let dir = pointer_test_dir("basic");
        std::fs::write(dir.join("a.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.join("big.rs"), "x".repeat(2048)).unwrap();
        std::fs::write(dir.join("logo.png"), b"\x89PNG").unwrap();

        // Default: path + size, no guidance, no content
        let out = pointer_file_references(&dir, "take a look at this", &["a.rs".into()]);
        assert!(out.contains("[Referenced file a.rs (13 B)]"), "{out}");
        assert!(!out.contains("Read"), "no read guidance expected: {out}");
        assert!(!out.contains("fn main"), "must not inline content: {out}");

        // Large file: pointer only as well (the model reads it with paged
        // Read)
        let out = pointer_file_references(&dir, "view lines 10000 to 10050", &["big.rs".into()]);
        assert!(out.contains("[Referenced file big.rs (2.0 KB)]"), "{out}");
        assert!(!out.contains("xxx"), "must not inline content: {out}");

        // Image: kind annotation only
        let out = pointer_file_references(&dir, "view the image", &["logo.png".into()]);
        assert!(out.contains("(4 B, image)]"), "{out}");

        // Outside the workspace/missing: error line
        let out = pointer_file_references(&dir, "x", &["../etc/passwd".into()]);
        assert!(
            out.contains("[Cannot reference file ../etc/passwd"),
            "{out}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn path_aware_scheduler_groups_disjoint_writes_and_splits_overlaps() {
        let dir = pointer_test_dir("path-waves");
        let tools = tool::all();
        let state = crate::job::SessionToolState::for_test();
        let rules = crate::permissions::PermissionRules::default();
        let hooks = crate::hooks::HookSet::empty();
        let perms = ExecMode::Auto.permissions();
        let media = tool::MediaCapabilities::new(true, true);

        let classify = |calls: &[ToolCall]| {
            let plans: Vec<_> = calls
                .iter()
                .map(|c| {
                    scheduler::classify_tool_access(
                        c, &tools, perms, false, media, &rules, &state, &dir, &hooks,
                    )
                })
                .collect();
            scheduler::plan_execution_waves(&plans)
        };

        let disjoint = vec![
            ToolCall {
                id: "1".into(),
                name: "Write".into(),
                arguments: r#"{"path":"a.rs","content":"a"}"#.into(),
            },
            ToolCall {
                id: "2".into(),
                name: "Read".into(),
                arguments: r#"{"path":"b.rs"}"#.into(),
            },
            ToolCall {
                id: "3".into(),
                name: "Write".into(),
                arguments: r#"{"path":"c.rs","content":"c"}"#.into(),
            },
        ];
        assert_eq!(
            classify(&disjoint),
            vec![scheduler::ExecutionWave::Parallel(0..3)]
        );

        let overlapping = vec![
            ToolCall {
                id: "1".into(),
                name: "Write".into(),
                arguments: r#"{"path":"a.rs","content":"a"}"#.into(),
            },
            ToolCall {
                id: "2".into(),
                name: "Read".into(),
                arguments: r#"{"path":"a.rs"}"#.into(),
            },
        ];
        assert_eq!(
            classify(&overlapping),
            vec![
                scheduler::ExecutionWave::Parallel(0..1),
                scheduler::ExecutionWave::Parallel(1..2),
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn parallel_group_executes_disjoint_writes_and_persists_changes() {
        let dir = std::env::temp_dir().join(format!(
            "pig-parallel-writes-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let data_dir = dir.join("data");
        let sessions_dir = data_dir.join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
        let store = Arc::new(Mutex::new(
            crate::store::Store::open(&data_dir).expect("store"),
        ));
        let (task_tx, _) = async_channel::bounded(1024);
        let registry = crate::plugins::PluginRegistry::new(data_dir.clone());
        let meta = SessionMeta {
            id: "s-pwrite".into(),
            title: String::new(),
            title_source: pig_protocol::TitleSource::Seed,
            cwd: dir.clone(),
            created_at: 1,
            updated_at: 1,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: ExecMode::Auto.permissions(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: None,
            worktree_branch: None,
        };
        let mut session = Session::create(
            meta,
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(Mutex::new(HashMap::new())),
            store.clone(),
            &sessions_dir,
            data_dir.clone(),
            task_tx,
            &registry.into_shared(),
            None,
        )
        .expect("session");
        session.set_permissions(ExecMode::Auto.permissions());
        let (tx, rx) = async_channel::unbounded();
        let cancel = CancellationToken::new();
        let calls = vec![
            ToolCall {
                id: "w1".into(),
                name: "Write".into(),
                arguments: r#"{"path":"one.txt","content":"first\n"}"#.into(),
            },
            ToolCall {
                id: "w2".into(),
                name: "Write".into(),
                arguments: r#"{"path":"two.txt","content":"second\n"}"#.into(),
            },
        ];
        let items = vec!["item-w1".into(), "item-w2".into()];
        let ok = session
            .run_parallel_group(&calls, &items, 0, 2, "turn-pw", 128_000, &tx, &cancel)
            .await;
        assert!(ok);
        assert_eq!(
            std::fs::read_to_string(dir.join("one.txt")).unwrap(),
            "first\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("two.txt")).unwrap(),
            "second\n"
        );

        let mut changed_paths = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let Event::FileChanged { path, .. } = event {
                changed_paths.push(path);
            }
        }
        changed_paths.sort();
        assert_eq!(changed_paths, vec!["one.txt", "two.txt"]);
        let persisted: Vec<String> = store
            .lock()
            .unwrap()
            .file_changes("s-pwrite")
            .into_iter()
            .map(|(p, _, _, _)| p)
            .collect();
        assert_eq!(persisted.len(), 2, "{persisted:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn root_schemas_and_call_tool_proxy_enforce_schema_and_gate() {
        let dir = std::env::temp_dir().join(format!(
            "pig-proxy-plugin-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let data_dir = dir.join("data");
        let sessions_dir = data_dir.join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
        let store = Arc::new(Mutex::new(
            crate::store::Store::open(&data_dir).expect("store"),
        ));

        // 1. Without any runtime tools, root_schemas() omits both ToolSearch and CallTool.
        let empty_registry = crate::plugins::PluginRegistry::new(data_dir.clone());
        let (task_tx, _) = async_channel::bounded(64);
        let empty_meta = SessionMeta {
            id: "s-no-runtime".into(),
            title: String::new(),
            title_source: pig_protocol::TitleSource::Seed,
            cwd: dir.clone(),
            created_at: 1,
            updated_at: 1,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: ExecMode::Auto.permissions(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: None,
            worktree_branch: None,
        };
        let empty_session = Session::create(
            empty_meta,
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(Mutex::new(HashMap::new())),
            store.clone(),
            &sessions_dir,
            data_dir.clone(),
            task_tx,
            &empty_registry.into_shared(),
            None,
        )
        .expect("empty session");
        let empty_names: Vec<String> = empty_session
            .root_schemas()
            .iter()
            .filter_map(|s| s["function"]["name"].as_str().map(str::to_string))
            .collect();
        assert!(!empty_names.contains(&tool::TOOL_SEARCH_TOOL.to_string()));
        assert!(!empty_names.contains(&tool::CALL_TOOL.to_string()));

        // 2. With even a single plugin tool, root_schemas() exposes ToolSearch + CallTool
        //    and keeps raw plugin schemas out of `tools[]`.
        let package_root = data_dir.join("plugins/demo");
        std::fs::create_dir_all(&package_root).expect("plugin fixture");
        std::fs::write(
            package_root.join("pig-plugin.json"),
            r#"{
              "apiVersion": 1,
              "id": "demo",
              "name": "Demo",
              "version": "1.0.0",
              "build": 1,
              "backend": "backend.ts",
              "minHostVersion": "1.0.0",
              "protocols": {"ui": 1, "services": 1},
              "capabilities": [],
              "contributions": {
                "tools": [{
                  "name": "DemoRead",
                  "description": "Read demo data",
                  "parameters": {
                    "type": "object",
                    "properties": {
                      "query": { "type": "string" }
                    },
                    "required": ["query"]
                  },
                  "read_only": true
                }],
                "actions": ["provide_tools"]
              }
            }"#,
        )
        .expect("plugin manifest");
        std::fs::write(package_root.join("backend.ts"), "export {};\n").expect("backend entry");
        let mut registry = crate::plugins::PluginRegistry::new(data_dir.clone());
        let snapshot = registry.sync(vec![pig_protocol::PluginPackageSource {
            root: package_root,
            source: pig_protocol::PluginSource::User,
        }]);
        registry
            .set_enabled("demo", &snapshot.packages[0].digest, true)
            .expect("enable plugin");

        let (task_tx, _) = async_channel::bounded(1024);
        let meta = SessionMeta {
            id: "s-proxy".into(),
            title: String::new(),
            title_source: pig_protocol::TitleSource::Seed,
            cwd: dir.clone(),
            created_at: 1,
            updated_at: 1,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: ExecMode::Auto.permissions(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: None,
            worktree_branch: None,
        };
        let mut session = Session::create(
            meta,
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(Mutex::new(HashMap::new())),
            store,
            &sessions_dir,
            data_dir.clone(),
            task_tx,
            &registry.into_shared(),
            None,
        )
        .expect("session");
        session.set_permissions(ExecMode::Auto.permissions());

        let schemas = session.root_schemas();
        let schema_names: Vec<&str> = schemas
            .iter()
            .filter_map(|s| s["function"]["name"].as_str())
            .collect();
        assert!(
            schema_names.contains(&tool::TOOL_SEARCH_TOOL),
            "{schema_names:?}"
        );
        assert!(schema_names.contains(&tool::CALL_TOOL), "{schema_names:?}");
        assert!(!schema_names.contains(&"DemoRead"), "{schema_names:?}");
        let search_desc = schemas
            .iter()
            .find(|s| s["function"]["name"].as_str() == Some(tool::TOOL_SEARCH_TOOL))
            .and_then(|s| s["function"]["description"].as_str())
            .unwrap_or_default();
        assert!(search_desc.contains("DemoRead"), "{search_desc}");

        // 3. Valid CallTool executes the target plugin tool end-to-end.
        let dispatcher = session.plugin_tools.dispatcher();
        let (tx, rx) = async_channel::unbounded();
        let cancel = CancellationToken::new();
        let calls = vec![ToolCall {
            id: "call-proxy-ok".into(),
            name: tool::CALL_TOOL.into(),
            arguments: r#"{"name":"DemoRead","arguments":{"query":"ping"}}"#.into(),
        }];
        let items = vec!["item-proxy-ok".into()];
        let (tx_exec, rx_done) = (tx.clone(), rx.clone());
        let resolver = tokio::spawn(async move {
            loop {
                match rx_done.recv().await.expect("event") {
                    Event::PluginToolCall { call } => {
                        assert_eq!(call.tool, "DemoRead");
                        dispatcher.resolve(pig_protocol::PluginToolResult {
                            request_id: call.request_id,
                            session_id: call.session_id,
                            package: call.package,
                            digest: call.digest,
                            result: Ok("proxy-ok".into()),
                        });
                    }
                    Event::ToolCallEnd {
                        output, is_error, ..
                    } => break (output, is_error),
                    _ => {}
                }
            }
        });
        assert!(
            session
                .run_parallel_group(
                    &calls,
                    &items,
                    0,
                    1,
                    "turn-proxy",
                    128_000,
                    &tx_exec,
                    &cancel
                )
                .await
        );
        let (output, is_error) = resolver.await.expect("resolver");
        assert!(!is_error, "{output}");
        assert_eq!(output, "proxy-ok");

        // 4. Missing required argument is rejected before dispatch with the schema.
        let (tx_err, rx_err) = async_channel::unbounded();
        let bad_calls = vec![ToolCall {
            id: "call-proxy-bad".into(),
            name: tool::CALL_TOOL.into(),
            arguments: r#"{"name":"DemoRead","arguments":{}}"#.into(),
        }];
        let bad_items = vec!["item-proxy-bad".into()];
        assert!(
            session
                .run_parallel_group(
                    &bad_calls, &bad_items, 0, 1, "turn-bad", 128_000, &tx_err, &cancel
                )
                .await
        );
        let mut bad_end = None;
        while let Ok(ev) = rx_err.try_recv() {
            if let Event::ToolCallEnd {
                output, is_error, ..
            } = ev
            {
                bad_end = Some((output, is_error));
            }
        }
        let (bad_out, bad_is_err) = bad_end.expect("bad ToolCallEnd");
        assert!(bad_is_err);
        assert!(bad_out.contains("query"), "{bad_out}");
        assert!(bad_out.contains("Expected parameters schema"), "{bad_out}");

        // 5. Built-in tools cannot be invoked through CallTool.
        let (tx_bi, rx_bi) = async_channel::unbounded();
        let builtin_calls = vec![ToolCall {
            id: "call-proxy-builtin".into(),
            name: tool::CALL_TOOL.into(),
            arguments: r#"{"name":"Read","arguments":{"path":"a.rs"}}"#.into(),
        }];
        let builtin_items = vec!["item-proxy-builtin".into()];
        assert!(
            session
                .run_parallel_group(
                    &builtin_calls,
                    &builtin_items,
                    0,
                    1,
                    "turn-bi",
                    128_000,
                    &tx_bi,
                    &cancel
                )
                .await
        );
        let mut bi_end = None;
        while let Ok(ev) = rx_bi.try_recv() {
            if let Event::ToolCallEnd {
                output, is_error, ..
            } = ev
            {
                bi_end = Some((output, is_error));
            }
        }
        let (bi_out, bi_is_err) = bi_end.expect("builtin ToolCallEnd");
        assert!(bi_is_err);
        assert!(bi_out.contains("built-in tool"), "{bi_out}");

        // 6. Permission deny rules apply to the unwrapped target tool name.
        {
            let mut rules = session
                .permission_rules
                .lock()
                .expect("permission_rules lock");
            *rules = crate::permissions::PermissionRules::parse(r#"deny = ["DemoRead(*)"]"#)
                .expect("parse deny rule");
        }
        let (tx_deny, rx_deny) = async_channel::unbounded();
        let deny_items = vec!["item-proxy-deny".into()];
        assert!(
            session
                .run_parallel_group(
                    &calls,
                    &deny_items,
                    0,
                    1,
                    "turn-deny",
                    128_000,
                    &tx_deny,
                    &cancel
                )
                .await
        );
        let mut deny_end = None;
        while let Ok(ev) = rx_deny.try_recv() {
            if let Event::ToolCallEnd {
                output, is_error, ..
            } = ev
            {
                deny_end = Some((output, is_error));
            }
        }
        let (deny_out, deny_is_err) = deny_end.expect("deny ToolCallEnd");
        assert!(deny_is_err);
        assert!(deny_out.contains("DemoRead"), "{deny_out}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scheduler_unwraps_call_tool_for_mcp_concurrency() {
        let dir = pointer_test_dir("call-tool-sched");
        let mcp = crate::mcp::McpManager::for_test(
            "srv",
            vec![
                crate::mcp::McpToolSpec {
                    name: "read".into(),
                    description: Some("read data".into()),
                    input_schema: serde_json::json!({"type": "object"}),
                    annotations: crate::mcp::McpToolAnnotations {
                        read_only_hint: Some(true),
                        ..Default::default()
                    },
                },
                crate::mcp::McpToolSpec {
                    name: "write".into(),
                    description: Some("write data".into()),
                    input_schema: serde_json::json!({"type": "object"}),
                    annotations: crate::mcp::McpToolAnnotations {
                        read_only_hint: Some(false),
                        ..Default::default()
                    },
                },
            ],
        );
        let mut tools = tool::all();
        tools.extend(mcp.tools());
        let state = crate::job::SessionToolState::for_test();
        let rules = crate::permissions::PermissionRules::default();
        let hooks = crate::hooks::HookSet::empty();
        let perms = ExecMode::Auto.permissions();
        let media = tool::MediaCapabilities::new(true, true);

        let read_call = ToolCall {
            id: "1".into(),
            name: tool::CALL_TOOL.into(),
            arguments: r#"{"name":"mcp__srv__read","arguments":{}}"#.into(),
        };
        let write_call = ToolCall {
            id: "2".into(),
            name: tool::CALL_TOOL.into(),
            arguments: r#"{"name":"mcp__srv__write","arguments":{}}"#.into(),
        };
        let bad_call = ToolCall {
            id: "3".into(),
            name: tool::CALL_TOOL.into(),
            arguments: r#"{"arguments":{}}"#.into(),
        };

        assert_eq!(
            scheduler::classify_tool_access(
                &read_call, &tools, perms, false, media, &rules, &state, &dir, &hooks,
            ),
            scheduler::ToolAccessPlan::Stateless
        );
        assert_eq!(
            scheduler::classify_tool_access(
                &write_call,
                &tools,
                perms,
                false,
                media,
                &rules,
                &state,
                &dir,
                &hooks,
            ),
            scheduler::ToolAccessPlan::Exclusive
        );
        assert_eq!(
            scheduler::classify_tool_access(
                &bad_call, &tools, perms, false, media, &rules, &state, &dir, &hooks,
            ),
            scheduler::ToolAccessPlan::Exclusive
        );

        let deny_rules =
            crate::permissions::PermissionRules::parse(r#"deny = ["mcp__srv__read(*)"]"#)
                .expect("parse rules");
        assert_eq!(
            scheduler::classify_tool_access(
                &read_call,
                &tools,
                perms,
                false,
                media,
                &deny_rules,
                &state,
                &dir,
                &hooks,
            ),
            scheduler::ToolAccessPlan::Exclusive
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn read_injects_subdir_agents_md_once_and_recall_keeps_workspace_files() {
        let dir = std::env::temp_dir().join(format!(
            "pig-subdir-recall-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let data_dir = dir.join("data");
        let sessions_dir = data_dir.join("sessions");
        let sub_dir = dir.join("pkg/sub");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        std::fs::create_dir_all(&sub_dir).unwrap();
        std::fs::write(sub_dir.join("AGENTS.md"), "Always keep sub tidy.").unwrap();
        std::fs::write(sub_dir.join("code.rs"), "pub fn v0() {}\n").unwrap();

        let store = Arc::new(Mutex::new(
            crate::store::Store::open(&data_dir).expect("store"),
        ));
        let (task_tx, _) = async_channel::bounded(128);
        let registry = crate::plugins::PluginRegistry::new(data_dir.clone());
        let meta = SessionMeta {
            id: "s-sub-recall".into(),
            title: String::new(),
            title_source: pig_protocol::TitleSource::Seed,
            cwd: dir.clone(),
            created_at: 1,
            updated_at: 1,
            pinned: false,
            archived: false,
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: ExecMode::Auto.permissions(),
            plan_enabled: false,
            bot_id: None,
            global: false,
            remote_device_id: None,
            channel_id: None,
            worktree_repo_root: None,
            worktree_branch: None,
        };
        let mut session = Session::create(
            meta,
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(Mutex::new(HashMap::new())),
            store,
            &sessions_dir,
            data_dir.clone(),
            task_tx,
            &registry.into_shared(),
            None,
        )
        .expect("session");
        session.set_permissions(ExecMode::Auto.permissions());

        session.agent.history.push(ChatMsg::system("sys".into()));
        session
            .agent
            .history
            .push(ChatMsg::user("update sub".into()));
        session.user_ixs.push(Some(1));

        let (tx, rx) = async_channel::unbounded();
        let cancel = CancellationToken::new();
        let read_calls = vec![ToolCall {
            id: "r1".into(),
            name: "Read".into(),
            arguments: r#"{"path":"pkg/sub/code.rs"}"#.into(),
        }];
        let read_items = vec!["item-r1".into()];
        assert!(
            session
                .run_parallel_group(
                    &read_calls,
                    &read_items,
                    0,
                    1,
                    "turn-1",
                    128_000,
                    &tx,
                    &cancel
                )
                .await
        );
        let mut read_out_1 = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let Event::ToolCallEnd { output, .. } = ev {
                read_out_1 = output;
            }
        }
        assert!(
            read_out_1.contains("Always keep sub tidy."),
            "first Read in pkg/sub must inject nested AGENTS.md: {read_out_1}"
        );

        // Second Read in the same directory must not repeat the reminder.
        let read_items_2 = vec!["item-r2".into()];
        assert!(
            session
                .run_parallel_group(
                    &read_calls,
                    &read_items_2,
                    0,
                    1,
                    "turn-1",
                    128_000,
                    &tx,
                    &cancel
                )
                .await
        );
        let mut read_out_2 = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let Event::ToolCallEnd { output, .. } = ev {
                read_out_2 = output;
            }
        }
        assert!(
            !read_out_2.contains("Always keep sub tidy."),
            "second Read must deduplicate nested AGENTS.md: {read_out_2}"
        );

        // Write a modification during Turn 1, then recall: recall only rewinds
        // conversation history (never silently clobbering disk files) and
        // resets subdir AGENTS.md discovery so the next read re-injects it.
        let write_calls = vec![ToolCall {
            id: "w1".into(),
            name: "Write".into(),
            arguments: r#"{"path":"pkg/sub/code.rs","content":"pub fn v1() {}\n"}"#.into(),
        }];
        let write_items = vec!["item-w1".into()];
        assert!(
            session
                .run_parallel_group(
                    &write_calls,
                    &write_items,
                    0,
                    1,
                    "turn-1",
                    128_000,
                    &tx,
                    &cancel
                )
                .await
        );
        session.flush_turn_changes(&tx);
        while rx.try_recv().is_ok() {}

        session.recall_last_message(&tx).expect("recall turn 1");
        assert_eq!(
            std::fs::read_to_string(sub_dir.join("code.rs")).unwrap(),
            "pub fn v1() {}\n",
            "recall must not silently overwrite workspace files"
        );

        let read_items_3 = vec!["item-r3".into()];
        assert!(
            session
                .run_parallel_group(
                    &read_calls,
                    &read_items_3,
                    0,
                    1,
                    "turn-2",
                    128_000,
                    &tx,
                    &cancel
                )
                .await
        );
        let mut read_out_3 = String::new();
        while let Ok(ev) = rx.try_recv() {
            if let Event::ToolCallEnd { output, .. } = ev {
                read_out_3 = output;
            }
        }
        assert!(
            read_out_3.contains("Always keep sub tidy."),
            "recall must reset discovered subdir AGENTS.md so next Read re-injects: {read_out_3}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
