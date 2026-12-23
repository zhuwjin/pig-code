use pig_protocol::{
    CoreError, PluginAction, PluginActionResult, PluginGitReadRequest, PluginPackageSource,
    PluginScope, PluginWorkspaceFileReadRequest, SkillAction,
};

use super::{Manager, emit};
use crate::plugins::{self, SessionServices};

impl Manager {
    fn emit_plugin_snapshot(
        &self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        snapshot: pig_protocol::PluginSnapshot,
    ) {
        let credentials = self.credentials.clone();
        let ids: Vec<_> = snapshot
            .packages
            .iter()
            .flat_map(|package| {
                package
                    .contributions
                    .credentials
                    .iter()
                    .filter_map(|declaration| match declaration {
                        pig_protocol::PluginCredentialDeclaration::Owned { id, .. } => {
                            Some(crate::credentials::CredentialId::plugin(&package.id, id))
                        }
                        pig_protocol::PluginCredentialDeclaration::Provider { .. } => None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        tokio::spawn(async move {
            for id in ids {
                let _ = credentials.get(id).await;
            }
            emit(&event_tx, pig_protocol::Event::PluginSnapshot { snapshot });
        });
    }

    pub(super) fn sync_plugins(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        sources: Vec<PluginPackageSource>,
    ) {
        let snapshot = self
            .plugins
            .lock()
            .expect("plugin registry lock")
            .sync(sources);
        self.refresh_session_plugin_surfaces();
        self.emit_plugin_snapshot(event_tx, snapshot);
    }

    /// Re-resolve every session's plugin-provided surfaces after the registry
    /// changed. A session owned by a turn is marked stale and refreshed at its
    /// wrap-up (dropping a live MCP manager mid-turn would break the running
    /// child's tool calls).
    fn refresh_session_plugin_surfaces(&mut self) {
        let config = self.config.clone();
        let config_path = self.config_path.clone();
        let credentials = self.credentials.clone();
        let plugins = self.plugins.clone();
        for entry in self.sessions.values_mut() {
            // Provider contributions are resolved into the runtime, not into
            // the persisted config: rebuilding keeps a plugin that was just
            // enabled/updated selectable by the next turn.
            let runtime = super::runtime::layered_runtime_with_trust_root(
                config.as_ref(),
                &config_path,
                &entry.cwd,
                entry.worktree_repo_root.as_deref(),
                credentials.clone(),
                &plugins,
            );
            entry.runtime = runtime.clone();
            if entry.session.is_some() {
                if let Some(session) = entry.session.as_mut() {
                    session.set_runtime(runtime);
                    session.refresh_plugin_surfaces();
                }
                entry.mcp_status = None;
            } else {
                entry.plugin_surfaces_stale = true;
            }
        }
    }

    pub(super) fn sync_plugin_runtime_contributions(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request: pig_protocol::PluginRuntimeContributionRequest,
    ) {
        let pig_protocol::PluginRuntimeContributionRequest {
            request_id,
            package,
            digest,
            epoch,
            generation,
            contributions,
        } = request;
        let result = self
            .plugins
            .lock()
            .expect("plugin registry lock")
            .sync_runtime_contributions(&package, &digest, epoch, generation, contributions);
        match result {
            Ok(snapshot) => {
                self.refresh_session_plugin_surfaces();
                self.emit_plugin_snapshot(event_tx.clone(), snapshot.clone());
                emit(
                    &event_tx,
                    pig_protocol::Event::PluginRuntimeContributionCommitted {
                        request_id,
                        epoch,
                        snapshot,
                    },
                );
            }
            Err(error) => {
                self.plugin_action_result(&event_tx, request_id, package, digest, Err(error), false)
            }
        }
    }

    pub(super) fn refresh_plugin_marketplace(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
    ) {
        tokio::spawn(async move {
            let result = plugins::fetch_catalog(plugins::DEFAULT_MARKETPLACE_INDEX_URL).await;
            emit(
                &event_tx,
                pig_protocol::Event::PluginMarketplaceCatalog { result },
            );
        });
    }

    pub(super) fn install_marketplace_plugin(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        package: pig_protocol::PluginMarketplacePackage,
    ) {
        let data_dir = self.data_dir.clone();
        tokio::spawn(async move {
            let result = plugins::download_signed_package(
                &data_dir,
                plugins::DEFAULT_MARKETPLACE_INDEX_URL,
                &package,
            )
            .await
            .map(|download| pig_protocol::PluginMarketplaceInstall {
                package: download.package,
                digest: download.digest,
            });
            emit(
                &event_tx,
                pig_protocol::Event::PluginMarketplaceInstall { result },
            );
        });
    }

    pub(super) fn set_plugin_enabled(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        package: String,
        digest: String,
        enabled: bool,
    ) {
        let result = self
            .plugins
            .lock()
            .expect("plugin registry lock")
            .set_enabled(&package, &digest, enabled);
        match result {
            Ok(snapshot) => {
                self.refresh_session_plugin_surfaces();
                self.emit_plugin_snapshot(event_tx, snapshot)
            }
            Err(error) => self.plugin_action_result(
                &event_tx,
                String::new(),
                package,
                digest,
                Err(error),
                false,
            ),
        }
    }

    pub(super) fn finish_plugin_update(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        package: String,
        digest: String,
        commit: bool,
    ) {
        let result = if commit {
            self.plugins
                .lock()
                .expect("plugin registry lock")
                .commit_update(&package, &digest)
        } else {
            self.plugins
                .lock()
                .expect("plugin registry lock")
                .cancel_update(&package, &digest)
        };
        match result {
            Ok(snapshot) => {
                self.refresh_session_plugin_surfaces();
                self.emit_plugin_snapshot(event_tx, snapshot)
            }
            Err(error) => self.plugin_action_result(
                &event_tx,
                String::new(),
                package,
                digest,
                Err(error),
                false,
            ),
        }
    }

    pub(super) fn query_plugin(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        scope: PluginScope,
        session_id: Option<String>,
    ) {
        let (capability, target) = match (&scope, &session_id) {
            (_, Some(session_id)) => ("session.read", session_id.clone()),
            (PluginScope::Project { workspace }, None) => {
                ("workspace.read", workspace.to_string_lossy().into_owned())
            }
            (PluginScope::User, None) => ("workspace.read", "*".to_owned()),
        };
        let authorized = self
            .plugins
            .lock()
            .expect("plugin registry lock")
            .authorize_named(&package, &digest, capability, &target, self.config.as_ref());
        let session_cwd = session_id
            .as_deref()
            .and_then(|id| self.sessions.get(id).map(|entry| entry.cwd.clone()));
        let result = authorized.and_then(|()| {
            if !session_scope_permitted(&scope, session_cwd.as_deref()) {
                return Err(CoreError::PluginPermission {
                    detail: "a project plugin cannot read a session from another workspace".into(),
                });
            }
            self.plugin_services(scope, session_id)
        });
        emit(
            &event_tx,
            pig_protocol::Event::PluginServices {
                request_id,
                package,
                digest,
                result,
            },
        );
    }

    pub(super) fn query_skills(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        scope: PluginScope,
        session_id: Option<String>,
    ) {
        let result = self
            .validate_host_skill_scope(&scope, false)
            .and_then(|()| self.plugin_services(scope, session_id));
        emit(
            &event_tx,
            pig_protocol::Event::SkillsSnapshot { request_id, result },
        );
    }

    pub(super) fn manage_skill(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        action: SkillAction,
    ) {
        let scope = match &action {
            SkillAction::Create { scope, .. }
            | SkillAction::Update { scope, .. }
            | SkillAction::Delete { scope, .. }
            | SkillAction::SetEnabled { scope, .. } => scope.clone(),
        };
        let result = self
            .validate_host_skill_scope(&scope, true)
            .and_then(|()| match action {
                SkillAction::Create {
                    scope,
                    dir_name,
                    markdown,
                } => self.execute_plugin_action(
                    "",
                    "",
                    PluginAction::CreateSkill {
                        scope,
                        dir_name,
                        markdown,
                    },
                    None,
                    &event_tx,
                ),
                SkillAction::Update {
                    scope,
                    dir_name,
                    markdown,
                } => self.execute_plugin_action(
                    "",
                    "",
                    PluginAction::UpdateSkill {
                        scope,
                        dir_name,
                        markdown,
                    },
                    None,
                    &event_tx,
                ),
                SkillAction::Delete { scope, dir_name } => self.execute_plugin_action(
                    "",
                    "",
                    PluginAction::DeleteSkill { scope, dir_name },
                    None,
                    &event_tx,
                ),
                SkillAction::SetEnabled {
                    scope,
                    path,
                    enabled,
                } => {
                    let scoped_workspaces: Vec<std::path::PathBuf> = match &scope {
                        PluginScope::User => Vec::new(),
                        PluginScope::Project { workspace } => vec![workspace.clone()],
                    };
                    plugins::set_skill_enabled(
                        &self.data_dir,
                        &self.plugins,
                        &path,
                        enabled,
                        &scoped_workspaces,
                        self.config.as_ref(),
                    )
                    .map(|()| serde_json::Value::Null)
                }
            })
            .and_then(|_| {
                self.refresh_session_plugin_surfaces();
                self.plugin_services(scope, None)
            });
        emit(
            &event_tx,
            pig_protocol::Event::SkillActionResult { request_id, result },
        );
    }

    fn validate_host_skill_scope(
        &self,
        scope: &PluginScope,
        require_trust: bool,
    ) -> Result<(), CoreError> {
        let PluginScope::Project { workspace } = scope else {
            return Ok(());
        };
        if !workspace.is_absolute() {
            return Err(CoreError::PluginPermission {
                detail: "project skills require an absolute workspace".into(),
            });
        }
        let known_from_history = {
            let store = self.store.lock().expect("store lock");
            store
                .workspaces()
                .into_iter()
                .any(|entry| crate::config::same_local_workspace(&entry.path, workspace))
                || store.sorted_sessions().into_iter().any(|session| {
                    !session.global
                        && session.bot_id.is_none()
                        && crate::config::same_local_workspace(
                            session
                                .worktree_repo_root
                                .as_deref()
                                .unwrap_or(&session.cwd),
                            workspace,
                        )
                })
        };
        let known = known_from_history
            || self.sessions.values().any(|entry| {
                entry.remote_device_id.is_none()
                    && crate::config::same_local_workspace(
                        entry.worktree_repo_root.as_deref().unwrap_or(&entry.cwd),
                        workspace,
                    )
            });
        if !known {
            return Err(CoreError::PluginPermission {
                detail: "project skills require a known workspace".into(),
            });
        }
        if require_trust
            && !crate::config::WorkspaceTrust::for_config(self.config.as_ref(), workspace)
                .admits(workspace)
        {
            return Err(CoreError::PluginPermission {
                detail: "the project workspace is not trusted".into(),
            });
        }
        Ok(())
    }

    pub(super) fn plugin_git_read(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        session_id: String,
        request: PluginGitReadRequest,
    ) {
        match self.plugin_read_workspace(&package, &digest, &session_id, "git.read") {
            Ok(cwd) => {
                let event_tx = event_tx.clone();
                tokio::spawn(async move {
                    let result = tokio::task::spawn_blocking(move || git_read(&cwd, request))
                        .await
                        .map_err(|error| CoreError::Internal {
                            detail: error.to_string(),
                        })
                        .and_then(|result| result);
                    emit(
                        &event_tx,
                        pig_protocol::Event::PluginServiceValue {
                            request_id,
                            package,
                            digest,
                            result,
                        },
                    );
                });
            }
            Err(error) => emit(
                &event_tx,
                pig_protocol::Event::PluginServiceValue {
                    request_id,
                    package,
                    digest,
                    result: Err(error),
                },
            ),
        }
    }

    pub(super) fn plugin_workspace_file_read(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        session_id: String,
        request: PluginWorkspaceFileReadRequest,
    ) {
        match self.plugin_read_workspace(&package, &digest, &session_id, "files.read") {
            Ok(cwd) => {
                let event_tx = event_tx.clone();
                tokio::spawn(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        crate::plugins::workspace::read_workspace_file(&cwd, &request)
                    })
                    .await
                    .map_err(|error| CoreError::Internal {
                        detail: error.to_string(),
                    })
                    .and_then(|result| result);
                    emit(
                        &event_tx,
                        pig_protocol::Event::PluginServiceValue {
                            request_id,
                            package,
                            digest,
                            result,
                        },
                    );
                });
            }
            Err(error) => emit(
                &event_tx,
                pig_protocol::Event::PluginServiceValue {
                    request_id,
                    package,
                    digest,
                    result: Err(error),
                },
            ),
        }
    }

    /// Authorize a read-only workspace service and return the session's cwd.
    /// The session id is the capability target; a project package may only read
    /// sessions inside its own workspace.
    fn plugin_read_workspace(
        &self,
        package: &str,
        digest: &str,
        session_id: &str,
        capability: &str,
    ) -> Result<std::path::PathBuf, CoreError> {
        let package_info = self.plugin_scope(package, digest)?;
        let cwd = self
            .sessions
            .get(session_id)
            .map(|entry| entry.cwd.clone())
            .ok_or(CoreError::SessionNotFound)?;
        super::plugin_sessions::ensure_cwd_in_package(&package_info, &cwd)?;
        self.plugins
            .lock()
            .expect("plugin registry lock")
            .authorize_named(
                package,
                digest,
                capability,
                session_id,
                self.config.as_ref(),
            )?;
        Ok(cwd)
    }

    pub(super) fn plugin_action(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        action: PluginAction,
        session_id: Option<String>,
    ) {
        let refresh_views = matches!(action, PluginAction::WriteConfig { .. });
        let authorized = self
            .plugins
            .lock()
            .expect("plugin registry lock")
            .authorize(&package, &digest, &action, self.config.as_ref());
        let result = authorized.and_then(|()| {
            self.execute_plugin_action(&package, &digest, action, session_id, &event_tx)
        });
        let refresh_views = refresh_views && result.is_ok();
        self.plugin_action_result(
            &event_tx,
            request_id,
            package,
            digest,
            result,
            refresh_views,
        );
    }

    fn execute_plugin_action(
        &mut self,
        package: &str,
        digest: &str,
        action: PluginAction,
        session_id: Option<String>,
        event_tx: &async_channel::Sender<pig_protocol::Event>,
    ) -> Result<serde_json::Value, CoreError> {
        match action {
            PluginAction::OpenPage { page_id } => Ok(serde_json::json!({ "page_id": page_id })),
            PluginAction::Refresh => self
                .plugin_services(PluginScope::User, session_id)
                .and_then(json),
            PluginAction::CreateSkill {
                scope,
                dir_name,
                markdown,
            } => plugins::save_skill(&self.data_dir, &scope, &dir_name, &markdown, true)
                .map(|()| serde_json::Value::Null),
            PluginAction::UpdateSkill {
                scope,
                dir_name,
                markdown,
            } => plugins::save_skill(&self.data_dir, &scope, &dir_name, &markdown, false)
                .map(|()| serde_json::Value::Null),
            PluginAction::DeleteSkill { scope, dir_name } => {
                plugins::delete_skill(&self.data_dir, &scope, &dir_name)
                    .map(|()| serde_json::Value::Null)
            }
            PluginAction::SetSkillEnabled { path, enabled } => {
                let mut workspaces: Vec<_> = {
                    let store = self.store.lock().expect("store lock");
                    let mut paths: Vec<_> = store
                        .workspaces()
                        .into_iter()
                        .map(|workspace| workspace.path)
                        .collect();
                    paths.extend(store.sorted_sessions().into_iter().filter_map(|session| {
                        (!session.global && session.bot_id.is_none()).then(|| {
                            session
                                .worktree_repo_root
                                .unwrap_or(session.cwd)
                        })
                    }));
                    paths
                };
                workspaces.extend(self.sessions.values().filter_map(|entry| {
                    entry.remote_device_id.is_none().then(|| {
                        entry
                            .worktree_repo_root
                            .clone()
                            .unwrap_or_else(|| entry.cwd.clone())
                    })
                }));
                plugins::set_skill_enabled(
                    &self.data_dir,
                    &self.plugins,
                    &path,
                    enabled,
                    &workspaces,
                    self.config.as_ref(),
                )
                .map(|()| serde_json::Value::Null)
            }
            PluginAction::UpsertMcp {
                scope,
                name,
                config,
            } => plugins::upsert_mcp(&self.data_dir, &scope, &name, config)
                .map(|()| serde_json::Value::Null),
            PluginAction::DeleteMcp { scope, name } => {
                plugins::delete_mcp(&self.data_dir, &scope, &name).map(|()| serde_json::Value::Null)
            }
            PluginAction::SetMcpEnabled {
                scope,
                name,
                disabled,
            } => plugins::set_mcp_enabled(&self.data_dir, &scope, &name, disabled)
                .map(|()| serde_json::Value::Null),
            PluginAction::RefreshMcp => self
                .session_services(session_id)
                .map(|session| session.statuses)
                .ok_or(CoreError::SessionNotFound)
                .and_then(json),
            PluginAction::ReadConfig { path } => {
                let workspace =
                    self.plugin_config_workspace(package, digest, session_id.as_deref())?;
                plugins::config::read_with_workspace(
                    &self.plugins.lock().expect("plugin registry lock"),
                    self.config.as_ref(),
                    package,
                    &path,
                    workspace.as_deref(),
                )
            }
            PluginAction::WriteConfig { path, value } => {
                let workspace =
                    self.plugin_config_workspace(package, digest, session_id.as_deref())?;
                let write = {
                    let registry = self.plugins.lock().expect("plugin registry lock");
                    plugins::config::write_with_workspace(
                        &registry,
                        self.config.as_ref(),
                        package,
                        &path,
                        value,
                        workspace.as_deref(),
                    )?
                };
                match write {
                    plugins::config::ConfigWrite::Plugin(value) => Ok(value),
                    plugins::config::ConfigWrite::App { config, value } => {
                        self.save_config_result(event_tx.clone(), *config)?;
                        Ok(value)
                    }
                }
            }
        }
    }

    fn plugin_config_workspace(
        &self,
        package: &str,
        digest: &str,
        session_id: Option<&str>,
    ) -> Result<Option<std::path::PathBuf>, CoreError> {
        let Some(session_id) = session_id else {
            return Ok(None);
        };
        let cwd = self
            .sessions
            .get(session_id)
            .map(|entry| entry.cwd.clone())
            .ok_or(CoreError::SessionNotFound)?;
        let scope = self.plugin_scope(package, digest)?;
        super::plugin_sessions::ensure_cwd_in_package(&scope, &cwd)?;
        Ok(Some(cwd))
    }

    fn plugin_services(
        &mut self,
        scope: PluginScope,
        session_id: Option<String>,
    ) -> Result<pig_protocol::PluginServiceSnapshot, CoreError> {
        let session = self.session_services(session_id);
        let workspace = match &scope {
            PluginScope::User => None,
            PluginScope::Project { workspace } => Some(workspace.clone()),
        };
        let trust = workspace
            .as_ref()
            .map(|workspace| {
                crate::config::WorkspaceTrust::for_config(self.config.as_ref(), workspace)
            })
            .or_else(|| {
                session.as_ref().map(|session| {
                    crate::config::WorkspaceTrust::for_config(self.config.as_ref(), &session.cwd)
                })
            })
            .unwrap_or_else(|| crate::config::WorkspaceTrust::untrusted(&self.default_cwd));
        let workspaces = self.store.lock().expect("store lock").workspaces();
        Ok(plugins::snapshot(
            &self.plugins.lock().expect("plugin registry lock"),
            scope,
            workspaces,
            session,
            &trust,
        ))
    }

    pub(super) fn plugin_http_request(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        request: pig_protocol::PluginHttpRequest,
    ) {
        let plugin_registry = self.plugins.clone();
        let config = self.config.clone();
        let credentials = self.credentials.clone();
        tokio::spawn(async move {
            let result = plugins::request_http(
                &plugin_registry,
                config.as_ref(),
                &package,
                &digest,
                request,
                credentials,
            )
            .await;
            emit(
                &event_tx,
                pig_protocol::Event::PluginHttpResponse { request_id, result },
            );
        });
    }

    pub(super) fn plugin_provider_list(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
    ) {
        let credentials = &self.credentials;
        let providers: Vec<serde_json::Value> = self
            .config
            .as_ref()
            .map(|cfg| {
                cfg.providers
                    .iter()
                    .filter(|p| p.enabled)
                    .map(|p| {
                        let has_api_key = credentials
                            .is_configured(&crate::credentials::CredentialId::provider(&p.id));
                        serde_json::json!({
                            "id": p.id,
                            "name": p.name,
                            "baseUrl": p.base_url,
                            "apiFormat": p.api_format,
                            "billingMode": p.billing.mode,
                            "planName": p.billing.plan_name,
                            "requiresApiKey": p.requires_api_key,
                            "hasApiKey": has_api_key,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        emit(
            &event_tx,
            pig_protocol::Event::PluginServiceValue {
                package,
                digest,
                request_id,
                result: Ok(serde_json::Value::Array(providers)),
            },
        );
    }

    pub(super) fn plugin_provider_http_request(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        _package: String,
        _digest: String,
        request: pig_protocol::PluginProviderHttpRequest,
    ) {
        let config = self.config.clone();
        let credentials = self.credentials.clone();
        tokio::spawn(async move {
            let result = plugins::request_provider_http(config.as_ref(), request, credentials).await;
            emit(
                &event_tx,
                pig_protocol::Event::PluginHttpResponse { request_id, result },
            );
        });
    }

    pub(super) fn plugin_quota_upsert(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        mut snapshot_value: serde_json::Value,
    ) {
        let result = (|| -> Result<serde_json::Value, pig_protocol::CoreError> {
            let obj = snapshot_value.as_object_mut().ok_or_else(|| {
                pig_protocol::CoreError::Internal {
                    detail: "quota snapshot must be a JSON object".into(),
                }
            })?;
            if obj
                .get("source")
                .and_then(|v| v.as_str())
                .is_none_or(|s| s.trim().is_empty())
            {
                obj.insert(
                    "source".into(),
                    serde_json::Value::String(format!("plugin:{package}")),
                );
            }
            if obj.get("updated_at_ms").and_then(|v| v.as_u64()).unwrap_or(0) == 0 {
                obj.insert(
                    "updated_at_ms".into(),
                    serde_json::Value::from(crate::model_io::now_ms()),
                );
            }
            let mut snapshot: crate::usage::ProviderQuotaSnapshot =
                serde_json::from_value(snapshot_value).map_err(|error| {
                    pig_protocol::CoreError::Internal {
                        detail: format!("invalid quota snapshot: {error}"),
                    }
                })?;
            if snapshot.provider.trim().is_empty() {
                return Err(pig_protocol::CoreError::Internal {
                    detail: "quota snapshot requires a non-empty provider".into(),
                });
            }
            for win in &mut snapshot.windows {
                if !win.used_percent.is_finite() {
                    win.used_percent = 0.0;
                } else {
                    win.used_percent = win.used_percent.clamp(0.0, 100.0);
                }
            }
            self.store
                .lock()
                .expect("store lock")
                .upsert_provider_quota_snapshot(&snapshot)
                .map_err(|detail| pig_protocol::CoreError::Internal { detail })?;
            Ok(serde_json::Value::Null)
        })();
        emit(
            &event_tx,
            pig_protocol::Event::PluginServiceValue {
                package,
                digest,
                request_id,
                result,
            },
        );
    }

    pub(super) fn set_plugin_secret(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        credential: String,
        secret: pig_protocol::SecretString,
    ) {
        if let Err(error) = self
            .plugins
            .lock()
            .expect("plugin registry lock")
            .owned_credential(&package, &digest, &credential, self.config.as_ref())
        {
            emit(
                &event_tx,
                pig_protocol::Event::PluginSecretResult {
                    request_id,
                    result: Err(error),
                },
            );
            return;
        }
        let id = crate::credentials::CredentialId::plugin(&package, &credential);
        let credentials = self.credentials.clone();
        tokio::spawn(async move {
            let result = credentials
                .set(id.clone(), secret.into_secret())
                .await
                .map(|_| ())
                .map_err(|error| error.into_core(&id));
            emit(
                &event_tx,
                pig_protocol::Event::PluginSecretResult { request_id, result },
            );
        });
    }

    pub(super) fn clear_plugin_secret(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        credential: String,
    ) {
        if let Err(error) = self
            .plugins
            .lock()
            .expect("plugin registry lock")
            .owned_credential(&package, &digest, &credential, self.config.as_ref())
        {
            emit(
                &event_tx,
                pig_protocol::Event::PluginSecretResult {
                    request_id,
                    result: Err(error),
                },
            );
            return;
        }
        let id = crate::credentials::CredentialId::plugin(&package, &credential);
        let credentials = self.credentials.clone();
        tokio::spawn(async move {
            let result = credentials
                .delete(id.clone())
                .await
                .map_err(|error| error.into_core(&id));
            emit(
                &event_tx,
                pig_protocol::Event::PluginSecretResult { request_id, result },
            );
        });
    }

    pub(super) fn set_plugin_credential_grant(
        &mut self,
        event_tx: async_channel::Sender<pig_protocol::Event>,
        package: String,
        digest: String,
        credential: String,
        origin: String,
        allowed: bool,
    ) {
        match self
            .plugins
            .lock()
            .expect("plugin registry lock")
            .set_credential_grant(
                &package,
                &digest,
                &credential,
                &origin,
                allowed,
                self.config.as_ref(),
            ) {
            Ok(snapshot) => self.emit_plugin_snapshot(event_tx, snapshot),
            Err(error) => self.plugin_action_result(
                &event_tx,
                String::new(),
                package,
                digest,
                Err(error),
                false,
            ),
        }
    }

    pub(super) fn plugin_tool_result(&mut self, result: pig_protocol::PluginToolResult) {
        if let Some(entry) = self.sessions.get(&result.session_id) {
            entry.plugin_dispatcher.resolve(result);
        } else {
            tracing::warn!("ignored a plugin result for an unknown session");
        }
    }

    pub(super) fn plugin_tools_selection(&mut self, selection: pig_protocol::PluginToolsSelection) {
        if let Some(entry) = self.sessions.get(&selection.session_id) {
            entry.plugin_dispatcher.resolve_selection(selection);
        } else {
            tracing::warn!("ignored a plugin tool selection for an unknown session");
        }
    }

    fn session_services(&mut self, session_id: Option<String>) -> Option<SessionServices> {
        let id = session_id?;
        let entry = self.sessions.get_mut(&id)?;
        if let Some(statuses) = entry
            .session
            .as_ref()
            .and_then(|session| session.mcp.as_ref())
            .map(|mcp| mcp.statuses())
        {
            entry.mcp_status = Some(statuses);
        }
        let (stats, turns) = entry
            .session
            .as_ref()
            .map(|session| session.plugin_stats())
            .unwrap_or_default();
        Some(SessionServices {
            id,
            cwd: entry.cwd.clone(),
            statuses: entry.mcp_status.clone(),
            stats,
            turns,
        })
    }

    fn plugin_action_result(
        &self,
        event_tx: &async_channel::Sender<pig_protocol::Event>,
        request_id: String,
        package: String,
        digest: String,
        result: Result<serde_json::Value, CoreError>,
        refresh_views: bool,
    ) {
        emit(
            event_tx,
            pig_protocol::Event::PluginActionResult {
                result: PluginActionResult {
                    request_id,
                    package,
                    digest,
                    result,
                    refresh_views,
                },
            },
        );
    }
}

fn git_read(
    cwd: &std::path::Path,
    request: PluginGitReadRequest,
) -> Result<serde_json::Value, CoreError> {
    match request {
        PluginGitReadRequest::Status => {
            let (unstaged, staged) = crate::git::git_status_read(cwd)?;
            Ok(serde_json::json!({ "unstaged": unstaged, "staged": staged }))
        }
        PluginGitReadRequest::Diff { path, staged } => {
            let (diff, note) = crate::git::git_diff_read(cwd, &path, staged)?;
            Ok(serde_json::json!({ "diff": diff, "note": note }))
        }
        PluginGitReadRequest::Log { limit, path } => {
            let commits = crate::git::git_log_read(cwd, limit, path.as_deref())?;
            Ok(serde_json::json!({ "commits": commits }))
        }
        PluginGitReadRequest::Show { rev, path } => {
            let (text, truncated) = crate::git::git_show_read(cwd, &rev, path.as_deref())?;
            Ok(serde_json::json!({ "text": text, "truncated": truncated }))
        }
        PluginGitReadRequest::Branches => {
            let (current, branches) = crate::git::git_branches_read(cwd)?;
            Ok(serde_json::json!({ "current": current, "branches": branches }))
        }
    }
}

fn json(value: impl serde::Serialize) -> Result<serde_json::Value, CoreError> {
    serde_json::to_value(value).map_err(|error| CoreError::Internal {
        detail: error.to_string(),
    })
}

fn session_scope_permitted(scope: &PluginScope, session_cwd: Option<&std::path::Path>) -> bool {
    match scope {
        PluginScope::User => true,
        PluginScope::Project { workspace } => session_cwd
            .is_none_or(|cwd| crate::plugins::canonical_workspace_contains(workspace, cwd)),
    }
}

#[cfg(test)]
mod tests {
    use pig_protocol::PluginScope;

    use super::session_scope_permitted;

    #[test]
    fn project_session_reads_stay_inside_their_canonical_workspace() {
        let root = std::env::temp_dir().join(format!(
            "pig-project-scope-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let workspace = root.join("workspace");
        let nested = workspace.join("nested");
        let other = root.join("workspace-other");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let scope = PluginScope::Project {
            workspace: workspace.clone(),
        };
        assert!(session_scope_permitted(&scope, Some(&workspace)));
        assert!(session_scope_permitted(&scope, Some(&nested)));
        assert!(!session_scope_permitted(&scope, Some(&other)));
        assert!(session_scope_permitted(&PluginScope::User, Some(&other)));

        #[cfg(unix)]
        {
            let link = workspace.join("linked-outside");
            std::os::unix::fs::symlink(&other, &link).unwrap();
            assert!(
                !session_scope_permitted(&scope, Some(&link)),
                "a symlink inside the project must not authorize its outside target"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
