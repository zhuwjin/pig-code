use super::*;

use super::entry::{SessionEntry, model_label, resolve_entry};
use super::queue::{queue_snapshot, steer_snapshot, stop_session_jobs_until_idle};
use super::runtime::{layered_runtime, layered_runtime_with_trust_root};

use crate::session::{estimate, meta_to_selection, restore_pending, restored_queue_seq};

impl Manager {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_session(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        cwd: PathBuf,
        provider_id: Option<String>,
        model_id: Option<String>,
        reasoning_level: Option<String>,
        permissions: Option<pig_protocol::PermissionSettings>,
        plan_enabled: Option<bool>,
        bot_id: Option<String>,
        global: bool,
        remote_device_id: Option<String>,
        worktree: bool,
        channel_id: Option<String>,
    ) {
        let config_path = self.config_path.clone();
        let sessions_dir = self.sessions_dir.clone();
        let data_dir = self.data_dir.clone();
        let store = self.store.clone();
        let pending = self.pending.clone();
        let pending_questions = self.pending_questions.clone();
        let task_notify_tx = self.task_notify_tx.clone();
        let env_resolver = self.environment_resolver.clone();
        let config = &mut self.config;
        let id_counter = &mut self.id_counter;
        let bot = bot_id
            .as_deref()
            .and_then(|id| store.lock().expect("store lock").get_bot(id));
        let resolved_bot_id = bot.as_ref().map(|b| b.bot_id.clone());
        let (global, cwd, remote_device_id) = if (global || cwd.as_os_str().is_empty())
            && remote_device_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            && let Some(b) = bot.as_ref()
        {
            (
                false,
                crate::bots::resolve_bot_default_cwd(&data_dir, b),
                None,
            )
        } else {
            let remote_device_id = if global {
                None
            } else {
                remote_device_id
                    .map(|id| id.trim().to_string())
                    .filter(|id| !id.is_empty())
            };
            let cwd = if global {
                PathBuf::new()
            } else {
                pig_utils::paths::normalize_workspace_path_for(&cwd, remote_device_id.as_deref())
            };
            (global, cwd, remote_device_id)
        };
        let env = match env_resolver.resolve(remote_device_id.as_deref()) {
            Ok(env) => env,
            Err(detail) => {
                emit(
                    &event_tx,
                    Event::Error {
                        session_id: None,
                        error: CoreError::Internal { detail },
                        fatal: false,
                    },
                );
                return;
            }
        };
        *id_counter += 1;
        let id = format!("s{}-{}", now_secs(), id_counter);
        let (cwd, worktree_repo_root, worktree_branch) =
            if worktree && !global && remote_device_id.is_none() && !cwd.as_os_str().is_empty() {
                match crate::worktree::create_worktree(
                    &data_dir,
                    &cwd,
                    Some(&id),
                    None,
                    Some(&id),
                    resolved_bot_id.as_deref(),
                ) {
                    Ok(wt) => {
                        let _ = store.lock().expect("store lock").insert_worktree(&wt);
                        let effective_cwd = crate::worktree::resolve_worktree_subdir_path(
                            &wt.repo_root,
                            &cwd,
                            &wt.worktree_path,
                        );
                        (effective_cwd, Some(wt.repo_root), Some(wt.branch))
                    }
                    Err(detail) => {
                        emit(
                            &event_tx,
                            Event::Error {
                                session_id: None,
                                error: CoreError::Internal { detail },
                                fatal: false,
                            },
                        );
                        return;
                    }
                }
            } else if !global && remote_device_id.is_none() && !cwd.as_os_str().is_empty() {
                let matched_wt = store
                    .lock()
                    .expect("store lock")
                    .find_worktree_for_path(&cwd);
                match matched_wt {
                    Some(wt) => (cwd, Some(wt.repo_root), Some(wt.branch)),
                    None => (cwd, None, None),
                }
            } else {
                (cwd, None, None)
            };
        // New-session defaults = the workspace's most recently active session; fields passed explicitly by the UI or the Bot take priority over the seed
        let seed = if global {
            None
        } else {
            let guard = store.lock().expect("store lock");
            guard
                .latest_active_in_workspace_for(&cwd, remote_device_id.as_deref())
                .or_else(|| {
                    worktree_repo_root.as_ref().and_then(|root| {
                        guard.latest_active_in_workspace_for(root, remote_device_id.as_deref())
                    })
                })
        };
        let mut meta = SessionMeta {
            id: id.clone(),
            // New-session seed title: empty-string sentinel (GUI renders the localized "New task");
            // persisted data holds no natural-language constants
            title: String::new(),
            title_source: pig_protocol::TitleSource::Seed,
            cwd,
            created_at: now_secs(),
            updated_at: now_secs(),
            pinned: false,
            archived: false,
            provider_id: provider_id
                .or_else(|| bot.as_ref().and_then(|b| b.provider_id.clone()))
                .or_else(|| seed.as_ref().and_then(|m| m.provider_id.clone())),
            model_id: model_id
                .or_else(|| bot.as_ref().and_then(|b| b.model_id.clone()))
                .or_else(|| seed.as_ref().and_then(|m| m.model_id.clone())),
            // Reasoning level passes through from the UI as-is (Bot default if unset; None = off)
            reasoning_level: reasoning_level
                .or_else(|| bot.as_ref().and_then(|b| b.reasoning_level.clone())),
            permissions: permissions
                .unwrap_or_else(|| seed.as_ref().map(|m| m.permissions).unwrap_or_default()),
            // Plan mode is transient: not inherited from the seed, only set explicitly by the UI
            plan_enabled: plan_enabled.unwrap_or(false),
            bot_id: resolved_bot_id,
            global,
            remote_device_id: remote_device_id.clone(),
            channel_id: channel_id
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty()),
            worktree_repo_root,
            worktree_branch,
        };
        // UI left the reasoning level unset and the model config has a default -> adopt the default tier
        // (written into meta; SessionConfigured syncs it back to the UI's level chip)
        let runtime_cwd = if meta.global || !env.is_local() {
            &data_dir
        } else {
            &meta.cwd
        };
        let session_runtime = layered_runtime_with_trust_root(
            config.as_ref(),
            &config_path,
            runtime_cwd,
            meta.worktree_repo_root.as_deref(),
            self.credentials.clone(),
            &self.plugins,
        );
        if meta.reasoning_level.is_none()
            && let Some(cfg) = session_runtime.as_ref().map(|runtime| runtime.config())
        {
            let pid = meta
                .provider_id
                .clone()
                .unwrap_or_else(|| cfg.default_provider.clone());
            let mid = meta
                .model_id
                .clone()
                .unwrap_or_else(|| cfg.default_model.clone());
            let model_cfg = cfg
                .providers
                .iter()
                .find(|p| p.id == pid)
                .and_then(|p| p.models.iter().find(|m| m.id == mid));
            if let Some(level) = model_cfg
                .and_then(|m| m.default_reasoning_level.clone())
                .filter(|lv| model_cfg.is_some_and(|m| m.reasoning_levels.contains(lv)))
            {
                meta.reasoning_level = Some(level);
            }
        }
        match Session::create_with_env(
            meta.clone(),
            pending.clone(),
            pending_questions.clone(),
            store.clone(),
            &sessions_dir,
            data_dir.clone(),
            task_notify_tx.clone(),
            &self.plugins,
            session_runtime.clone(),
            env,
        ) {
            Ok(mut session) => {
                session.control_plane = self.control_plane.clone();
                session.title_tasks = self.title_tasks.clone();
                session.state.agents.attach_event_journal(event_tx.clone());
                session.set_permissions(meta.permissions);
                session.set_plan_mode(meta.plan_enabled);
                // Untrusted project surfaces: banner once per session
                // (hooks, MCP, skills, profiles, permission allow rules and
                // config stay inactive until Op::TrustProjectHooks; the
                // SessionStart chain itself runs at the first turn)
                if let Some((path, count)) = session.pending_project_trust() {
                    emit(
                        &event_tx,
                        Event::ProjectHooksPending {
                            session_id: id.clone(),
                            path,
                            count,
                        },
                    );
                }
                let selection = meta_to_selection(&meta);
                let state = session.state.clone();
                let entry_runtime = session.runtime_config_cloned();
                let plugin_dispatcher = session.plugin_tools.dispatcher();
                let last_touched = self.next_touch();
                self.evicted_sessions.remove(&id);
                let sessions = &mut self.sessions;
                sessions.insert(
                    id.clone(),
                    SessionEntry {
                        session: Some(session),
                        plugin_dispatcher,
                        state,
                        cwd: meta.cwd.clone(),
                        worktree_repo_root: meta.worktree_repo_root.clone(),
                        remote_device_id: meta.remote_device_id.clone(),
                        runtime: entry_runtime,
                        cancel: None,
                        active_claim: None,
                        active_run: None,
                        retry: None,
                        model_override: selection.clone(),
                        reasoning_level: meta.reasoning_level.clone(),
                        last_permissions: meta.permissions,
                        pending: Arc::new(Mutex::new(Default::default())),
                        steer_signal: tokio::sync::watch::channel(0).0,
                        notifications: Arc::new(Mutex::new(Default::default())),
                        queue_seq: 0,
                        auto_drain: true,
                        cancel_promote: false,
                        pending_plan: None,
                        steerable: false,
                        mcp_status: None,
                        plugin_surfaces_stale: false,
                        last_touched,
                    },
                );
                store.lock().expect("store lock").upsert_session(&meta);
                let (model, provider_name) = sessions.get(&id).map(model_label).unwrap_or_default();
                emit(
                    &event_tx,
                    Event::SessionConfigured {
                        session_id: id.clone(),
                        cwd: meta.cwd.clone(),
                        model,
                        provider_name,
                        provider_id: meta.provider_id.clone(),
                        model_id: meta.model_id.clone(),
                        reasoning_level: meta.reasoning_level.clone(),
                        permissions: meta.permissions,
                        plan_enabled: meta.plan_enabled,
                        bot_id: meta.bot_id.clone(),
                        global: meta.global,
                        remote_device_id: meta.remote_device_id.clone(),
                        channel_id: meta.channel_id.clone(),
                    },
                );
                // New session: panels initialize to empty snapshots
                emit(
                    &event_tx,
                    Event::TodoListChanged {
                        session_id: id.clone(),
                        items: vec![],
                    },
                );
                emit(
                    &event_tx,
                    Event::JobListChanged {
                        session_id: id.clone(),
                        tasks: vec![],
                    },
                );
                emit(
                    &event_tx,
                    Event::SessionList {
                        sessions: store.lock().expect("store lock").sorted_sessions(),
                    },
                );
                // Creating a session under a removed (hidden) workspace: automatically unhide it
                if !meta.global
                    && store
                        .lock()
                        .expect("store lock")
                        .unhide_workspace_for(&meta.cwd, meta.remote_device_id.as_deref())
                {
                    emit(
                        &event_tx,
                        Event::WorkspaceList {
                            workspaces: store.lock().expect("store lock").workspaces(),
                        },
                    );
                }
                self.evict_idle_sessions(&event_tx, Some(&id));
            }
            Err(error) => emit(
                &event_tx,
                Event::Error {
                    session_id: None,
                    error,
                    fatal: false,
                },
            ),
        }
    }
    pub(super) fn replay_loaded_session(
        &mut self,
        event_tx: &async_channel::Sender<Event>,
        session_id: String,
    ) {
        self.pending_replays.retain(|id| id != &session_id);
        if self.deleted_sessions.contains(&session_id) {
            return;
        }
        let Some(entry) = self.sessions.get_mut(&session_id) else {
            return;
        };
        let Some(session) = entry.session.as_mut() else {
            if !self.pending_replays.contains(&session_id) {
                self.pending_replays.push(session_id);
            }
            return;
        };
        let path = self.sessions_dir.join(format!("{session_id}.jsonl"));
        match crate::rollout::Rollout::load(&path) {
            Ok(records) => session.replay(&records, event_tx),
            Err(error) => {
                emit(
                    event_tx,
                    Event::Error {
                        session_id: Some(session_id),
                        error,
                        fatal: false,
                    },
                );
                return;
            }
        }
        emit(event_tx, Event::SessionReplayComplete { session_id });
    }

    pub(super) fn open_session(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        session_id: String,
    ) {
        if self.deleted_sessions.contains(&session_id) {
            emit(
                &event_tx,
                Event::Error {
                    session_id: Some(session_id),
                    error: CoreError::SessionNotFoundOpen,
                    fatal: false,
                },
            );
            return;
        }
        self.retry_terminal_notifications(&event_tx);
        let config_path = self.config_path.clone();
        let sessions_dir = self.sessions_dir.clone();
        let data_dir = self.data_dir.clone();
        let default_cwd = self.default_cwd.clone();
        let store = self.store.clone();
        let pending = self.pending.clone();
        let pending_questions = self.pending_questions.clone();
        let task_notify_tx = self.task_notify_tx.clone();
        let config = &self.config;
        let sessions = &mut self.sessions;
        if sessions.contains_key(&session_id) {
            let meta = store.lock().expect("store lock").get_session(&session_id);
            if let Some(meta) = meta {
                let (model, provider_name) = sessions
                    .get(&session_id)
                    .map(model_label)
                    .unwrap_or_default();
                emit(
                    &event_tx,
                    Event::SessionConfigured {
                        session_id: session_id.clone(),
                        cwd: meta.cwd,
                        model,
                        provider_name,
                        provider_id: meta.provider_id.clone(),
                        model_id: meta.model_id.clone(),
                        reasoning_level: meta.reasoning_level.clone(),
                        permissions: meta.permissions,
                        plan_enabled: meta.plan_enabled,
                        bot_id: meta.bot_id.clone(),
                        global: meta.global,
                        remote_device_id: meta.remote_device_id.clone(),
                        channel_id: meta.channel_id.clone(),
                    },
                );
                if let Some(session) = sessions
                    .get(&session_id)
                    .and_then(|entry| entry.session.as_ref())
                    && let Some((path, count)) = session.pending_project_trust()
                {
                    emit(
                        &event_tx,
                        Event::ProjectHooksPending {
                            session_id: session_id.clone(),
                            path,
                            count,
                        },
                    );
                }
                // Switching back to an already-open session: re-emit panel snapshots so the UI resets its panels
                if let Some(entry) = sessions.get(&session_id) {
                    let items = entry.state.todos.lock().expect("todos lock").clone();
                    let tasks = entry.state.task_snapshot();
                    emit(
                        &event_tx,
                        Event::TodoListChanged {
                            session_id: session_id.clone(),
                            items,
                        },
                    );
                    emit(
                        &event_tx,
                        Event::JobListChanged {
                            session_id: session_id.clone(),
                            tasks,
                        },
                    );
                    match super::notifications::sync_notification_mailbox(
                        entry,
                        &store,
                        &session_id,
                    ) {
                        Ok(notifications) => emit(
                            &event_tx,
                            Event::SessionNotificationQueueChanged {
                                session_id: session_id.clone(),
                                notifications,
                            },
                        ),
                        Err(error) => emit(
                            &event_tx,
                            Event::Error {
                                session_id: Some(session_id.clone()),
                                error,
                                fatal: false,
                            },
                        ),
                    }
                    // Re-emit the usage watermark/totals (the composer's capacity chip would otherwise keep stale values after switching sessions)
                    if let Some(session) = &entry.session
                        && let Some(used) = session.run_state.last_total_tokens
                        && let Ok(resolved) = resolve_entry(entry)
                    {
                        let (recent_output, recent_decode_ms) =
                            session.run_state.recent_decode_totals();
                        let recent_ttft_ms = session.run_state.recent_ttft_avg_ms();
                        emit(
                            &event_tx,
                            Event::ContextUsage {
                                session_id: session_id.clone(),
                                used,
                                total: resolved.context_window,
                                cache_read_total: session.run_state.cache_read_total,
                                input_total: session.run_state.input_total,
                                output_total: session.run_state.output_total,
                                steps_total: session.run_state.steps_total,
                                decode_ms_total: session.run_state.decode_ms_total,
                                recent_output,
                                recent_decode_ms,
                                recent_ttft_ms,
                            },
                        );
                        // The composition panel's rows belong to the
                        // same snapshot: recompute them from the loaded
                        // history instead of waiting for the next turn
                        let breakdown = estimate::context_breakdown(
                            &session.agent.history,
                            &session.root_schemas(),
                        );
                        emit(
                            &event_tx,
                            Event::ContextBreakdownChanged {
                                session_id: session_id.clone(),
                                breakdown,
                            },
                        );
                    }
                }
            }
            self.touch_session(&session_id);
            self.replay_loaded_session(&event_tx, session_id.clone());
            self.evict_idle_sessions(&event_tx, Some(&session_id));
            return;
        }
        self.evicted_sessions.remove(&session_id);
        let mut resume_meta = store.lock().expect("store lock").get_session(&session_id);
        if let Some(meta) = resume_meta.as_mut()
            && meta.remote_device_id.is_none()
            && (meta.global || meta.cwd.as_os_str().is_empty())
            && let Some(bot_id) = meta.bot_id.as_deref()
        {
            let maybe_bot = store.lock().expect("store lock").get_bot(bot_id);
            if let Some(bot) = maybe_bot {
                let resolved = crate::bots::resolve_bot_default_cwd(&data_dir, &bot);
                meta.cwd = resolved.clone();
                meta.global = false;
                let _ = store.lock().expect("store lock").update_session(&session_id, |m| {
                    m.cwd = resolved.clone();
                    m.global = false;
                });
            }
        }
        let resume_remote_id = resume_meta
            .as_ref()
            .and_then(|meta| meta.remote_device_id.clone());
        let env = match self.environment_resolver.resolve(resume_remote_id.as_deref()) {
            Ok(env) => env,
            Err(detail) => {
                emit(
                    &event_tx,
                    Event::Error {
                        session_id: Some(session_id),
                        error: CoreError::Internal { detail },
                        fatal: false,
                    },
                );
                return;
            }
        };
        let resume_cwd = resume_meta
            .as_ref()
            .filter(|meta| !meta.global && !meta.cwd.as_os_str().is_empty())
            .map(|meta| meta.cwd.clone())
            .unwrap_or_else(|| {
                if resume_meta.as_ref().is_some_and(|meta| meta.global) {
                    data_dir.clone()
                } else {
                    default_cwd.clone()
                }
            });
        let runtime_cwd = if !env.is_local() {
            &data_dir
        } else {
            &resume_cwd
        };
        let session_runtime = layered_runtime_with_trust_root(
            config.as_ref(),
            &config_path,
            runtime_cwd,
            resume_meta
                .as_ref()
                .and_then(|meta| meta.worktree_repo_root.as_deref()),
            self.credentials.clone(),
            &self.plugins,
        );
        match Session::load_with_env(
            &session_id,
            &sessions_dir,
            pending.clone(),
            pending_questions.clone(),
            store.clone(),
            data_dir.clone(),
            task_notify_tx.clone(),
            &self.plugins,
            session_runtime.clone(),
            env,
        ) {
            Ok((mut session, records)) => {
                session.control_plane = self.control_plane.clone();
                session.title_tasks = self.title_tasks.clone();
                session.state.agents.attach_event_journal(event_tx.clone());
                // Restore persisted mode/model overrides (meta stays current via Set* write-through)
                let meta = store.lock().expect("store lock").get_session(&session_id);
                let selection = meta.as_ref().and_then(meta_to_selection);
                if let Some(meta) = &meta {
                    session.set_permissions(meta.permissions);
                    session.set_plan_mode(meta.plan_enabled);
                }
                let cwd = session.agent.cwd.clone();
                let state = session.state.clone();
                let entry_runtime = session.runtime_config_cloned();
                let plugin_dispatcher = session.plugin_tools.dispatcher();
                let pending: super::PendingMailbox = Arc::new(Mutex::new(Default::default()));
                let last_touched = self.next_touch();
                let sessions = &mut self.sessions;
                sessions.insert(
                    session_id.clone(),
                    SessionEntry {
                        session: Some(session),
                        plugin_dispatcher,
                        state,
                        cwd: cwd.clone(),
                        worktree_repo_root: meta.as_ref().and_then(|m| m.worktree_repo_root.clone()),
                        remote_device_id: meta.as_ref().and_then(|m| m.remote_device_id.clone()),
                        runtime: entry_runtime,
                        cancel: None,
                        active_claim: None,
                        active_run: None,
                        retry: None,
                        model_override: selection.clone(),
                        reasoning_level: meta.as_ref().and_then(|m| m.reasoning_level.clone()),
                        last_permissions: meta.as_ref().map(|m| m.permissions).unwrap_or_default(),
                        pending: pending.clone(),
                        steer_signal: tokio::sync::watch::channel(0).0,
                        notifications: Arc::new(Mutex::new(Default::default())),
                        queue_seq: 0,
                        auto_drain: true,
                        cancel_promote: false,
                        pending_plan: None,
                        steerable: false,
                        mcp_status: None,
                        plugin_surfaces_stale: false,
                        last_touched,
                    },
                );
                // Switching back to an already-open session: re-emit
                // both pending lanes so the UI rebuilds its queue view
                let queue_items = queue_snapshot(&pending);
                emit(
                    &event_tx,
                    Event::QueueChanged {
                        session_id: session_id.clone(),
                        items: queue_items,
                    },
                );
                let steer_items = steer_snapshot(&pending);
                emit(
                    &event_tx,
                    Event::SteerChanged {
                        session_id: session_id.clone(),
                        items: steer_items,
                    },
                );
                let (model, provider_name) = sessions
                    .get(&session_id)
                    .map(model_label)
                    .unwrap_or_default();
                emit(
                    &event_tx,
                    Event::SessionConfigured {
                        session_id: session_id.clone(),
                        cwd,
                        model,
                        provider_name,
                        provider_id: meta.as_ref().and_then(|m| m.provider_id.clone()),
                        model_id: meta.as_ref().and_then(|m| m.model_id.clone()),
                        reasoning_level: meta.as_ref().and_then(|m| m.reasoning_level.clone()),
                        permissions: meta.as_ref().map(|m| m.permissions).unwrap_or_default(),
                        plan_enabled: meta.as_ref().is_some_and(|m| m.plan_enabled),
                        bot_id: meta.as_ref().and_then(|m| m.bot_id.clone()),
                        global: meta.as_ref().is_some_and(|m| m.global),
                        remote_device_id: meta.as_ref().and_then(|m| m.remote_device_id.clone()),
                        channel_id: meta.as_ref().and_then(|m| m.channel_id.clone()),
                    },
                );
                emit(
                    &event_tx,
                    Event::TodoListChanged {
                        session_id: session_id.clone(),
                        items: vec![],
                    },
                );
                emit(
                    &event_tx,
                    Event::JobListChanged {
                        session_id: session_id.clone(),
                        tasks: sessions
                            .get(&session_id)
                            .map(|entry| entry.state.task_snapshot())
                            .unwrap_or_default(),
                    },
                );
                if let Some(entry) = sessions.get_mut(&session_id) {
                    if let Some(session) = entry.session.as_mut() {
                        session.replay(&records, &event_tx);
                        // Untrusted project surfaces: banner once per
                        // session (the SessionStart chain runs at
                        // the first turn with source "resume")
                        if let Some((path, count)) = session.pending_project_trust() {
                            emit(
                                &event_tx,
                                Event::ProjectHooksPending {
                                    session_id: session_id.clone(),
                                    path,
                                    count,
                                },
                            );
                        }
                    }
                    // Persisted pending queue restores into the
                    // entry (steer flags flatten — no turn runs
                    // after a restart), PAUSED: a restart never
                    // auto-continues the head (the interrupted
                    // turn's context is gone; the user resumes
                    // via the banner). Held items flatten into the
                    // queue lane too, so nothing is lost.
                    let restored = restore_pending(&store, &session_id);
                    entry.queue_seq = entry.queue_seq.max(restored_queue_seq(&restored));
                    entry.pending.lock().expect("pending lock").extend(restored);
                    match crate::session::pending::recovered_pending_execution(&store, &session_id)
                    {
                        Ok(Some(message)) => {
                            entry.queue_seq = entry
                                .queue_seq
                                .max(restored_queue_seq(std::slice::from_ref(&message)));
                            let mut pending = entry.pending.lock().expect("pending lock");
                            if !pending.iter().any(|item| item.id == message.id) {
                                pending.push_front(message);
                            }
                        }
                        Ok(None) => {}
                        Err(error) => emit(
                            &event_tx,
                            Event::Error {
                                session_id: Some(session_id.clone()),
                                error,
                                fatal: false,
                            },
                        ),
                    }
                    let has_user_queue = !entry.pending.lock().expect("pending lock").is_empty();
                    if has_user_queue {
                        let items = queue_snapshot(&entry.pending);
                        emit(
                            &event_tx,
                            Event::QueueChanged {
                                session_id: session_id.clone(),
                                items,
                            },
                        );
                    }
                    let notifications = match super::notifications::sync_notification_mailbox(
                        entry,
                        &store,
                        &session_id,
                    ) {
                        Ok(notifications) => notifications,
                        Err(error) => {
                            emit(
                                &event_tx,
                                Event::Error {
                                    session_id: Some(session_id.clone()),
                                    error,
                                    fatal: false,
                                },
                            );
                            Vec::new()
                        }
                    };
                    let has_notifications = !notifications.is_empty();
                    emit(
                        &event_tx,
                        Event::SessionNotificationQueueChanged {
                            session_id: session_id.clone(),
                            notifications,
                        },
                    );
                    if has_user_queue || has_notifications {
                        entry.auto_drain = false;
                        emit(
                            &event_tx,
                            Event::QueueDrainChanged {
                                session_id: session_id.clone(),
                                auto_drain: false,
                                reason: Some(pig_protocol::QueuePauseReason::Restarted),
                            },
                        );
                    }
                }
                // Replay already restored the usage watermark and totals: re-emit context capacity so
                // reopening the app shows it without waiting for the next message (skipped when no model is configured; no window to report)
                if let Some(entry) = sessions.get(&session_id)
                    && let Some(session) = &entry.session
                    && let Some(used) = session.run_state.last_total_tokens
                    && let Ok(resolved) = resolve_entry(entry)
                {
                    let (recent_output, recent_decode_ms) = session.run_state.recent_decode_totals();
                    let recent_ttft_ms = session.run_state.recent_ttft_avg_ms();
                    emit(
                        &event_tx,
                        Event::ContextUsage {
                            session_id: session_id.clone(),
                            used,
                            total: resolved.context_window,
                            cache_read_total: session.run_state.cache_read_total,
                            input_total: session.run_state.input_total,
                            output_total: session.run_state.output_total,
                            steps_total: session.run_state.steps_total,
                            decode_ms_total: session.run_state.decode_ms_total,
                            recent_output,
                            recent_decode_ms,
                            recent_ttft_ms,
                        },
                    );
                    let breakdown = estimate::context_breakdown(
                        &session.agent.history,
                        &session.root_schemas(),
                    );
                    emit(
                        &event_tx,
                        Event::ContextBreakdownChanged {
                            session_id: session_id.clone(),
                            breakdown,
                        },
                    );
                }
                emit(
                    &event_tx,
                    Event::SessionReplayComplete {
                        session_id: session_id.clone(),
                    },
                );
                self.evict_idle_sessions(&event_tx, Some(&session_id));
            }
            Err(error) => emit(
                &event_tx,
                Event::Error {
                    session_id: None,
                    error,
                    fatal: false,
                },
            ),
        }
    }

    pub(super) fn rehydrate_if_evicted(
        &mut self,
        event_tx: &async_channel::Sender<Event>,
        session_id: &str,
    ) {
        if self.sessions.contains_key(session_id) {
            self.touch_session(session_id);
            return;
        }
        if !self.evicted_sessions.contains(session_id) || self.deleted_sessions.contains(session_id)
        {
            return;
        }
        let store = self.store.clone();
        let data_dir = self.data_dir.clone();
        let default_cwd = self.default_cwd.clone();
        let config = self.config.clone();
        let config_path = self.config_path.clone();
        let sessions_dir = self.sessions_dir.clone();
        let pending = self.pending.clone();
        let pending_questions = self.pending_questions.clone();
        let task_notify_tx = self.task_notify_tx.clone();
        let resume_meta = store.lock().expect("store lock").get_session(session_id);
        let resume_remote_id = resume_meta
            .as_ref()
            .and_then(|meta| meta.remote_device_id.clone());
        let Ok(env) = self.environment_resolver.resolve(resume_remote_id.as_deref()) else {
            return;
        };
        let resume_cwd = resume_meta
            .as_ref()
            .filter(|meta| !meta.global && !meta.cwd.as_os_str().is_empty())
            .map(|meta| meta.cwd.clone())
            .unwrap_or_else(|| {
                if resume_meta.as_ref().is_some_and(|meta| meta.global) {
                    data_dir.clone()
                } else {
                    default_cwd.clone()
                }
            });
        let runtime_cwd = if !env.is_local() {
            &data_dir
        } else {
            &resume_cwd
        };
        let session_runtime = layered_runtime_with_trust_root(
            config.as_ref(),
            &config_path,
            runtime_cwd,
            resume_meta
                .as_ref()
                .and_then(|meta| meta.worktree_repo_root.as_deref()),
            self.credentials.clone(),
            &self.plugins,
        );
        let Ok((mut session, records)) = Session::load_with_env(
            session_id,
            &sessions_dir,
            pending,
            pending_questions,
            store.clone(),
            data_dir,
            task_notify_tx,
            &self.plugins,
            session_runtime,
            env,
        ) else {
            return;
        };
        session.control_plane = self.control_plane.clone();
        session.title_tasks = self.title_tasks.clone();
        session.state.agents.attach_event_journal(event_tx.clone());
        let meta = store.lock().expect("store lock").get_session(session_id);
        let selection = meta.as_ref().and_then(meta_to_selection);
        if let Some(meta) = &meta {
            session.set_permissions(meta.permissions);
            session.set_plan_mode(meta.plan_enabled);
        }
        session.restore_state_from_records(&records);
        let cwd = session.agent.cwd.clone();
        let state = session.state.clone();
        let entry_runtime = session.runtime_config_cloned();
        let plugin_dispatcher = session.plugin_tools.dispatcher();
        let pending_mailbox: super::PendingMailbox = Arc::new(Mutex::new(Default::default()));
        let restored = restore_pending(&store, session_id);
        let queue_seq = restored_queue_seq(&restored);
        pending_mailbox
            .lock()
            .expect("pending lock")
            .extend(restored);
        let last_touched = self.next_touch();
        self.evicted_sessions.remove(session_id);
        self.sessions.insert(
            session_id.to_string(),
            SessionEntry {
                session: Some(session),
                plugin_dispatcher,
                state,
                cwd,
                worktree_repo_root: meta.as_ref().and_then(|m| m.worktree_repo_root.clone()),
                remote_device_id: meta.as_ref().and_then(|m| m.remote_device_id.clone()),
                runtime: entry_runtime,
                cancel: None,
                active_claim: None,
                active_run: None,
                retry: None,
                model_override: selection,
                reasoning_level: meta.as_ref().and_then(|m| m.reasoning_level.clone()),
                last_permissions: meta.as_ref().map(|m| m.permissions).unwrap_or_default(),
                pending: pending_mailbox,
                steer_signal: tokio::sync::watch::channel(0).0,
                notifications: Arc::new(Mutex::new(Default::default())),
                queue_seq,
                auto_drain: true,
                cancel_promote: false,
                pending_plan: None,
                steerable: false,
                mcp_status: None,
                plugin_surfaces_stale: false,
                last_touched,
            },
        );
        self.evict_idle_sessions(event_tx, Some(session_id));
    }
    pub(super) fn list_bots(&mut self, event_tx: async_channel::Sender<Event>) {
        let bots = self.store.lock().expect("store lock").list_bots();
        emit(&event_tx, Event::BotList { bots });
    }

    pub(super) fn upsert_bot(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        bot: pig_protocol::BotProfile,
    ) {
        let result = self.store.lock().expect("store lock").upsert_bot(&bot);
        match result {
            Ok(saved) => {
                crate::memory::ensure_bot_initialized(&self.data_dir, &saved.bot_id);
                crate::bots::ensure_bot_workspaces(&self.data_dir, &saved.bot_id);
                // Refresh live sessions bound to this bot so capability/persona/workspace edits take effect cleanly.
                for entry in self.sessions.values_mut() {
                    if let Some(session) = entry.session.as_mut()
                        && session.bot_id() == Some(saved.bot_id.as_str())
                    {
                        session.bot = Some(saved.clone());
                        let bot_rw_roots = if !session.global && session.state.env.is_local() {
                            crate::bots::bot_extra_rw_roots(&self.data_dir, &saved)
                        } else {
                            Vec::new()
                        };
                        let mem_roots = session.state.memory_rw_roots.clone();
                        session.state.set_rw_roots(mem_roots, bot_rw_roots);
                        session.prompt_text = None;
                        session.prompt_skills_state = None;
                        session.reset_mcp();
                    }
                }
                emit(&event_tx, Event::BotUpdated { bot: saved });
                let bots = self.store.lock().expect("store lock").list_bots();
                emit(&event_tx, Event::BotList { bots });
            }
            Err(detail) => emit(
                &event_tx,
                Event::Error {
                    session_id: None,
                    error: CoreError::Internal { detail },
                    fatal: false,
                },
            ),
        }
    }

    pub(super) fn delete_bot(&mut self, event_tx: async_channel::Sender<Event>, bot_id: String) {
        let result = self.store.lock().expect("store lock").delete_bot(&bot_id);
        match result {
            Ok(true) => {
                let bot_dir = self.data_dir.join("bots").join(&bot_id);
                let _ = std::fs::remove_dir_all(&bot_dir);
                emit(&event_tx, Event::BotDeleted { bot_id });
                let bots = self.store.lock().expect("store lock").list_bots();
                emit(&event_tx, Event::BotList { bots });
            }
            Ok(false) => {
                let bots = self.store.lock().expect("store lock").list_bots();
                emit(&event_tx, Event::BotList { bots });
            }
            Err(detail) => emit(
                &event_tx,
                Event::Error {
                    session_id: None,
                    error: CoreError::Internal { detail },
                    fatal: false,
                },
            ),
        }
    }

    pub(super) fn bind_session_workspace(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        session_id: String,
        cwd: Option<PathBuf>,
        remote_device_id: Option<String>,
    ) {
        let remote_device_id = if cwd.is_none() {
            None
        } else {
            remote_device_id
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty())
        };
        let env = match self.environment_resolver.resolve(remote_device_id.as_deref()) {
            Ok(env) => env,
            Err(detail) => {
                emit(
                    &event_tx,
                    Event::Error {
                        session_id: Some(session_id),
                        error: CoreError::Internal { detail },
                        fatal: false,
                    },
                );
                return;
            }
        };
        let normalized = cwd.map(|path| {
            pig_utils::paths::normalize_workspace_path_for(&path, remote_device_id.as_deref())
        });
        let fallback_bot_cwd = if normalized.is_none() {
            let store = self.store.lock().expect("store lock");
            store
                .get_session(&session_id)
                .and_then(|meta| meta.bot_id)
                .and_then(|bot_id| store.get_bot(&bot_id))
                .map(|bot| crate::bots::resolve_bot_default_cwd(&self.data_dir, &bot))
        } else {
            None
        };
        let effective_bound = normalized.clone().or(fallback_bot_cwd);
        let updated = {
            let store = self.store.lock().expect("store lock");
            store.update_session(&session_id, |meta| {
                if let Some(path) = &effective_bound {
                    meta.cwd = path.clone();
                    meta.global = false;
                    meta.remote_device_id = if normalized.is_some() {
                        remote_device_id.clone()
                    } else {
                        None
                    };
                } else {
                    meta.cwd = PathBuf::new();
                    meta.global = true;
                    meta.remote_device_id = None;
                }
                meta.updated_at = now_secs();
            });
            if let Some(path) = &normalized {
                store.add_workspace_for(path, remote_device_id.as_deref());
            }
            store.get_session(&session_id)
        };
        let Some(meta) = updated else {
            emit(
                &event_tx,
                Event::Error {
                    session_id: Some(session_id),
                    error: CoreError::SessionNotFoundOpen,
                    fatal: false,
                },
            );
            return;
        };
        let runtime_cwd = if meta.global || !env.is_local() {
            &self.data_dir
        } else {
            &meta.cwd
        };
        let session_runtime = layered_runtime(
            self.config.as_ref(),
            &self.config_path,
            runtime_cwd,
            self.credentials.clone(),
            &self.plugins,
        );
        if let Some(entry) = self.sessions.get_mut(&session_id) {
            entry.cwd = meta.cwd.clone();
            entry.worktree_repo_root = meta.worktree_repo_root.clone();
            entry.remote_device_id = meta.remote_device_id.clone();
            entry.runtime = session_runtime.clone();
            entry.mcp_status = None;
            if let Some(session) = entry.session.as_mut() {
                session.rebind_workspace(effective_bound.clone(), session_runtime, env);
            }
        }
        let (model, provider_name) = self
            .sessions
            .get(&session_id)
            .map(model_label)
            .unwrap_or_default();
        emit(
            &event_tx,
            Event::SessionConfigured {
                session_id: session_id.clone(),
                cwd: meta.cwd.clone(),
                model,
                provider_name,
                provider_id: meta.provider_id.clone(),
                model_id: meta.model_id.clone(),
                reasoning_level: meta.reasoning_level.clone(),
                permissions: meta.permissions,
                plan_enabled: meta.plan_enabled,
                bot_id: meta.bot_id.clone(),
                global: meta.global,
                remote_device_id: meta.remote_device_id.clone(),
                channel_id: meta.channel_id.clone(),
            },
        );
        emit(
            &event_tx,
            Event::SessionList {
                sessions: self.store.lock().expect("store lock").sorted_sessions(),
            },
        );
        emit(
            &event_tx,
            Event::WorkspaceList {
                workspaces: self.store.lock().expect("store lock").workspaces(),
            },
        );
    }

    pub(super) fn list_workspaces(&mut self, event_tx: async_channel::Sender<Event>) {
        let store = self.store.clone();
        emit(
            &event_tx,
            Event::WorkspaceList {
                workspaces: store.lock().expect("store lock").workspaces(),
            },
        );
    }
    pub(super) fn add_workspace(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        path: PathBuf,
        remote_device_id: Option<String>,
    ) {
        let store = self.store.clone();
        let remote = remote_device_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
        let path = pig_utils::paths::normalize_workspace_path_for(&path, remote.as_deref());
        store
            .lock()
            .expect("store lock")
            .add_workspace_for(&path, remote.as_deref());
        emit(
            &event_tx,
            Event::WorkspaceList {
                workspaces: store.lock().expect("store lock").workspaces(),
            },
        );
    }
    pub(super) fn remove_workspace(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        path: PathBuf,
        remote_device_id: Option<String>,
    ) {
        let store = self.store.clone();
        let remote = remote_device_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
        let path = pig_utils::paths::normalize_workspace_path_for(&path, remote.as_deref());
        store
            .lock()
            .expect("store lock")
            .hide_workspace_for(&path, remote.as_deref());
        emit(
            &event_tx,
            Event::WorkspaceList {
                workspaces: store.lock().expect("store lock").workspaces(),
            },
        );
    }
    pub(super) fn rename_workspace(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        path: PathBuf,
        alias: Option<String>,
        remote_device_id: Option<String>,
    ) {
        let store = self.store.clone();
        let remote = remote_device_id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
        let path = pig_utils::paths::normalize_workspace_path_for(&path, remote.as_deref());
        store
            .lock()
            .expect("store lock")
            .rename_workspace_for(&path, remote.as_deref(), alias);
        emit(
            &event_tx,
            Event::WorkspaceList {
                workspaces: store.lock().expect("store lock").workspaces(),
            },
        );
    }
    pub(super) fn list_sessions(&mut self, event_tx: async_channel::Sender<Event>) {
        let store = self.store.clone();
        emit(
            &event_tx,
            Event::SessionList {
                sessions: store.lock().expect("store lock").sorted_sessions(),
            },
        );
    }
    pub(super) fn update_session_meta(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        session_id: String,
        pinned: Option<bool>,
        archived: Option<bool>,
        title: Option<String>,
    ) {
        let store = self.store.clone();
        store
            .lock()
            .expect("store lock")
            .update_session(&session_id, |meta| {
                if let Some(pinned) = pinned {
                    meta.pinned = pinned;
                }
                if let Some(archived) = archived {
                    meta.archived = archived;
                }
                if let Some(title) = &title {
                    meta.title = title.clone();
                    // Manual rename: auto-naming never overrides it afterwards
                    meta.title_source = pig_protocol::TitleSource::Custom;
                }
                meta.updated_at = now_secs();
            });
        if title.is_some() {
            self.title_tasks.cancel(&session_id);
        }
        emit(
            &event_tx,
            Event::SessionList {
                sessions: store.lock().expect("store lock").sorted_sessions(),
            },
        );
    }
    pub(super) fn regenerate_title(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        session_id: String,
    ) {
        let Some(meta) = self
            .store
            .lock()
            .expect("store lock")
            .get_session(&session_id)
        else {
            return;
        };
        let rollout_path = self.sessions_dir.join(format!("{session_id}.jsonl"));
        let turns = collect_rollout_title_turns(&rollout_path, MAX_TITLE_TURNS);
        if turns.is_empty() {
            return;
        }
        let resolved = if let Some(entry) = self.sessions.get(&session_id) {
            super::entry::resolve_entry(entry)
        } else {
            let runtime_cwd = if meta.global || meta.remote_device_id.is_some() {
                &self.data_dir
            } else {
                &meta.cwd
            };
            let runtime = super::runtime::layered_runtime_with_trust_root(
                self.config.as_ref(),
                &self.config_path,
                runtime_cwd,
                meta.worktree_repo_root.as_deref(),
                self.credentials.clone(),
                &self.plugins,
            );
            let selection = meta_to_selection(&meta);
            resolve_runtime_model(runtime.as_deref(), selection.as_ref(), None)
        };
        let resolved = match resolved {
            Ok(model) => model,
            Err(error) => {
                emit(
                    &event_tx,
                    Event::Error {
                        session_id: Some(session_id),
                        error,
                        fatal: false,
                    },
                );
                return;
            }
        };
        spawn_title_generation(
            &self.store,
            &self.title_tasks,
            &session_id,
            TitleInput::Conversation(turns),
            &resolved,
            true,
            &event_tx,
        );
    }
    pub(super) fn delete_session(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        session_id: String,
    ) {
        self.title_tasks.cancel(&session_id);
        if let Err(error) = self
            .store
            .lock()
            .expect("store lock")
            .request_session_deletion(&session_id)
        {
            emit(
                &event_tx,
                Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: false,
                },
            );
            return;
        }
        let pending = self.pending.clone();
        let pending_questions = self.pending_questions.clone();
        let turn_in_flight = self
            .sessions
            .get(&session_id)
            .is_some_and(|entry| entry.session.is_none());
        let removed = self.sessions.remove(&session_id).map(|entry| {
            if let Some(cancel) = &entry.cancel {
                cancel.cancel();
            }
            entry
        });
        super::reject_session_approvals(&pending, &session_id);
        super::drop_session_questions(&pending_questions, &session_id);
        self.deleted_sessions.insert(session_id.clone());
        self.evicted_sessions.remove(&session_id);
        self.pending_replays.retain(|id| id != &session_id);
        let pending_already = self.pending_deletions.contains_key(&session_id);
        self.pending_deletions
            .entry(session_id.clone())
            .or_insert(super::PendingDeletion {
                executions_idle: false,
                tasks_idle: removed.is_none(),
                turn_finished: !turn_in_flight,
            });
        if let Some(entry) = removed {
            let registry = entry.state.agents.clone();
            let deletion_tx = self.deletion_tx.clone();
            let deletion_events = event_tx.clone();
            let id = session_id.clone();
            let task_tx = deletion_tx.clone();
            let task_events = deletion_events.clone();
            let task_id = id.clone();
            tokio::spawn(async move {
                stop_session_jobs_until_idle(entry, task_events).await;
                let _ = task_tx
                    .send(super::DeletionProgress::TasksIdle(task_id))
                    .await;
            });
            tokio::spawn(async move {
                if tokio::time::timeout(super::SESSION_DELETE_GRACE, registry.wait_for_idle())
                    .await
                    .is_err()
                {
                    super::emit(
                        &deletion_events,
                        Event::Error {
                            session_id: Some(id.clone()),
                            error: CoreError::JobStore {
                                detail: "Timed out waiting for Agent executions to stop; deletion remains pending and no data was removed".to_string(),
                            },
                            fatal: false,
                        },
                    );
                }
                registry.wait_for_idle().await;
                let _ = deletion_tx
                    .send(super::DeletionProgress::ExecutionsIdle(id))
                    .await;
            });
        } else if !pending_already
            && let Some(deletion) = self.pending_deletions.get_mut(&session_id)
        {
            deletion.executions_idle = true;
        }
        self.finish_delete_if_idle(event_tx, session_id);
    }

    pub(super) fn finish_delete_if_idle(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        session_id: String,
    ) {
        let ready = self
            .pending_deletions
            .get(&session_id)
            .is_some_and(|deletion| {
                deletion.executions_idle && deletion.tasks_idle && deletion.turn_finished
            });
        if !ready {
            return;
        }
        if let Err(detail) = delete_session_artifacts(&self.sessions_dir, &session_id, true) {
            emit(
                &event_tx,
                Event::Error {
                    session_id: Some(session_id),
                    error: CoreError::JobStore { detail },
                    fatal: false,
                },
            );
            return;
        }
        if let Err(error) = self
            .store
            .lock()
            .expect("store lock")
            .delete_session_checked(&session_id)
        {
            emit(
                &event_tx,
                Event::Error {
                    session_id: Some(session_id),
                    error,
                    fatal: false,
                },
            );
            return;
        }
        let owned_worktrees = self
            .store
            .lock()
            .expect("store lock")
            .list_worktrees_for_session(&session_id);
        for wt in owned_worktrees {
            let status = crate::worktree::inspect_worktree(&wt);
            if !status.exists || (status.dirty_files == 0 && status.merged_into_base) {
                if crate::worktree::discard_worktree(&wt, true).is_ok() {
                    let _ = self
                        .store
                        .lock()
                        .expect("store lock")
                        .delete_worktree(&wt.id);
                    continue;
                }
            }
            let _ = self
                .store
                .lock()
                .expect("store lock")
                .detach_worktree_session(&wt.id);
        }
        self.pending_deletions.remove(&session_id);
        emit(
            &event_tx,
            Event::SessionList {
                sessions: self.store.lock().expect("store lock").sorted_sessions(),
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn append_expert_turn(
        &mut self,
        event_tx: async_channel::Sender<Event>,
        session_id: String,
        bot_id: String,
        bot_name: String,
        model: Option<String>,
        user_prompt: String,
        files: Vec<String>,
        reply_text: String,
    ) {
        if self.deleted_sessions.contains(&session_id) {
            return;
        }
        let sent_at_ms = crate::model_io::now_ms();
        let record = RolloutRecord::ExpertTurn {
            bot_id: bot_id.clone(),
            bot_name: bot_name.clone(),
            model: model.clone(),
            user_prompt: user_prompt.clone(),
            files: files.clone(),
            reply_text: reply_text.clone(),
            sent_at_ms,
        };
        if let Some(entry) = self.sessions.get_mut(&session_id)
            && let Some(session) = entry.session.as_mut()
        {
            session.record(&record);
            session.sync_rollout();
            // Append-only writeback preserves the main session's system prompt
            // prefix (and Prompt Cache) while making the expert consultation
            // visible to subsequent project coding turns.
            session
                .agent
                .history
                .push(pig_provider::ChatMsg::user(format!(
                    "@{bot_name} {user_prompt}"
                )));
            session.agent.history.push(pig_provider::ChatMsg::assistant(
                format!("[{bot_name}]: {reply_text}"),
                Vec::new(),
                None,
            ));
        } else if let Ok(mut rollout) = crate::rollout::Rollout::open_append(&self.sessions_dir, &session_id) {
            let _ = rollout.append(&record);
            let _ = rollout.sync();
        }
        {
            let store = self.store.lock().expect("store lock");
            if let Some(mut meta) = store.get_session(&session_id) {
                meta.updated_at = now_secs();
                let _ = store.upsert_session(&meta);
            }
        }
        emit(
            &event_tx,
            Event::ExpertTurnAppended {
                session_id,
                bot_id,
                bot_name,
                model,
                user_prompt,
                files,
                reply_text,
                sent_at_ms,
            },
        );
    }
}

pub(super) fn delete_session_artifacts(
    sessions_dir: &std::path::Path,
    session_id: &str,
    include_rollout: bool,
) -> Result<(), String> {
    let mut components = std::path::Path::new(session_id).components();
    let plain_id = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    if !plain_id {
        return Err(format!(
            "Invalid session id for artifact cleanup: {session_id}"
        ));
    }
    let directories = vec![
        sessions_dir.join(session_id).join("tool-results"),
        pig_utils::paths::media_dir(sessions_dir, session_id),
        crate::agent::agents_dir(sessions_dir, session_id),
    ];
    let mut failures = Vec::new();
    if let Some(data_dir) = sessions_dir.parent() {
        let worktrees = data_dir.join("worktrees").join(session_id);
        if let Err(error) = crate::agent::remove_session_worktrees(&worktrees) {
            failures.push(error);
        }
    }
    for path in directories {
        if let Err(error) = std::fs::remove_dir_all(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            failures.push(format!("Failed to remove {}: {error}", path.display()));
        }
    }
    if include_rollout {
        let path = sessions_dir.join(format!("{session_id}.jsonl"));
        if let Err(error) = std::fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            failures.push(format!("Failed to remove {}: {error}", path.display()));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_cleanup_reports_failures_and_can_be_retried() {
        let root = std::env::temp_dir().join(format!(
            "pig-delete-artifacts-{}-{}",
            std::process::id(),
            crate::model_io::now_ms()
        ));
        let sessions = root.join("sessions");
        std::fs::create_dir_all(&sessions).expect("sessions");
        let media = pig_utils::paths::media_dir(&sessions, "s1");
        std::fs::write(&media, "not a directory").expect("blocking file");
        let error = delete_session_artifacts(&sessions, "s1", false).expect_err("cleanup error");
        assert!(error.contains("Failed to remove"), "{error}");
        std::fs::remove_file(&media).expect("remove blocker");
        delete_session_artifacts(&sessions, "s1", false).expect("retry cleanup");
        assert!(delete_session_artifacts(&sessions, "../s1", false).is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
