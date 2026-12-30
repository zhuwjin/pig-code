use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use serde_json::{Value, json};

use crate::code_highlight::highlight_spans;
use crate::control_plane::ControlPlaneService;
use crate::lan::LanManager;
use crate::process_sample::ProcessSampler;
use crate::relay::RelayManager;
use crate::remote_devices::{RemoteDeviceInput, RemoteDeviceManager};
use crate::routines::RoutineManager;
use crate::team::TeamManager;
use crate::terminal::TerminalManager;
use crate::{DAEMON_PROTOCOL_VERSION, DaemonMessage};

#[derive(Clone)]
pub struct RpcContext {
    pub data_dir: PathBuf,
    pub cwd: PathBuf,
    pub selftest: bool,
    pub agent_ops: async_channel::Sender<pig_protocol::Op>,
    pub plugins: pig_plugin_host::PluginSystemManager,
    pub terminals: TerminalManager,
    pub process_sampler: Arc<ProcessSampler>,
    pub search_backfill_checked: Arc<AtomicBool>,
    pub relay: RelayManager,
    pub lan: LanManager,
    pub remote_devices: RemoteDeviceManager,
    pub routines: RoutineManager,
    pub control_plane: ControlPlaneService,
    pub team: TeamManager,
    pub broadcast: Arc<dyn Fn(DaemonMessage) + Send + Sync>,
}

#[derive(Serialize)]
struct DirectoryEntry {
    name: String,
    path: String,
    is_dir: bool,
}

pub async fn handle_rpc(
    ctx: RpcContext,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    match method {
        "daemon.info" => Ok(json!({
            "cwd": ctx.cwd.display().to_string(),
            "data_dir": ctx.data_dir.display().to_string(),
            "protocol": DAEMON_PROTOCOL_VERSION,
            "pid": std::process::id(),
            "selftest": ctx.selftest,
        })),
        "system.sandbox_status" => {
            let status = pig_core::job::platform_sandbox_status();
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "system.lsp_status" => {
            let data_dir = ctx.data_dir.clone();
            let statuses = tokio::task::spawn_blocking(move || {
                let lsp_cfg = pig_core::config::load(&data_dir.join("config.toml"))
                    .map(|cfg| cfg.lsp)
                    .unwrap_or_default();
                pig_core::lsp::probe_server_statuses(&lsp_cfg)
            })
            .await
            .map_err(|error| error.to_string())?;
            serde_json::to_value(statuses).map_err(|error| error.to_string())
        }
        "system.process_sample" => {
            let sample = ctx.process_sampler.sample();
            serde_json::to_value(sample).map_err(|error| error.to_string())
        }
        "code.highlight" => {
            let code = required_str(&params, "code")?.to_string();
            let language = params
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let spans = tokio::task::spawn_blocking(move || highlight_spans(&code, &language))
                .await
                .map_err(|error| error.to_string())?;
            serde_json::to_value(spans).map_err(|error| error.to_string())
        }
        "session.invoke_expert" => {
            let session_id = required_str(&params, "session_id")?.to_string();
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let prompt = required_str(&params, "prompt")?.to_string();
            let files: Vec<String> = params
                .get("files")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            crate::expert::invoke_project_expert(&ctx, session_id, bot_id, prompt, files).await
        }
        "session.cancel_expert" => {
            let expert_session_id = required_str(&params, "expert_session_id")?.to_string();
            ctx.agent_ops
                .send(pig_protocol::Op::Interrupt {
                    session_id: expert_session_id,
                })
                .await
                .map_err(|error| error.to_string())?;
            Ok(Value::Bool(true))
        }
        "dispatch.take_over" => {
            let session_id = required_str(&params, "session_id")?.to_string();
            let changed = ctx.control_plane.mark_human_takeover(&session_id);
            Ok(Value::Bool(changed))
        }
        "bot.participations" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
            crate::expert::list_bot_participations(&ctx, bot_id, limit).await
        }
        "session.search_content" => {
            let query = required_str(&params, "query")?.to_string();
            let data_dir = ctx.data_dir.clone();
            let backfill_checked = ctx.search_backfill_checked.clone();
            let hits = tokio::task::spawn_blocking(move || {
                let sessions_dir = data_dir.join("sessions");
                let indexed = (|| -> Result<_, String> {
                    let store = std::sync::Arc::new(std::sync::Mutex::new(
                        pig_core::store::Store::open(&data_dir)?,
                    ));
                    if !backfill_checked.swap(true, Ordering::AcqRel) {
                        let report =
                            pig_core::store::backfill_session_search(&store, &sessions_dir);
                        if report.failed > 0 {
                            tracing::warn!(
                                ?report,
                                "some legacy rollouts could not be indexed during daemon search backfill"
                            );
                        }
                    }
                    store
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .search_session_content(&query)
                })();
                match indexed {
                    Ok(hits) => hits,
                    Err(error) => {
                        tracing::warn!(%error, "daemon session search index unavailable; using JSONL fallback");
                        pig_core::rollout::search_sessions_by_content(&sessions_dir, &query)
                    }
                }
            })
            .await
            .map_err(|error| error.to_string())?;
            let encoded: Vec<_> = hits
                .into_iter()
                .map(|hit| {
                    json!({
                        "session_id": hit.session_id,
                        "before": hit.before,
                        "hit": hit.hit,
                        "after": hit.after,
                    })
                })
                .collect();
            Ok(Value::Array(encoded))
        }
        "usage.report" => {
            let provider = optional_non_empty_str(&params, "provider");
            let model = optional_non_empty_str(&params, "model");
            let workspace = optional_non_empty_str(&params, "workspace");
            let range_start_ms = params
                .get("range_start_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let today_start_ms = params
                .get("today_start_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let last_7_days_start_ms = params
                .get("last_7_days_start_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let last_30_days_start_ms = params
                .get("last_30_days_start_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let refresh_pricing = params
                .get("refresh_pricing")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let data_dir = ctx.data_dir.clone();
            let cache_path = data_dir.join("models-dev-cache.json");
            let (pricing, pricing_updated_at) =
                load_pricing_for_usage(&cache_path, refresh_pricing, ctx.selftest).await;
            let report = tokio::task::spawn_blocking(move || {
                let store = pig_core::store::Store::open(&data_dir)?;
                let providers = pig_core::config::load(&data_dir.join("config.toml"))
                    .map(|cfg| cfg.providers)
                    .unwrap_or_default();
                let query = pig_core::usage::UsageReportQuery {
                    provider,
                    model,
                    workspace,
                    range_start_ms,
                    today_start_ms,
                    last_7_days_start_ms,
                    last_30_days_start_ms,
                };
                store.usage_report(&query, &providers, &pricing, pricing_updated_at)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(report).map_err(|error| error.to_string())
        }
        "usage.request_log" => {
            let provider = optional_non_empty_str(&params, "provider");
            let model = optional_non_empty_str(&params, "model");
            let workspace = optional_non_empty_str(&params, "workspace");
            let range_start_ms = params
                .get("range_start_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let session_id = optional_non_empty_str(&params, "session_id");
            let source = optional_non_empty_str(&params, "source");
            let status = optional_non_empty_str(&params, "status");
            let search = optional_non_empty_str(&params, "search");
            let page = params.get("page").and_then(Value::as_u64).unwrap_or(0) as usize;
            let page_size = params
                .get("page_size")
                .and_then(Value::as_u64)
                .unwrap_or(20) as usize;
            let data_dir = ctx.data_dir.clone();
            let cache_path = data_dir.join("models-dev-cache.json");
            let (pricing, _) = load_pricing_for_usage(&cache_path, false, ctx.selftest).await;
            let log = tokio::task::spawn_blocking(move || {
                let store = pig_core::store::Store::open(&data_dir)?;
                let providers = pig_core::config::load(&data_dir.join("config.toml"))
                    .map(|cfg| cfg.providers)
                    .unwrap_or_default();
                let query = pig_core::usage::RequestLogQuery {
                    provider,
                    model,
                    workspace,
                    session_id,
                    source,
                    status,
                    search,
                    range_start_ms,
                    page,
                    page_size,
                };
                store.request_log(&query, &providers, &pricing)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(log).map_err(|error| error.to_string())
        }
        "provider_presets.list" => {
            let force_refresh = params
                .get("refresh")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let response = crate::provider_presets::load_presets(
                &ctx.data_dir,
                force_refresh,
                ctx.selftest,
            )
            .await;
            serde_json::to_value(response).map_err(|error| error.to_string())
        }
        "permissions.read" => {
            let cwd = optional_non_empty_str(&params, "cwd")
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.cwd.clone());
            let data_dir = ctx.data_dir.clone();
            let result = tokio::task::spawn_blocking(move || -> Result<Value, String> {
                let user = pig_core::permissions::read_rules_file(
                    &pig_core::permissions::user_file(&data_dir),
                )?;
                let project_path = cwd.join(pig_core::permissions::PERMISSIONS_FILE);
                let project = if project_path.is_file() {
                    Some(pig_core::permissions::read_rules_file(&project_path)?)
                } else {
                    None
                };
                let cfg = pig_core::config::load(&data_dir.join("config.toml")).ok();
                let project_trusted =
                    pig_core::config::WorkspaceTrust::for_config(cfg.as_ref(), &cwd).is_trusted();
                Ok(serde_json::json!({
                    "user": user,
                    "project": project,
                    "project_trusted": project_trusted,
                }))
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(result)
        }
        "permissions.save" => {
            let allow: Vec<String> = params
                .get("allow")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| format!("invalid allow list: {error}"))?
                .unwrap_or_default();
            let deny: Vec<String> = params
                .get("deny")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| format!("invalid deny list: {error}"))?
                .unwrap_or_default();
            let data_dir = ctx.data_dir.clone();
            let saved = tokio::task::spawn_blocking(move || {
                pig_core::permissions::write_user_rules(&data_dir, &allow, &deny)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(saved).map_err(|error| error.to_string())
        }
        "agents.list" => {
            let cwd = optional_non_empty_str(&params, "cwd")
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.cwd.clone());
            let data_dir = ctx.data_dir.clone();
            let snapshot = tokio::task::spawn_blocking(move || {
                let cfg = pig_core::config::load(&data_dir.join("config.toml")).ok();
                let trust = pig_core::config::WorkspaceTrust::for_config(cfg.as_ref(), &cwd);
                pig_core::agent::inspect_profiles(&cwd, &data_dir, &trust)
            })
            .await
            .map_err(|error| error.to_string())?;
            serde_json::to_value(snapshot).map_err(|error| error.to_string())
        }
        "agents.save" => {
            let cwd = optional_non_empty_str(&params, "cwd")
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.cwd.clone());
            let input: pig_core::agent::SubagentSaveInput =
                serde_json::from_value(params.clone())
                    .map_err(|error| format!("invalid subagent payload: {error}"))?;
            let data_dir = ctx.data_dir.clone();
            let snapshot = tokio::task::spawn_blocking(move || -> Result<_, String> {
                let cfg = pig_core::config::load(&data_dir.join("config.toml")).ok();
                let trust = pig_core::config::WorkspaceTrust::for_config(cfg.as_ref(), &cwd);
                pig_core::agent::save_profile(&cwd, &data_dir, &trust, &input)?;
                Ok(pig_core::agent::inspect_profiles(&cwd, &data_dir, &trust))
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(snapshot).map_err(|error| error.to_string())
        }
        "agents.delete" => {
            let cwd = optional_non_empty_str(&params, "cwd")
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.cwd.clone());
            let scope = required_str(&params, "scope")?.to_string();
            let name = required_str(&params, "name")?.to_string();
            let data_dir = ctx.data_dir.clone();
            let snapshot = tokio::task::spawn_blocking(move || -> Result<_, String> {
                let cfg = pig_core::config::load(&data_dir.join("config.toml")).ok();
                let trust = pig_core::config::WorkspaceTrust::for_config(cfg.as_ref(), &cwd);
                pig_core::agent::delete_profile(&cwd, &data_dir, &trust, &scope, &name)?;
                Ok(pig_core::agent::inspect_profiles(&cwd, &data_dir, &trust))
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(snapshot).map_err(|error| error.to_string())
        }
        "agents.set_override" => {
            let cwd = optional_non_empty_str(&params, "cwd")
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.cwd.clone());
            let name = required_str(&params, "name")?.to_string();
            let model = optional_non_empty_str(&params, "model");
            let thought_level = optional_non_empty_str(&params, "thought_level");
            let data_dir = ctx.data_dir.clone();
            let snapshot = tokio::task::spawn_blocking(move || -> Result<_, String> {
                pig_core::agent::set_model_override(
                    &data_dir,
                    &name,
                    model.as_deref(),
                    thought_level.as_deref(),
                )?;
                let cfg = pig_core::config::load(&data_dir.join("config.toml")).ok();
                let trust = pig_core::config::WorkspaceTrust::for_config(cfg.as_ref(), &cwd);
                Ok(pig_core::agent::inspect_profiles(&cwd, &data_dir, &trust))
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(snapshot).map_err(|error| error.to_string())
        }
        "fs.read_file" => {
            let path = required_str(&params, "path")?.to_string();
            let remote_device_id = params
                .get("remote_device_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.cwd.clone());
            if let Some(device_id) = remote_device_id {
                let remote_devices = ctx.remote_devices.clone();
                tokio::task::spawn_blocking(move || {
                    read_remote_file_preview(&remote_devices, &device_id, &path, &cwd)
                })
                .await
                .map_err(|error| error.to_string())?
            } else {
                tokio::task::spawn_blocking(move || read_file_preview(&path, &cwd))
                    .await
                    .map_err(|error| error.to_string())?
            }
        }
        "fs.list_directory" => {
            let remote_device_id = params
                .get("remote_device_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let requested = params
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let include_files = params
                .get("include_files")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(device_id) = remote_device_id {
                let remote_devices = ctx.remote_devices.clone();
                tokio::task::spawn_blocking(move || {
                    list_remote_directory(
                        &remote_devices,
                        &device_id,
                        requested.as_deref(),
                        include_files,
                    )
                })
                .await
                .map_err(|error| error.to_string())?
            } else {
                let requested = requested.unwrap_or_else(|| {
                    std::env::var_os("USERPROFILE")
                        .or_else(|| std::env::var_os("HOME"))
                        .map(PathBuf::from)
                        .filter(|p| p.is_dir())
                        .unwrap_or_else(|| ctx.cwd.clone())
                });
                tokio::task::spawn_blocking(move || list_directory(&requested, include_files))
                    .await
                    .map_err(|error| error.to_string())?
            }
        }
        "session.image_source" => {
            let session_id = required_str(&params, "session_id")?.to_string();
            let image_number = required_u32(&params, "image_number")?;
            let data_dir = ctx.data_dir.clone();
            let (bytes, mime) = tokio::task::spawn_blocking(move || {
                load_session_image(&data_dir, &session_id, image_number)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(Value::String(format!(
                "data:{mime};base64,{}",
                pig_utils::image::base64_encode(&bytes)
            )))
        }
        "session.image" => {
            let session_id = required_str(&params, "session_id")?.to_string();
            let image_number = required_u32(&params, "image_number")?;
            let data_dir = ctx.data_dir.clone();
            let (bytes, mime) = tokio::task::spawn_blocking(move || {
                load_session_image(&data_dir, &session_id, image_number)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(json!({ "bytes": bytes, "mime": mime }))
        }
        "terminal.open" => {
            let remote_device_id = params
                .get("remote_device_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .filter(|s| {
                    let trimmed = s.trim();
                    !trimmed.is_empty() && trimmed != "."
                })
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.cwd.clone());
            let shell = params
                .get("shell")
                .and_then(Value::as_str)
                .map(str::to_string);
            let terminals = ctx.terminals.clone();
            let remote_devices = ctx.remote_devices.clone();
            let broadcast_out = ctx.broadcast.clone();
            let broadcast_exit = ctx.broadcast.clone();
            let info = tokio::task::spawn_blocking(move || {
                if let Some(device_id) = remote_device_id {
                    let (cmd, shell_name, cleanup) = remote_devices
                        .build_interactive_terminal_command(&device_id, &cwd, shell.as_deref())?;
                    terminals.open_command(
                        cmd,
                        shell_name,
                        cleanup,
                        move |terminal_id, data| {
                            (broadcast_out)(DaemonMessage::TerminalOutput { terminal_id, data });
                        },
                        move |terminal_id| {
                            (broadcast_exit)(DaemonMessage::TerminalExit { terminal_id });
                        },
                    )
                } else {
                    terminals.open(
                        &cwd,
                        shell.as_deref(),
                        move |terminal_id, data| {
                            (broadcast_out)(DaemonMessage::TerminalOutput { terminal_id, data });
                        },
                        move |terminal_id| {
                            (broadcast_exit)(DaemonMessage::TerminalExit { terminal_id });
                        },
                    )
                }
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(info).map_err(|error| error.to_string())
        }
        "terminal.write" => {
            let terminal_id = required_str(&params, "terminal_id")?;
            let data = required_str(&params, "data")?;
            ctx.terminals.write(terminal_id, data)?;
            Ok(Value::Bool(true))
        }
        "terminal.resize" => {
            let terminal_id = required_str(&params, "terminal_id")?;
            let cols = required_u32(&params, "cols")?;
            let rows = required_u32(&params, "rows")?;
            ctx.terminals.resize(terminal_id, cols, rows)?;
            Ok(Value::Bool(true))
        }
        "terminal.close" => {
            let terminal_id = required_str(&params, "terminal_id")?;
            Ok(Value::Bool(ctx.terminals.close(terminal_id)))
        }
        "terminal.list" => {
            let items = ctx.terminals.list();
            serde_json::to_value(items).map_err(|error| error.to_string())
        }
        "plugin.sync" => {
            let packages = pig_plugin_host::installed_sources(&ctx.data_dir);
            ctx.agent_ops
                .send(pig_protocol::Op::SyncPlugins { packages })
                .await
                .map_err(|error| error.to_string())?;
            Ok(Value::Bool(true))
        }
        "plugin.set_enabled" => {
            let package = required_str(&params, "package")?.to_string();
            let digest = required_str(&params, "digest")?.to_string();
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing bool parameter `enabled`".to_string())?;
            ctx.agent_ops
                .send(pig_protocol::Op::SetPluginEnabled {
                    package,
                    digest,
                    enabled,
                })
                .await
                .map_err(|error| error.to_string())?;
            Ok(Value::Bool(true))
        }
        "plugin.install" => {
            let package_b64 = params
                .get("package_base64")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            let package_name = params
                .get("package_name")
                .and_then(Value::as_str)
                .map(str::to_string);
            let package_path = if package_b64.is_none() {
                Some(resolve_existing_path(
                    required_str(&params, "package")?,
                    &ctx.cwd,
                ))
            } else {
                None
            };
            let root_b64 = params
                .get("root_base64")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            let root_name = params
                .get("root_name")
                .and_then(Value::as_str)
                .map(str::to_string);
            let root_path = if root_b64.is_none() {
                Some(resolve_existing_path(required_str(&params, "root")?, &ctx.cwd))
            } else {
                None
            };
            let plugins = ctx.plugins.clone();
            tokio::task::spawn_blocking(move || {
                install_plugin_from_paths_or_uploads(
                    &plugins,
                    package_path,
                    package_b64.as_deref(),
                    package_name.as_deref(),
                    root_path,
                    root_b64.as_deref(),
                    root_name.as_deref(),
                )
            })
            .await
            .map_err(|error| error.to_string())?
        }
        "plugin.uninstall" => {
            let package = required_str(&params, "package")?;
            let digest = required_str(&params, "digest")?;
            ctx.plugins.uninstall(package, digest)?;
            Ok(Value::Bool(true))
        }
        "plugin.retry" => {
            let package = required_str(&params, "package")?;
            let digest = required_str(&params, "digest")?;
            ctx.plugins.retry(package, digest)?;
            Ok(Value::Bool(true))
        }
        "plugin.set_locale" => {
            let locale = required_str(&params, "locale")?;
            ctx.plugins.set_locale(locale);
            Ok(Value::Bool(true))
        }
        "plugin.dispatch_command" => {
            let instance = required_str(&params, "instance")?;
            let command = required_str(&params, "command")?;
            ctx.plugins.dispatch_command(instance, command)?;
            Ok(Value::Bool(true))
        }
        "plugin.ui_invoke" => {
            let package = required_str(&params, "package")?;
            let method = required_str(&params, "method")?;
            let args = params.get("params").cloned().unwrap_or(Value::Null);
            ctx.plugins.invoke_ui(package, method, args).await
        }
        "plugin.load_themes" => {
            let packages = match params.get("packages") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => serde_json::to_string(other).map_err(|error| error.to_string())?,
                None => return Err("missing parameter `packages`".to_string()),
            };
            let json = pig_plugin_host::load_themes(&packages)?;
            serde_json::from_str(&json).map_err(|error| error.to_string())
        }
        "plugin.marketplace_catalog" => {
            let index_url = params
                .get("index_url")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| pig_core::plugins::DEFAULT_MARKETPLACE_INDEX_URL.into());
            if ctx.selftest && index_url == pig_core::plugins::DEFAULT_MARKETPLACE_INDEX_URL {
                let empty = pig_protocol::PluginMarketplaceCatalog {
                    api_version: pig_protocol::PLUGIN_MARKETPLACE_API_VERSION,
                    packages: Vec::new(),
                };
                return serde_json::to_value(empty).map_err(|error| error.to_string());
            }
            let catalog = pig_core::plugins::fetch_catalog(&index_url)
                .await
                .map_err(|error| format!("{error:?}"))?;
            serde_json::to_value(catalog).map_err(|error| error.to_string())
        }
        "plugin.marketplace_sources" => {
            let sources = pig_plugin_host::marketplace::sources(&ctx.data_dir)?;
            serde_json::to_value(sources).map_err(|error| error.to_string())
        }
        "plugin.preview_marketplace" => {
            let index_url = required_str(&params, "index_url")?.to_string();
            let preview = pig_plugin_host::marketplace::preview(index_url).await?;
            serde_json::to_value(preview).map_err(|error| error.to_string())
        }
        "plugin.add_marketplace" => {
            let preview_value = params
                .get("preview")
                .ok_or_else(|| "missing parameter `preview`".to_string())?;
            let preview: pig_plugin_host::marketplace::MarketplacePreview = match preview_value {
                Value::String(text) => {
                    serde_json::from_str(text).map_err(|error| error.to_string())?
                }
                other => {
                    serde_json::from_value(other.clone()).map_err(|error| error.to_string())?
                }
            };
            let sources = pig_plugin_host::marketplace::add(&ctx.data_dir, preview)?;
            serde_json::to_value(sources).map_err(|error| error.to_string())
        }
        "plugin.remove_marketplace" => {
            let id = required_str(&params, "id")?;
            let sources = pig_plugin_host::marketplace::remove(&ctx.data_dir, id)?;
            serde_json::to_value(sources).map_err(|error| error.to_string())
        }
        "plugin.install_marketplace" => {
            let index_url = params
                .get("index_url")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| pig_core::plugins::DEFAULT_MARKETPLACE_INDEX_URL.into());
            let root = match params
                .get("root")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                Some(root) => PathBuf::from(root),
                None if index_url == pig_core::plugins::DEFAULT_MARKETPLACE_INDEX_URL => {
                    pig_plugin_host::marketplace::official_root(&ctx.data_dir).await?
                }
                None => pig_plugin_host::marketplace::trusted_root(&ctx.data_dir, &index_url)?,
            };
            let package_value = params
                .get("package")
                .ok_or_else(|| "missing parameter `package`".to_string())?;
            let package: pig_protocol::PluginMarketplacePackage = match package_value {
                Value::String(text) => {
                    serde_json::from_str(text).map_err(|error| error.to_string())?
                }
                other => {
                    serde_json::from_value(other.clone()).map_err(|error| error.to_string())?
                }
            };
            let downloaded =
                pig_core::plugins::download_signed_package(&ctx.data_dir, &index_url, &package)
                    .await
                    .map_err(|error| format!("{error:?}"))?;
            let plugins = ctx.plugins.clone();
            tokio::task::spawn_blocking(move || {
                plugins.install_with_options(&downloaded.package_path, &root, true)
            })
                .await
                .map_err(|error| error.to_string())?
        }
        "lan.status" => {
            let status = ctx.lan.status();
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "lan.enable" => {
            let port = params
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|p| u16::try_from(p).ok());
            let status = ctx.lan.enable(ctx.clone(), port).await?;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "lan.disable" => {
            let status = ctx.lan.disable();
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "lan.rotate_token" => {
            let status = ctx.lan.rotate_token(ctx.clone()).await?;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "relay.status" => {
            let status = ctx.relay.status();
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "relay.register" => {
            let relay_url = required_str(&params, "relay_url")?;
            let username = required_str(&params, "username")?;
            let password = required_str(&params, "password")?;
            let device_name = params.get("device_name").and_then(Value::as_str);
            let status = ctx
                .relay
                .register(relay_url, username, password, device_name)
                .await?;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "relay.login" => {
            let relay_url = required_str(&params, "relay_url")?;
            let username = required_str(&params, "username")?;
            let password = required_str(&params, "password")?;
            let device_name = params.get("device_name").and_then(Value::as_str);
            let status = ctx
                .relay
                .login(relay_url, username, password, device_name)
                .await?;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "relay.providers" => {
            let relay_url = required_str(&params, "relay_url")?;
            ctx.relay.fetch_providers(relay_url).await
        }
        "relay.device_start" => {
            let relay_url = required_str(&params, "relay_url")?;
            let device_name = params.get("device_name").and_then(Value::as_str);
            let challenge = ctx.relay.device_start(relay_url, device_name).await?;
            serde_json::to_value(challenge).map_err(|error| error.to_string())
        }
        "relay.device_poll" => {
            let relay_url = required_str(&params, "relay_url")?;
            let device_code = required_str(&params, "device_code")?;
            let device_name = params.get("device_name").and_then(Value::as_str);
            ctx.relay
                .device_poll(relay_url, device_code, device_name)
                .await
        }
        "relay.approve_code" => {
            let user_code = required_str(&params, "user_code")?;
            let ok = ctx.relay.approve_device_code(user_code).await?;
            Ok(Value::Bool(ok))
        }
        "relay.logout" => {
            let status = ctx.relay.logout().await?;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "relay.devices" => {
            let devices = ctx.relay.list_devices().await?;
            serde_json::to_value(devices).map_err(|error| error.to_string())
        }
        "relay.revoke_device" => {
            let device_id = required_str(&params, "device_id")?;
            let ok = ctx.relay.revoke_device(device_id).await?;
            Ok(Value::Bool(ok))
        }
        "relay.reload" => {
            let status = ctx.relay.reload_from_disk();
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "relay.sync_bots" => {
            let payload = ctx.relay.sync_bots().await?;
            serde_json::to_value(payload).map_err(|error| error.to_string())
        }
        "bot.list" => {
            let data_dir = ctx.data_dir.clone();
            let bots = tokio::task::spawn_blocking(move || -> Result<Vec<pig_protocol::BotProfile>, String> {
                let store = pig_core::store::Store::open(&data_dir)?;
                Ok(store.list_bots())
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(bots).map_err(|error| error.to_string())
        }
        "bot.upsert" => {
            let bot_value = params
                .get("bot")
                .cloned()
                .unwrap_or(params);
            let bot: pig_protocol::BotProfile =
                serde_json::from_value(bot_value).map_err(|error| format!("invalid bot profile: {error}"))?;
            ctx.agent_ops
                .send(pig_protocol::Op::UpsertBot { bot })
                .await
                .map_err(|error| error.to_string())?;
            if ctx.relay.status().configured {
                let relay = ctx.relay.clone();
                tokio::spawn(async move {
                    let _ = relay.sync_bots().await;
                });
            }
            Ok(Value::Bool(true))
        }
        "bot.delete" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            ctx.agent_ops
                .send(pig_protocol::Op::DeleteBot { bot_id })
                .await
                .map_err(|error| error.to_string())?;
            if ctx.relay.status().configured {
                let relay = ctx.relay.clone();
                tokio::spawn(async move {
                    let _ = relay.sync_bots().await;
                });
            }
            Ok(Value::Bool(true))
        }
        "bot.memory.inspect" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let data_dir = ctx.data_dir.clone();
            let inspection = tokio::task::spawn_blocking(move || {
                let today = pig_core::memory::today();
                pig_core::memory::inspect_bot_memory(&data_dir, &bot_id, &today)
            })
            .await
            .map_err(|error| error.to_string())?;
            serde_json::to_value(inspection).map_err(|error| error.to_string())
        }
        "bot.memory.save" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let path = required_str(&params, "path")?.to_string();
            let content = required_str(&params, "content")?.to_string();
            let data_dir = ctx.data_dir.clone();
            let report = tokio::task::spawn_blocking(move || {
                let today = pig_core::memory::today();
                pig_core::memory::save_bot_memory_file(&data_dir, &bot_id, &path, &content, &today)
            })
            .await
            .map_err(|error| error.to_string())??;
            if ctx.relay.status().configured {
                let relay = ctx.relay.clone();
                tokio::spawn(async move {
                    let _ = relay.sync_bots().await;
                });
            }
            Ok(serde_json::json!({
                "redacted_count": report.redacted_count,
                "archived_entries": report.archived_entries,
                "budget": report.budget,
            }))
        }
        "bot.memory.delete" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let path = required_str(&params, "path")?.to_string();
            let data_dir = ctx.data_dir.clone();
            let deleted = tokio::task::spawn_blocking(move || {
                pig_core::memory::delete_bot_memory_file(&data_dir, &bot_id, &path)
            })
            .await
            .map_err(|error| error.to_string())??;
            if deleted && ctx.relay.status().configured {
                let relay = ctx.relay.clone();
                tokio::spawn(async move {
                    let _ = relay.sync_bots().await;
                });
            }
            Ok(Value::Bool(deleted))
        }
        "bot.skills.list" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let data_dir = ctx.data_dir.clone();
            let skills = tokio::task::spawn_blocking(move || {
                pig_core::bots::list_bot_skills(&data_dir, &bot_id)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(skills).map_err(|error| error.to_string())
        }
        "bot.skills.save" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let dir_name = required_str(&params, "dir_name")?.to_string();
            let markdown = required_str(&params, "markdown")?.to_string();
            let create = params
                .get("create")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let data_dir = ctx.data_dir.clone();
            let saved = tokio::task::spawn_blocking(move || {
                pig_core::bots::save_bot_skill(&data_dir, &bot_id, &dir_name, &markdown, create)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(saved).map_err(|error| error.to_string())
        }
        "bot.skills.delete" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let dir_name = required_str(&params, "dir_name")?.to_string();
            let data_dir = ctx.data_dir.clone();
            let deleted = tokio::task::spawn_blocking(move || {
                pig_core::bots::delete_bot_skill(&data_dir, &bot_id, &dir_name)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(Value::Bool(deleted))
        }
        "bot.skills.set_enabled" => {
            let bot_id = required_str(&params, "bot_id")?.to_string();
            let path = PathBuf::from(required_str(&params, "path")?);
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing boolean field `enabled`".to_string())?;
            let data_dir = ctx.data_dir.clone();
            tokio::task::spawn_blocking(move || {
                pig_core::bots::set_bot_skill_enabled(&data_dir, &bot_id, &path, enabled)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(Value::Bool(true))
        }
        "routine.list" => {
            let bot_id = params
                .get("bot_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_string);
            let team_channel_id = params
                .get("team_channel_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let project_only = params
                .get("project_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let list = ctx
                .routines
                .list_filtered(bot_id, cwd, team_channel_id, project_only)
                .await?;
            serde_json::to_value(list).map_err(|error| error.to_string())
        }
        "routine.upsert" => {
            let value = params.get("routine").cloned().unwrap_or(params);
            let routine: pig_protocol::Routine = serde_json::from_value(value)
                .map_err(|error| format!("invalid routine payload: {error}"))?;
            let saved = ctx.routines.upsert(routine).await?;
            serde_json::to_value(saved).map_err(|error| error.to_string())
        }
        "routine.toggle" => {
            let routine_id = required_str(&params, "routine_id")?.to_string();
            let enabled = params
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing boolean parameter `enabled`".to_string())?;
            let saved = ctx.routines.toggle(routine_id, enabled).await?;
            serde_json::to_value(saved).map_err(|error| error.to_string())
        }
        "routine.delete" => {
            let routine_id = required_str(&params, "routine_id")?.to_string();
            let deleted = ctx.routines.delete(routine_id).await?;
            Ok(Value::Bool(deleted))
        }
        "routine.run_now" => {
            let routine_id = required_str(&params, "routine_id")?.to_string();
            let run = ctx.routines.run_now(routine_id).await?;
            serde_json::to_value(run).map_err(|error| error.to_string())
        }
        "routine.runs" => {
            let routine_id = required_str(&params, "routine_id")?.to_string();
            let limit = params
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(30) as usize;
            let runs = ctx.routines.runs(routine_id, limit).await?;
            serde_json::to_value(runs).map_err(|error| error.to_string())
        }
        "routine.runs_recent" => {
            let limit = params
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50) as usize;
            let runs = ctx.routines.recent_runs(limit).await?;
            serde_json::to_value(runs).map_err(|error| error.to_string())
        }
        "routine.trigger_webhook" => {
            let routine_id = required_str(&params, "routine_id")?.to_string();
            let token = required_str(&params, "token")?.to_string();
            let delivery_id = required_str(&params, "delivery_id")?.to_string();
            let payload = params
                .get("payload")
                .and_then(Value::as_str)
                .map(str::to_string);
            let result = ctx
                .routines
                .trigger_webhook(routine_id, token, delivery_id, payload)
                .await?;
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "control_plane.devices" => ctx.control_plane.devices_list_json().await,
        "control_plane.workspaces" => {
            let device_id = params
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.control_plane.workspaces_list_json(device_id).await
        }
        "control_plane.worktrees" => {
            let repo_root = params
                .get("repo_root")
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.control_plane.worktrees_list_json(repo_root).await
        }
        "control_plane.sessions" => {
            let device_id = params
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.control_plane.sessions_list_json(device_id).await
        }
        "control_plane.session_create" => {
            let device_id = params
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let bot_id = params
                .get("bot_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let global = params
                .get("global")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| cwd.is_empty());
            let worktree = params
                .get("worktree")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let branch_name = params
                .get("branch_name")
                .and_then(Value::as_str)
                .map(str::to_string);
            let base_branch = params
                .get("base_branch")
                .and_then(Value::as_str)
                .map(str::to_string);
            let caller_session_id = params
                .get("caller_session_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let caller_bot_id = params
                .get("caller_bot_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.control_plane
                .session_create_json(pig_core::control_plane::ControlPlaneSessionCreateParams {
                    device_id,
                    cwd,
                    bot_id,
                    global,
                    worktree,
                    branch_name,
                    base_branch,
                    caller_session_id,
                    caller_bot_id,
                })
                .await
        }
        "control_plane.session_send" => {
            let device_id = params
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let session_id = required_str(&params, "session_id")?.to_string();
            let content = required_str(&params, "content")?.to_string();
            let delivery = params
                .get("delivery")
                .and_then(Value::as_str)
                .unwrap_or("queue")
                .to_string();
            let depth = params.get("depth").and_then(Value::as_u64).unwrap_or(1) as u32;
            let caller_session_id = params
                .get("caller_session_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let caller_bot_id = params
                .get("caller_bot_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let notify_on_complete = params
                .get("notify_on_complete")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| caller_session_id.is_some());
            ctx.control_plane
                .session_send_json(pig_core::control_plane::ControlPlaneSessionSendParams {
                    device_id,
                    session_id,
                    content,
                    delivery,
                    depth,
                    notify_on_complete,
                    caller_session_id,
                    caller_bot_id,
                })
                .await
        }
        "control_plane.session_read" => {
            let device_id = params
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let session_id = required_str(&params, "session_id")?.to_string();
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(20) as usize;
            ctx.control_plane
                .session_read_json(device_id, session_id, limit)
                .await
        }
        "control_plane.session_wait" => {
            let device_id = params
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let session_id = required_str(&params, "session_id")?.to_string();
            let timeout_secs = params
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .unwrap_or(60);
            ctx.control_plane
                .session_wait_json(device_id, session_id, timeout_secs)
                .await
        }
        "control_plane.session_stop" => {
            let device_id = params
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let session_id = required_str(&params, "session_id")?.to_string();
            ctx.control_plane
                .session_stop_json(device_id, session_id)
                .await
        }
        "control_plane.question_reply" => {
            let session_id = required_str(&params, "session_id")?.to_string();
            let request_id = required_str(&params, "request_id")?.to_string();
            let raw_answers = params
                .get("answers")
                .and_then(Value::as_array)
                .ok_or_else(|| "missing required array parameter `answers`".to_string())?;
            let mut answers: Vec<Vec<String>> = Vec::with_capacity(raw_answers.len());
            for entry in raw_answers {
                if let Some(s) = entry.as_str() {
                    answers.push(vec![s.trim().to_string()]);
                } else if let Some(arr) = entry.as_array() {
                    answers.push(
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(|s| s.trim().to_string())
                            .collect(),
                    );
                } else {
                    return Err("each entry in `answers` must be a string or string array".into());
                }
            }
            let caller_bot_id = params
                .get("caller_bot_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.control_plane
                .question_reply_json(pig_core::control_plane::ControlPlaneQuestionReplyParams {
                    session_id,
                    request_id,
                    answers,
                    caller_session_id: params
                        .get("caller_session_id")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    caller_bot_id,
                })
                .await
        }
        "control_plane.question_escalate" => {
            let session_id = required_str(&params, "session_id")?.to_string();
            let request_id = required_str(&params, "request_id")?.to_string();
            let reason = params
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_string);
            let caller_bot_id = params
                .get("caller_bot_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.control_plane
                .question_escalate_json(
                    pig_core::control_plane::ControlPlaneQuestionEscalateParams {
                        session_id,
                        request_id,
                        reason,
                        caller_session_id: params
                            .get("caller_session_id")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        caller_bot_id,
                    },
                )
                .await
        }
        "team.channel.list" => {
            let channels = ctx.team.list_channels().await?;
            serde_json::to_value(channels).map_err(|error| error.to_string())
        }
        "team.channel.upsert" => {
            let value = params.get("channel").cloned().unwrap_or(params);
            let channel: pig_protocol::TeamChannel = serde_json::from_value(value)
                .map_err(|error| format!("invalid team channel payload: {error}"))?;
            let saved = ctx.team.upsert_channel(channel).await?;
            serde_json::to_value(saved).map_err(|error| error.to_string())
        }
        "team.channel.delete" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let deleted = ctx.team.delete_channel(channel_id).await?;
            Ok(Value::Bool(deleted))
        }
        "team.thread.list" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let threads = ctx.team.list_threads(channel_id).await?;
            serde_json::to_value(threads).map_err(|error| error.to_string())
        }
        "team.thread.create" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let title = params
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string);
            let saved = ctx.team.create_thread(channel_id, title).await?;
            serde_json::to_value(saved).map_err(|error| error.to_string())
        }
        "team.thread.rename" => {
            let thread_id = required_str(&params, "thread_id")?.to_string();
            let title = required_str(&params, "title")?.to_string();
            let saved = ctx.team.rename_thread(thread_id, title).await?;
            serde_json::to_value(saved).map_err(|error| error.to_string())
        }
        "team.thread.delete" => {
            let thread_id = required_str(&params, "thread_id")?.to_string();
            let deleted = ctx.team.delete_thread(thread_id).await?;
            Ok(Value::Bool(deleted))
        }
        "team.message.list" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let thread_id = params
                .get("thread_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(100) as usize;
            let messages = ctx
                .team
                .list_messages_in_thread(channel_id, thread_id, limit)
                .await?;
            serde_json::to_value(messages).map_err(|error| error.to_string())
        }
        "team.message.search" => {
            let query = required_str(&params, "query")?.to_string();
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(25) as usize;
            let hits = ctx.team.search_messages(query, limit).await?;
            serde_json::to_value(hits).map_err(|error| error.to_string())
        }
        "team.message.send" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let thread_id = params
                .get("thread_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let content = params
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let reply_to_message_id = params
                .get("reply_to_message_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let images: Vec<pig_protocol::PendingImage> = match params.get("images") {
                Some(val) if !val.is_null() => serde_json::from_value(val.clone())
                    .map_err(|error| format!("invalid images payload: {error}"))?,
                _ => Vec::new(),
            };
            if content.trim().is_empty() && images.is_empty() {
                return Err("missing non-empty `content` or `images`".to_string());
            }
            let wait = params.get("wait").and_then(Value::as_bool).unwrap_or(false);
            let outcome = ctx
                .team
                .send_human_message_with_options(
                    channel_id,
                    thread_id,
                    content,
                    reply_to_message_id,
                    images,
                    wait,
                )
                .await?;
            serde_json::to_value(outcome).map_err(|error| error.to_string())
        }
        "team.stop" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let thread_id = params
                .get("thread_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let stopped = ctx.team.stop_channel_thread(channel_id, thread_id).await?;
            Ok(Value::Bool(stopped))
        }
        "task.list" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let tasks = ctx.team.list_tasks(channel_id).await?;
            serde_json::to_value(tasks).map_err(|error| error.to_string())
        }
        "task.list_all" => {
            let tasks = ctx.team.list_all_tasks().await?;
            serde_json::to_value(tasks).map_err(|error| error.to_string())
        }
        "task.upsert" => {
            let status_note = params
                .get("status_note")
                .and_then(Value::as_str)
                .map(str::to_string);
            let value = params.get("task").cloned().unwrap_or(params);
            let task: pig_protocol::Task = serde_json::from_value(value)
                .map_err(|error| format!("invalid team task payload: {error}"))?;
            let saved = ctx.team.upsert_task_with_note(task, status_note).await?;
            serde_json::to_value(saved).map_err(|error| error.to_string())
        }
        "task.delete" => {
            let task_id = required_str(&params, "task_id")?.to_string();
            let deleted = ctx.team.delete_task(task_id).await?;
            Ok(Value::Bool(deleted))
        }
        "task.dispatch" => {
            let task_id = required_str(&params, "task_id")?.to_string();
            let force_handoff = params
                .get("force_handoff")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let resume_existing_session = params
                .get("resume_existing_session")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let feedback_note = params
                .get("feedback_note")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let attachments: Vec<pig_protocol::TaskAttachment> = params
                .get("attachments")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| format!("invalid attachments payload: {error}"))?
                .unwrap_or_default();
            let keep_status = params
                .get("keep_status")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let steer_if_running = params
                .get("steer_if_running")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let repo_path = params
                .get("repo_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let permissions: Option<pig_protocol::PermissionSettings> = params
                .get("permissions")
                .cloned()
                .filter(|v| !v.is_null())
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| format!("invalid permissions payload: {error}"))?;
            ctx.team
                .dispatch_task(crate::team::TaskDispatchOptions {
                    task_id,
                    force_handoff,
                    resume_existing_session,
                    feedback_note,
                    attachments,
                    keep_status,
                    steer_if_running,
                    repo_path,
                    fallback_bot_id: None,
                    permissions,
                })
                .await
        }
        "task.comments.list" => {
            let task_id = required_str(&params, "task_id")?.to_string();
            let comments = ctx.team.list_task_comments(task_id).await?;
            serde_json::to_value(comments).map_err(|error| error.to_string())
        }
        "task.comments.add" => {
            let task_id = required_str(&params, "task_id")?.to_string();
            let content = params
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let attachments: Vec<pig_protocol::TaskAttachment> = params
                .get("attachments")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| format!("invalid attachments payload: {error}"))?
                .unwrap_or_default();
            let notify_channel = params
                .get("notify_channel")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let author_kind = match params
                .get("author_kind")
                .and_then(Value::as_str)
                .unwrap_or("human")
            {
                "system" => pig_protocol::TeamSenderKind::System,
                "bot" => pig_protocol::TeamSenderKind::Bot,
                _ => pig_protocol::TeamSenderKind::Human,
            };
            let comment = ctx
                .team
                .add_task_comment(task_id, content, attachments, notify_channel, author_kind)
                .await?;
            serde_json::to_value(comment).map_err(|error| error.to_string())
        }
        "task.comments.delete" => {
            let comment_id = required_str(&params, "comment_id")?.to_string();
            let deleted = ctx.team.delete_task_comment(comment_id).await?;
            Ok(Value::Bool(deleted))
        }
        "task.attachment.upload" => {
            let name = required_str(&params, "name")?.to_string();
            let mime = params
                .get("mime")
                .and_then(Value::as_str)
                .unwrap_or("application/octet-stream")
                .to_string();
            let data_base64 = required_str(&params, "data_base64")?.to_string();
            let attachment = ctx
                .team
                .upload_task_attachment(name, mime, data_base64)
                .await?;
            serde_json::to_value(attachment).map_err(|error| error.to_string())
        }
        "task.attachment.import_path" => {
            let path = required_str(&params, "path")?.to_string();
            let attachment = ctx.team.import_task_attachment_path(path).await?;
            serde_json::to_value(attachment).map_err(|error| error.to_string())
        }
        "task.attachment.data_url" => {
            let path = required_str(&params, "path")?.to_string();
            let mime = params
                .get("mime")
                .and_then(Value::as_str)
                .map(str::to_string);
            let url = ctx.team.read_task_attachment_data_url(path, mime).await?;
            Ok(Value::String(url))
        }
        "task.prepare_worktree" => {
            let task_id = required_str(&params, "task_id")?.to_string();
            let repo_path = params
                .get("repo_path")
                .and_then(Value::as_str)
                .map(str::to_string);
            let base_ref = params
                .get("base_ref")
                .and_then(Value::as_str)
                .map(str::to_string);
            let session_id = params
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let bot_id = params
                .get("bot_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.team
                .prepare_task_worktree(task_id, repo_path, base_ref, session_id, bot_id)
                .await
        }
        "task.worktree_status" => {
            let task_id = required_str(&params, "task_id")?.to_string();
            let status = ctx.team.get_task_worktree_status(task_id).await?;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "task.worktree_diff" => {
            let task_id = required_str(&params, "task_id")?.to_string();
            let path = required_str(&params, "path")?.to_string();
            let diff = ctx.team.get_task_worktree_diff(task_id, path).await?;
            serde_json::to_value(diff).map_err(|error| error.to_string())
        }
        "task.review_accept" => {
            let task_id = required_str(&params, "task_id")?.to_string();
            let action = params
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("done_only")
                .to_string();
            let commit_message = params
                .get("commit_message")
                .and_then(Value::as_str)
                .map(str::to_string);
            ctx.team
                .accept_task_review(task_id, action, commit_message)
                .await
        }
        "team.memory.inspect" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let inspection = ctx.team.inspect_memory(channel_id).await?;
            serde_json::to_value(inspection).map_err(|error| error.to_string())
        }
        "team.memory.save" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let path = required_str(&params, "path")?.to_string();
            let content = required_str(&params, "content")?.to_string();
            let report = ctx.team.save_memory(channel_id, path, content).await?;
            Ok(serde_json::json!({
                "redacted_count": report.redacted_count,
                "archived_entries": report.archived_entries,
                "budget": report.budget,
            }))
        }
        "team.memory.delete" => {
            let channel_id = required_str(&params, "channel_id")?.to_string();
            let path = required_str(&params, "path")?.to_string();
            let deleted = ctx.team.delete_memory(channel_id, path).await?;
            Ok(Value::Bool(deleted))
        }
        "assignment.list" => {
            let channel_id = params
                .get("channel_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            let list = ctx.team.list_assignments(channel_id, limit).await?;
            serde_json::to_value(list).map_err(|error| error.to_string())
        }
        "assignment.events" => {
            let assignment_id = required_str(&params, "assignment_id")?.to_string();
            let list = ctx.team.list_assignment_events(assignment_id).await?;
            serde_json::to_value(list).map_err(|error| error.to_string())
        }
        "worktree.list" => {
            let data_dir = ctx.data_dir.clone();
            let repo_root_arg = params
                .get("repo_root")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let statuses = tokio::task::spawn_blocking(move || -> Result<Vec<pig_protocol::WorktreeStatus>, String> {
                let store = pig_core::store::Store::open(&data_dir)?;
                let repo_filter = match &repo_root_arg {
                    Some(path) => pig_core::worktree::resolve_repo_root(path).ok(),
                    None => None,
                };
                let entries = if repo_root_arg.is_some() && repo_filter.is_none() {
                    Vec::new()
                } else {
                    store.list_worktrees(repo_filter.as_deref())
                };
                Ok(entries
                    .iter()
                    .map(pig_core::worktree::inspect_worktree)
                    .collect())
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(statuses).map_err(|error| error.to_string())
        }
        "worktree.create" => {
            let data_dir = ctx.data_dir.clone();
            let repo_path = PathBuf::from(required_str(&params, "repo_path")?);
            let task = params
                .get("task")
                .and_then(Value::as_str)
                .map(str::to_string);
            let base_ref = params
                .get("base_ref")
                .and_then(Value::as_str)
                .map(str::to_string);
            let session_id = params
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let bot_id = params
                .get("bot_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            let status = tokio::task::spawn_blocking(move || -> Result<pig_protocol::WorktreeStatus, String> {
                let wt = pig_core::worktree::create_worktree(
                    &data_dir,
                    &repo_path,
                    task.as_deref(),
                    base_ref.as_deref(),
                    session_id.as_deref(),
                    bot_id.as_deref(),
                )?;
                let store = pig_core::store::Store::open(&data_dir)?;
                store.insert_worktree(&wt)?;
                Ok(pig_core::worktree::inspect_worktree(&wt))
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "worktree.diff" => {
            let data_dir = ctx.data_dir.clone();
            let id = required_str(&params, "id")?.to_string();
            let path = required_str(&params, "path")?.to_string();
            let diff = tokio::task::spawn_blocking(
                move || -> Result<pig_protocol::WorktreeFileDiff, String> {
                    let store = pig_core::store::Store::open(&data_dir)?;
                    let wt = store
                        .get_worktree(&id)
                        .ok_or_else(|| format!("managed worktree `{id}` not found"))?;
                    pig_core::worktree::read_worktree_file_diff(&wt, &path)
                },
            )
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(diff).map_err(|error| error.to_string())
        }
        "worktree.merge" => {
            let data_dir = ctx.data_dir.clone();
            let id = required_str(&params, "id")?.to_string();
            let commit_message = params
                .get("commit_message")
                .and_then(Value::as_str)
                .map(str::to_string);
            let cleanup = params
                .get("cleanup")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let result = tokio::task::spawn_blocking(move || -> Result<pig_protocol::WorktreeMergeResult, String> {
                let store = pig_core::store::Store::open(&data_dir)?;
                let wt = store
                    .get_worktree(&id)
                    .ok_or_else(|| format!("managed worktree `{id}` not found"))?;
                let outcome = pig_core::worktree::merge_worktree(&wt, commit_message.as_deref(), cleanup)?;
                if outcome.removed_worktree {
                    let _ = store.delete_worktree(&id);
                }
                Ok(outcome)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "worktree.discard" => {
            let data_dir = ctx.data_dir.clone();
            let id = required_str(&params, "id")?.to_string();
            let delete_branch = params
                .get("delete_branch")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let store = pig_core::store::Store::open(&data_dir)?;
                let wt = store
                    .get_worktree(&id)
                    .ok_or_else(|| format!("managed worktree `{id}` not found"))?;
                pig_core::worktree::discard_worktree(&wt, delete_branch)?;
                let _ = store.delete_worktree(&id);
                Ok(())
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(Value::Bool(true))
        }
        "worktree.prune" => {
            let repo_root = params
                .get("repo_root")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let delete_branches = params
                .get("delete_branches")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let data_dir = ctx.data_dir.clone();
            let result = tokio::task::spawn_blocking(
                move || -> Result<pig_protocol::WorktreePruneResult, String> {
                    let store = pig_core::store::Store::open(&data_dir)?;
                    let repo_filter = match repo_root.as_deref() {
                        Some(path) => pig_core::worktree::resolve_repo_root(path).ok(),
                        None => None,
                    };
                    let worktrees = store.list_worktrees(repo_filter.as_deref());
                    let active_session_ids: std::collections::HashSet<String> = store
                        .sorted_sessions()
                        .into_iter()
                        .filter(|meta| !meta.archived)
                        .map(|meta| meta.id)
                        .collect();
                    let pruned = pig_core::worktree::prune_worktrees_excluding(
                        &worktrees,
                        delete_branches,
                        &active_session_ids,
                    );
                    for id in &pruned.removed_ids {
                        let _ = store.delete_worktree(id);
                    }
                    Ok(pruned)
                },
            )
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "remote_devices.list" => {
            let list = ctx.remote_devices.list();
            serde_json::to_value(list).map_err(|error| error.to_string())
        }
        "remote_devices.discover" => {
            let mgr = ctx.remote_devices.clone();
            let discovered = tokio::task::spawn_blocking(move || mgr.discover())
                .await
                .map_err(|error| error.to_string())?;
            serde_json::to_value(discovered).map_err(|error| error.to_string())
        }
        "remote_devices.add" => {
            let input: RemoteDeviceInput =
                serde_json::from_value(params).map_err(|error| error.to_string())?;
            let device = ctx.remote_devices.add(input)?;
            serde_json::to_value(device).map_err(|error| error.to_string())
        }
        "remote_devices.update" => {
            let input: RemoteDeviceInput =
                serde_json::from_value(params).map_err(|error| error.to_string())?;
            let device = ctx.remote_devices.update(input)?;
            serde_json::to_value(device).map_err(|error| error.to_string())
        }
        "remote_devices.delete" => {
            let id = required_str(&params, "id")?;
            let removed = ctx.remote_devices.delete(id)?;
            Ok(Value::Bool(removed))
        }
        "remote_devices.connect" => {
            let id = required_str(&params, "id")?;
            let device = ctx.remote_devices.trigger_connect(id)?;
            serde_json::to_value(device).map_err(|error| error.to_string())
        }
        "git.stage" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let paths = optional_string_vec(&params, "paths");
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_stage_with_env(&env, &cwd, &paths)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(json!({ "ok": true }))
        }
        "git.unstage" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let paths = optional_string_vec(&params, "paths");
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_unstage_with_env(&env, &cwd, &paths)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(json!({ "ok": true }))
        }
        "git.discard" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let paths = optional_string_vec(&params, "paths");
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_discard_with_env(&env, &cwd, &paths)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(json!({ "ok": true }))
        }
        "git.commit" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let message = required_str(&params, "message")?.to_string();
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let commit = tokio::task::spawn_blocking(move || -> Result<pig_core::git::GitCommit, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_commit_with_env(&env, &cwd, &message)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(commit).map_err(|error| error.to_string())
        }
        "git.push" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let result = tokio::task::spawn_blocking(move || -> Result<pig_core::git::GitPushResult, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_push_with_env(&env, &cwd)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "git.fetch" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let result = tokio::task::spawn_blocking(move || -> Result<pig_core::git::GitSyncResult, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_fetch_with_env(&env, &cwd)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "git.pull" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let rebase = params.get("rebase").and_then(Value::as_bool).unwrap_or(false);
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let result = tokio::task::spawn_blocking(move || -> Result<pig_core::git::GitSyncResult, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_pull_with_env(&env, &cwd, rebase)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(result).map_err(|error| error.to_string())
        }
        "git.create_branch" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let name = required_str(&params, "name")?.to_string();
            let start_point = optional_trimmed_str(&params, "start_point");
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let branch = tokio::task::spawn_blocking(move || -> Result<String, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_create_branch_with_env(&env, &cwd, &name, start_point.as_deref())
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(json!({ "branch": branch }))
        }
        "git.delete_branch" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let name = required_str(&params, "name")?.to_string();
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_delete_branch_with_env(&env, &cwd, &name)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(json!({ "ok": true }))
        }
        "git.draft_pr" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let draft = tokio::task::spawn_blocking(move || -> Result<pig_core::git::GitPrDraft, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_draft_pr_with_env(&env, &cwd)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(draft).map_err(|error| error.to_string())
        }
        "git.create_pr" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let title = required_str(&params, "title")?.to_string();
            let body = params.get("body").and_then(Value::as_str).unwrap_or("").to_string();
            let base = optional_trimmed_str(&params, "base");
            let draft = params.get("draft").and_then(Value::as_bool).unwrap_or(false);
            let push_if_needed = params
                .get("push_if_needed")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let pr = tokio::task::spawn_blocking(move || -> Result<pig_core::git::GitPrStatus, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_create_pr_with_env(
                    &env,
                    &cwd,
                    &title,
                    &body,
                    base.as_deref(),
                    draft,
                    push_if_needed,
                )
                .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(pr).map_err(|error| error.to_string())
        }
        "git.draft_commit_message" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let message = tokio::task::spawn_blocking(move || -> Result<String, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_draft_commit_message_with_env(&env, &cwd)
                    .map_err(core_error_message)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(json!({ "message": message }))
        }
        "git.pr_status" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let status = tokio::task::spawn_blocking(move || -> Result<Option<pig_core::git::GitPrStatus>, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                Ok(pig_core::git::git_pr_status_with_env(&env, &cwd))
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(status).map_err(|error| error.to_string())
        }
        "git.pr_failed_logs" => {
            let cwd = PathBuf::from(required_str(&params, "cwd")?);
            let remote_device_id = optional_trimmed_str(&params, "remote_device_id");
            let remote_devices = ctx.remote_devices.clone();
            let logs = tokio::task::spawn_blocking(move || -> Result<pig_core::git::GitPrFailedLogs, String> {
                let env = resolve_git_env(&remote_devices, remote_device_id.as_deref())?;
                pig_core::git::git_pr_failed_logs_with_env(&env, &cwd)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(logs).map_err(|error| error.to_string())
        }
        "mcp.list" => {
            let data_dir = ctx.data_dir.clone();
            let workspace = params
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != ".")
                .map(PathBuf::from)
                .or_else(|| Some(ctx.cwd.clone()));
            let records = tokio::task::spawn_blocking(move || {
                let trusted = workspace.as_deref().is_some_and(|ws| {
                    pig_core::config::load(&data_dir.join("config.toml"))
                        .map(|cfg| pig_core::config::config_trusts_workspace(&cfg, ws))
                        .unwrap_or(false)
                });
                pig_core::mcp::list_configured_servers(&data_dir, workspace.as_deref(), trusted)
            })
            .await
            .map_err(|error| error.to_string())?;
            serde_json::to_value(records).map_err(|error| error.to_string())
        }
        "mcp.upsert" => {
            let input: pig_core::mcp::McpServerUpsertInput =
                serde_json::from_value(params).map_err(|error| format!("invalid mcp server input: {error}"))?;
            let data_dir = ctx.data_dir.clone();
            let record = tokio::task::spawn_blocking(move || {
                pig_core::mcp::upsert_user_server(&data_dir, input)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(record).map_err(|error| error.to_string())
        }
        "mcp.delete" => {
            let name = required_str(&params, "name")?.to_string();
            let data_dir = ctx.data_dir.clone();
            let removed = tokio::task::spawn_blocking(move || {
                pig_core::mcp::delete_user_server(&data_dir, &name)
            })
            .await
            .map_err(|error| error.to_string())??;
            Ok(Value::Bool(removed))
        }
        "mcp.set_disabled" => {
            let name = required_str(&params, "name")?.to_string();
            let disabled = params
                .get("disabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing bool parameter `disabled`".to_string())?;
            let data_dir = ctx.data_dir.clone();
            let record = tokio::task::spawn_blocking(move || {
                pig_core::mcp::set_user_server_disabled(&data_dir, &name, disabled)
            })
            .await
            .map_err(|error| error.to_string())??;
            serde_json::to_value(record).map_err(|error| error.to_string())
        }
        "workspace.context_info" => {
            let data_dir = ctx.data_dir.clone();
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != ".")
                .map(PathBuf::from)
                .unwrap_or_else(|| ctx.cwd.clone());
            let info = tokio::task::spawn_blocking(move || {
                let config = pig_core::config::load(&data_dir.join("config.toml"))
                    .unwrap_or_default();
                let trusted = pig_core::config::config_trusts_workspace(&config, &cwd);
                let agents_md: Vec<Value> = pig_core::list_agents_md_entries(&data_dir, &cwd)
                    .into_iter()
                    .map(|(label, path)| {
                        json!({
                            "label": label,
                            "path": path.display().to_string(),
                        })
                    })
                    .collect();
                let mem_path = pig_core::memory::workspace_memory_dir(&data_dir, &cwd).join("MEMORY.md");
                let (mem_exists, mem_lines, mem_preview) = match std::fs::read_to_string(&mem_path) {
                    Ok(content) => {
                        let lines: Vec<&str> = content.lines().collect();
                        let mut preview: String = lines
                            .iter()
                            .take(40)
                            .copied()
                            .collect::<Vec<_>>()
                            .join("\n");
                        if preview.len() > 4000 {
                            let boundary = preview.floor_char_boundary(4000);
                            preview.truncate(boundary);
                            preview.push_str("\n...");
                        }
                        (true, lines.len(), preview)
                    }
                    Err(_) => (false, 0, String::new()),
                };
                let mcp_servers =
                    pig_core::mcp::list_configured_servers(&data_dir, Some(&cwd), trusted);
                let hooks = &config.hooks;
                let hook_counts = json!({
                    "session_start": hooks.session_start.len(),
                    "user_prompt_submit": hooks.user_prompt_submit.len(),
                    "pre_tool_use": hooks.pre_tool_use.len(),
                    "permission_request": hooks.permission_request.len(),
                    "post_tool_use": hooks.post_tool_use.len(),
                    "post_tool_use_failure": hooks.post_tool_use_failure.len(),
                    "stop": hooks.stop.len(),
                });
                let hook_total = hooks.session_start.len()
                    + hooks.user_prompt_submit.len()
                    + hooks.pre_tool_use.len()
                    + hooks.permission_request.len()
                    + hooks.post_tool_use.len()
                    + hooks.post_tool_use_failure.len()
                    + hooks.stop.len();
                json!({
                    "cwd": cwd.display().to_string(),
                    "trusted": trusted,
                    "agents_md": agents_md,
                    "memory": {
                        "path": mem_path.display().to_string(),
                        "exists": mem_exists,
                        "lines": mem_lines,
                        "max_lines": pig_core::memory::MEMORY_MAX_LINES,
                        "preview": mem_preview,
                    },
                    "mcp_servers": mcp_servers,
                    "hooks": {
                        "enabled": hooks.enabled,
                        "total": hook_total,
                        "counts": hook_counts,
                    }
                })
            })
            .await
            .map_err(|error| error.to_string())?;
            Ok(info)
        }
        other => Err(format!("unknown daemon rpc method: {other}")),
    }
}

fn required_str<'a>(params: &'a Value, field: &str) -> Result<&'a str, String> {
    params
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string parameter `{field}`"))
}

fn required_u32(params: &Value, field: &str) -> Result<u32, String> {
    params
        .get(field)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| format!("missing u32 parameter `{field}`"))
}

fn optional_trimmed_str(params: &Value, field: &str) -> Option<String> {
    params
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn optional_string_vec(params: &Value, field: &str) -> Vec<String> {
    params
        .get(field)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn resolve_git_env(
    remote_devices: &RemoteDeviceManager,
    remote_device_id: Option<&str>,
) -> Result<pig_core::job::ExecutionEnvironment, String> {
    match remote_device_id {
        Some(device_id) => remote_devices.resolve_environment(device_id),
        None => Ok(pig_core::job::ExecutionEnvironment::local()),
    }
}

fn core_error_message(error: pig_protocol::CoreError) -> String {
    match error.semantic_error() {
        pig_protocol::CoreError::Internal { detail }
        | pig_protocol::CoreError::PluginInvalidInput { detail }
        | pig_protocol::CoreError::GitSpawn { detail }
        | pig_protocol::CoreError::GitCheckout { detail } => detail.clone(),
        other => format!("{other:?}"),
    }
}

fn resolve_existing_path(raw: &str, cwd: &Path) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() || path.exists() {
        return path;
    }
    let from_cwd = cwd.join(&path);
    if from_cwd.exists() {
        return from_cwd;
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(5) {
            let candidate = ancestor.join(&path);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    path
}

const MAX_PLUGIN_PACKAGE_UPLOAD_BYTES: usize = 32 * 1024 * 1024;
const MAX_PLUGIN_ROOT_UPLOAD_BYTES: usize = 1024 * 1024;

struct TempDirGuard(Option<PathBuf>);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn sanitize_upload_filename(raw: Option<&str>, fallback: &str) -> String {
    let base = raw
        .and_then(|value| Path::new(value).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
        .take(120)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        fallback.to_string()
    } else {
        cleaned
    }
}

fn write_uploaded_plugin_file(
    staging_dir: &mut Option<PathBuf>,
    b64: &str,
    name: Option<&str>,
    fallback: &str,
    max_bytes: usize,
) -> Result<PathBuf, String> {
    let bytes = pig_utils::image::base64_decode(b64)?;
    if bytes.is_empty() {
        return Err(format!("uploaded file `{fallback}` is empty"));
    }
    if bytes.len() > max_bytes {
        return Err(format!(
            "uploaded file `{fallback}` exceeds maximum allowed size ({max_bytes} bytes)"
        ));
    }
    let dir = if let Some(existing) = staging_dir.as_ref() {
        existing.clone()
    } else {
        let created =
            std::env::temp_dir().join(format!("pig-plugin-install-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&created)
            .map_err(|error| format!("create plugin staging dir: {error}"))?;
        *staging_dir = Some(created.clone());
        created
    };
    let filename = sanitize_upload_filename(name, fallback);
    let target = dir.join(filename);
    std::fs::write(&target, &bytes)
        .map_err(|error| format!("write uploaded plugin file: {error}"))?;
    Ok(target)
}

fn install_plugin_from_paths_or_uploads(
    plugins: &pig_plugin_host::PluginSystemManager,
    package_path: Option<PathBuf>,
    package_b64: Option<&str>,
    package_name: Option<&str>,
    root_path: Option<PathBuf>,
    root_b64: Option<&str>,
    root_name: Option<&str>,
) -> Result<Value, String> {
    let mut staging = TempDirGuard(None);
    let package = match (package_b64, package_path) {
        (Some(b64), _) => write_uploaded_plugin_file(
            &mut staging.0,
            b64,
            package_name,
            "plugin.pigpkg",
            MAX_PLUGIN_PACKAGE_UPLOAD_BYTES,
        )?,
        (None, Some(path)) => path,
        (None, None) => return Err("missing parameter `package`".to_string()),
    };
    let root = match (root_b64, root_path) {
        (Some(b64), _) => write_uploaded_plugin_file(
            &mut staging.0,
            b64,
            root_name,
            "root.pub",
            MAX_PLUGIN_ROOT_UPLOAD_BYTES,
        )?,
        (None, Some(path)) => path,
        (None, None) => return Err("missing parameter `root`".to_string()),
    };
    plugins.install(&package, &root)
}

fn read_file_preview(path: &str, cwd: &Path) -> Result<Value, String> {
    let path = PathBuf::from(path);
    let path = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    const LIMIT: usize = 2 * 1024 * 1024;
    let truncated = bytes.len() > LIMIT;
    let content = String::from_utf8_lossy(&bytes[..bytes.len().min(LIMIT)]).into_owned();
    Ok(json!({ "content": content, "truncated": truncated }))
}

fn read_remote_file_preview(
    remote_devices: &crate::remote_devices::RemoteDeviceManager,
    device_id: &str,
    path: &str,
    cwd: &Path,
) -> Result<Value, String> {
    let env = remote_devices.resolve_environment(device_id)?;
    let full = match env.capabilities().path_style {
        pig_core::job::PathStyle::Posix => {
            if path.starts_with('/') {
                PathBuf::from(path)
            } else {
                let base = cwd.to_string_lossy();
                let base_trimmed = base.trim_end_matches('/');
                let rel_trimmed = path.trim_start_matches('/');
                if base_trimmed.is_empty() {
                    PathBuf::from(format!("/{rel_trimmed}"))
                } else {
                    PathBuf::from(format!("{base_trimmed}/{rel_trimmed}"))
                }
            }
        }
        pig_core::job::PathStyle::Windows => {
            let p = PathBuf::from(path);
            if p.is_absolute() { p } else { cwd.join(p) }
        }
    };
    const LIMIT: u64 = 2 * 1024 * 1024;
    let bytes = env
        .fs
        .read_bytes_bounded(&full, LIMIT)
        .map_err(|error| format!("{}: {error}", full.display()))?;
    let truncated = bytes.len() > LIMIT as usize;
    let content =
        String::from_utf8_lossy(&bytes[..bytes.len().min(LIMIT as usize)]).into_owned();
    Ok(json!({ "content": content, "truncated": truncated }))
}

fn list_remote_directory(
    remote_devices: &crate::remote_devices::RemoteDeviceManager,
    device_id: &str,
    requested: Option<&Path>,
    include_files: bool,
) -> Result<Value, String> {
    let env = remote_devices.resolve_environment(device_id)?;
    let home = remote_devices.remote_home_dir(device_id).ok();
    let target_str = match requested
        .map(|p| p.to_string_lossy().trim().to_string())
        .filter(|s| !s.is_empty())
    {
        Some(raw) if raw == "~" => home.clone().unwrap_or_else(|| "/".to_string()),
        Some(raw) if raw.starts_with("~/") => {
            let rest = raw.trim_start_matches("~/");
            match home.as_deref() {
                Some(h) if !h.is_empty() => format!("{}/{rest}", h.trim_end_matches('/')),
                _ => format!("/{rest}"),
            }
        }
        Some(raw) => raw,
        None => home.clone().unwrap_or_else(|| "/".to_string()),
    };
    let target = pig_utils::paths::normalize_remote_workspace_path(Path::new(&target_str));
    let resolved = env
        .fs
        .canonicalize(&target)
        .unwrap_or_else(|_| target.clone());
    let resolved_str = match env.capabilities().path_style {
        pig_core::job::PathStyle::Posix => {
            let s = resolved.to_string_lossy().replace('\\', "/");
            if s.is_empty() { "/".to_string() } else { s }
        }
        pig_core::job::PathStyle::Windows => resolved.display().to_string(),
    };
    let dir_entries = env
        .fs
        .read_dir(&resolved)
        .map_err(|error| format!("{resolved_str}: {error}"))?;
    let mut entries = Vec::new();
    for entry in dir_entries {
        if !include_files && !entry.is_dir {
            continue;
        }
        let entry_path = match env.capabilities().path_style {
            pig_core::job::PathStyle::Posix => {
                let raw = entry.path.to_string_lossy().replace('\\', "/");
                if raw.starts_with('/') {
                    raw
                } else {
                    let base = resolved_str.trim_end_matches('/');
                    format!("{base}/{}", entry.name)
                }
            }
            pig_core::job::PathStyle::Windows => entry.path.display().to_string(),
        };
        entries.push(DirectoryEntry {
            name: entry.name,
            path: entry_path,
            is_dir: entry.is_dir,
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    let parent = match env.capabilities().path_style {
        pig_core::job::PathStyle::Posix => {
            if resolved_str == "/" {
                None
            } else {
                let trimmed = resolved_str.trim_end_matches('/');
                match trimmed.rfind('/') {
                    Some(0) => Some("/".to_string()),
                    Some(idx) => Some(trimmed[..idx].to_string()),
                    None => None,
                }
            }
        }
        pig_core::job::PathStyle::Windows => resolved
            .parent()
            .map(|parent| parent.display().to_string()),
    };
    let mut roots = match env.capabilities().path_style {
        pig_core::job::PathStyle::Posix => vec!["/".to_string()],
        pig_core::job::PathStyle::Windows => filesystem_roots(),
    };
    if let Some(h) = home.filter(|h| !h.is_empty() && !roots.contains(h)) {
        roots.push(h);
    }
    Ok(json!({
        "path": resolved_str,
        "parent": parent,
        "entries": entries,
        "roots": roots,
    }))
}

fn list_directory(path: &Path, include_files: bool) -> Result<Value, String> {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    let resolved = {
        let s = resolved.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            PathBuf::from(stripped)
        } else {
            resolved
        }
    };
    let mut entries = Vec::new();
    let read_dir =
        std::fs::read_dir(&resolved).map_err(|error| format!("{}: {error}", resolved.display()))?;
    for entry in read_dir.filter_map(Result::ok) {
        let entry_path = entry.path();
        let is_dir = entry
            .file_type()
            .map(|ft| ft.is_dir())
            .unwrap_or_else(|_| entry_path.is_dir());
        if !include_files && !is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        entries.push(DirectoryEntry {
            name,
            path: entry_path.display().to_string(),
            is_dir,
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    let parent = resolved
        .parent()
        .map(|parent| parent.display().to_string());
    let roots = filesystem_roots();
    Ok(json!({
        "path": resolved.display().to_string(),
        "parent": parent,
        "entries": entries,
        "roots": roots,
    }))
}

fn filesystem_roots() -> Vec<String> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z')
            .filter_map(|drive| {
                let candidate = format!("{}:\\", drive as char);
                Path::new(&candidate).exists().then_some(candidate)
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        let mut roots = vec!["/".to_string()];
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home).display().to_string();
            if !home.is_empty() && home != "/" {
                roots.push(home);
            }
        }
        roots
    }
}

fn load_session_image(
    data_dir: &Path,
    session_id: &str,
    image_number: u32,
) -> Result<(Vec<u8>, String), String> {
    let directory = data_dir
        .join("sessions")
        .join(format!("{session_id}.media"));
    let expected = image_number.to_string();
    let path = std::fs::read_dir(&directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_stem()
                .is_some_and(|stem| stem == expected.as_str())
        })
        .ok_or_else(|| format!("image {image_number} not found"))?;
    let mime = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => "image/png",
    };
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok((bytes, mime.to_string()))
}

fn optional_non_empty_str(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

async fn load_pricing_for_usage(
    cache_path: &Path,
    force_refresh: bool,
    selftest: bool,
) -> (
    std::collections::HashMap<String, pig_protocol::ModelRegistryInfo>,
    Option<u64>,
) {
    let loaded = tokio::task::spawn_blocking({
        let cache_path = cache_path.to_path_buf();
        move || pig_core::models_registry::load_cache(&cache_path)
    })
    .await
    .ok()
    .flatten();

    if force_refresh && !selftest {
        if let Ok(fetched) = pig_core::models_registry::fetch_index().await {
            let now = pig_core::models_registry::unix_now();
            let path = cache_path.to_path_buf();
            let for_save = fetched.clone();
            let _ = tokio::task::spawn_blocking(move || {
                pig_core::models_registry::save_cache(&path, now, &for_save)
            })
            .await;
            return (fetched, Some(now));
        }
    }

    match loaded {
        Some((fetched_at, index)) => (index, Some(fetched_at)),
        None => {
            if !selftest {
                let path = cache_path.to_path_buf();
                tokio::spawn(async move {
                    if let Ok(fetched) = pig_core::models_registry::fetch_index().await {
                        let now = pig_core::models_registry::unix_now();
                        let _ = tokio::task::spawn_blocking(move || {
                            pig_core::models_registry::save_cache(&path, now, &fetched)
                        })
                        .await;
                    }
                });
            }
            (std::collections::HashMap::new(), None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_upload_filename_strips_traversal_and_falls_back() {
        assert_eq!(
            sanitize_upload_filename(Some("../../evil/demo.pigpkg"), "plugin.pigpkg"),
            "demo.pigpkg"
        );
        assert_eq!(
            sanitize_upload_filename(Some(".."), "root.pub"),
            "root.pub"
        );
        assert_eq!(sanitize_upload_filename(None, "root.pub"), "root.pub");
    }

    #[test]
    fn uploaded_plugin_staging_writes_and_cleans_up_on_drop() {
        let b64 = pig_utils::image::base64_encode(b"signed-plugin-bytes");
        let staged_dir: PathBuf;
        {
            let mut guard = TempDirGuard(None);
            let path = write_uploaded_plugin_file(
                &mut guard.0,
                &b64,
                Some("demo.pigpkg"),
                "plugin.pigpkg",
                MAX_PLUGIN_PACKAGE_UPLOAD_BYTES,
            )
            .expect("write uploaded plugin file");
            assert_eq!(std::fs::read(&path).expect("read back"), b"signed-plugin-bytes");
            staged_dir = guard.0.clone().expect("staging dir created");
            assert!(staged_dir.exists());
        }
        assert!(!staged_dir.exists());
    }

    #[test]
    fn uploaded_plugin_rejects_oversized_payload() {
        let b64 = pig_utils::image::base64_encode(&[1u8; 64]);
        let mut guard = TempDirGuard(None);
        let err = write_uploaded_plugin_file(&mut guard.0, &b64, Some("big.pub"), "root.pub", 32)
            .expect_err("should reject oversized upload");
        assert!(err.contains("exceeds maximum allowed size"));
        assert!(guard.0.is_none());
    }
}
