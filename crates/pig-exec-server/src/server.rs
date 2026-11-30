//! Standalone JSON-RPC stdio executor server wrapping `pig-core`'s own
//! `LocalFileSystem` and `LocalProcessService` (matching Codex's
//! `ProcessHandler { process: LocalProcess }` architecture).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pig_core::task::{
    EnvCapabilities, ExecutorFileSystem as _, ForegroundOutcome, LocalFileSystem,
    LocalProcessService, ProcessRunRequest, ProcessService as _, SandboxOverride, SandboxProfile,
    SessionToolState,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::task::AbortHandle;

use crate::protocol::{
    ERR_INVALID_PARAMS, ERR_METHOD_NOT_FOUND, ERR_SANDBOX_UNAVAILABLE, EnvHelloResponse,
    PROTOCOL_VERSION, RpcRequest, RpcResponse, RunCapturedParams, RunForegroundParams,
    WireCapturedOutput, WireForegroundOutcome, WireFsDirEntry, WireFsMetadata, b64_decode,
    b64_encode,
};

/// Thin stateless RPC handler that delegates all filesystem and process operations
/// to the target host's native [`LocalFileSystem`] and [`LocalProcessService`].
#[derive(Clone)]
pub struct ExecServerHandler {
    fs: LocalFileSystem,
    process: LocalProcessService,
    sandbox_enabled: bool,
    active_runs: Arc<Mutex<HashMap<String, AbortHandle>>>,
}

impl Default for ExecServerHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecServerHandler {
    pub fn new() -> Self {
        Self::with_sandbox(true)
    }

    pub fn with_sandbox(sandbox_enabled: bool) -> Self {
        Self {
            fs: LocalFileSystem,
            process: LocalProcessService,
            sandbox_enabled,
            active_runs: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn capabilities(&self) -> EnvCapabilities {
        let mut caps = EnvCapabilities::local_host();
        if !self.sandbox_enabled {
            caps.supports_sandbox = false;
            caps.sandbox_backend = None;
            caps.supports_network_isolation = false;
        }
        caps.supports_exec_server_rpc = true;
        caps
    }

    pub async fn handle_request(&self, req: RpcRequest) -> RpcResponse {
        let id = req.id;
        match req.method.as_str() {
            "env.hello" => {
                let hello = EnvHelloResponse {
                    protocol_version: PROTOCOL_VERSION.to_string(),
                    capabilities: self.capabilities(),
                };
                RpcResponse::ok(id, serde_json::to_value(hello).unwrap_or(Value::Null))
            }
            "fs.read_bytes_bounded" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                let max_bytes = req
                    .params
                    .get("max_bytes")
                    .and_then(Value::as_u64)
                    .unwrap_or(10 * 1024 * 1024);
                match self.fs.read_bytes_bounded(&PathBuf::from(path), max_bytes) {
                    Ok(bytes) => RpcResponse::ok(id, json!({ "data_b64": b64_encode(&bytes) })),
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "fs.read_all" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                match self.fs.read_all(&PathBuf::from(path)) {
                    Ok(bytes) => RpcResponse::ok(id, json!({ "data_b64": b64_encode(&bytes) })),
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "fs.write_atomic" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                let Some(data_b64) = req.params.get("data_b64").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `data_b64`");
                };
                let bytes = match b64_decode(data_b64) {
                    Ok(bytes) => bytes,
                    Err(error) => return RpcResponse::err(id, ERR_INVALID_PARAMS, error),
                };
                match self.fs.write_atomic(&PathBuf::from(path), &bytes) {
                    Ok(()) => RpcResponse::ok(id, json!({ "ok": true })),
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "fs.metadata" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                match self.fs.metadata(&PathBuf::from(path)) {
                    Ok(meta) => RpcResponse::ok(
                        id,
                        serde_json::to_value(WireFsMetadata::from(meta)).unwrap_or(Value::Null),
                    ),
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "fs.symlink_metadata" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                match self.fs.symlink_metadata(&PathBuf::from(path)) {
                    Ok(meta) => RpcResponse::ok(
                        id,
                        serde_json::to_value(WireFsMetadata::from(meta)).unwrap_or(Value::Null),
                    ),
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "fs.canonicalize" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                match self.fs.canonicalize(&PathBuf::from(path)) {
                    Ok(resolved) => {
                        RpcResponse::ok(id, json!({ "path": resolved.display().to_string() }))
                    }
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "fs.create_dir_all" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                match self.fs.create_dir_all(&PathBuf::from(path)) {
                    Ok(()) => RpcResponse::ok(id, json!({ "ok": true })),
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "fs.remove_file" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                match self.fs.remove_file(&PathBuf::from(path)) {
                    Ok(()) => RpcResponse::ok(id, json!({ "ok": true })),
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "fs.read_dir" => {
                let Some(path) = req.params.get("path").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `path`");
                };
                match self.fs.read_dir(&PathBuf::from(path)) {
                    Ok(entries) => {
                        let wire: Vec<WireFsDirEntry> =
                            entries.into_iter().map(WireFsDirEntry::from).collect();
                        RpcResponse::ok(id, json!({ "entries": wire }))
                    }
                    Err(error) => RpcResponse::io_err(id, &error),
                }
            }
            "process.run_captured" => {
                let params: RunCapturedParams = match serde_json::from_value(req.params) {
                    Ok(p) => p,
                    Err(error) => {
                        return RpcResponse::err(
                            id,
                            ERR_INVALID_PARAMS,
                            format!("invalid run_captured params: {error}"),
                        );
                    }
                };
                let process = self.process;
                let result = tokio::task::spawn_blocking(move || {
                    let arg_refs: Vec<&str> = params.args.iter().map(String::as_str).collect();
                    let env_refs: Vec<(&str, &str)> = params
                        .env_vars
                        .iter()
                        .map(|(k, v)| (k.as_str(), v.as_str()))
                        .collect();
                    process.run_captured(
                        &PathBuf::from(&params.workdir),
                        &params.program,
                        &arg_refs,
                        &env_refs,
                        Duration::from_millis(params.timeout_ms),
                    )
                })
                .await;
                match result {
                    Ok(Ok(out)) => {
                        let wire = WireCapturedOutput {
                            status_code: out.status_code,
                            stdout_b64: b64_encode(&out.stdout),
                            stderr_b64: b64_encode(&out.stderr),
                        };
                        RpcResponse::ok(id, serde_json::to_value(wire).unwrap_or(Value::Null))
                    }
                    Ok(Err(error)) => RpcResponse::io_err(id, &error),
                    Err(error) => RpcResponse::err(id, -32000, error.to_string()),
                }
            }
            "process.run_foreground" => {
                let params: RunForegroundParams = match serde_json::from_value(req.params) {
                    Ok(p) => p,
                    Err(error) => {
                        return RpcResponse::err(
                            id,
                            ERR_INVALID_PARAMS,
                            format!("invalid run_foreground params: {error}"),
                        );
                    }
                };
                let caps = self.capabilities();
                if params.require_sandbox && !caps.supports_sandbox {
                    return RpcResponse::err(
                        id,
                        ERR_SANDBOX_UNAVAILABLE,
                        "OS sandbox requested but unavailable on this pig-exec-server host",
                    );
                }
                let sandbox_profile = match params.sandbox_profile.as_str() {
                    "read_only" => SandboxProfile::ReadOnly,
                    "unrestricted" | "full_access" => SandboxProfile::Unrestricted,
                    _ => {
                        if !params.require_sandbox && !caps.supports_sandbox {
                            SandboxProfile::Unrestricted
                        } else {
                            SandboxProfile::WorkspaceWrite
                        }
                    }
                };
                let run_req = ProcessRunRequest {
                    workspace: PathBuf::from(&params.workspace),
                    workdir: PathBuf::from(&params.workdir),
                    command: params.command.clone(),
                    shell: pig_core::task::default_model_shell(),
                    timeout: Duration::from_millis(params.timeout_ms.max(100)),
                    sandbox_override: SandboxOverride::NoOverride,
                    sandbox_profile,
                    additional_permissions: Default::default(),
                };
                let token = params.cancel_token.clone();
                let active_runs = self.active_runs.clone();
                let process = self.process;
                let state = SessionToolState::for_test();
                let handle = tokio::spawn(async move {
                    process.run_foreground(state, run_req).await
                });
                if let Some(tok) = &token {
                    active_runs
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .insert(tok.clone(), handle.abort_handle());
                }
                let outcome = handle.await;
                if let Some(tok) = &token {
                    active_runs
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(tok);
                }
                let wire = match outcome {
                    Ok(ForegroundOutcome::Completed { output, code, .. }) => {
                        WireForegroundOutcome::Completed {
                            output,
                            code,
                            sandbox_backend: caps.sandbox_backend,
                        }
                    }
                    Ok(ForegroundOutcome::SpawnFailed { error }) => {
                        WireForegroundOutcome::Failed { message: error }
                    }
                    Ok(ForegroundOutcome::TimedOut { task_id }) => {
                        WireForegroundOutcome::TimedOut {
                            output: format!("Command timed out (backgrounded as {task_id})"),
                        }
                    }
                    Err(join_err) if join_err.is_cancelled() => WireForegroundOutcome::Cancelled {
                        partial: String::new(),
                    },
                    Err(join_err) => WireForegroundOutcome::Failed {
                        message: join_err.to_string(),
                    },
                };
                RpcResponse::ok(id, serde_json::to_value(wire).unwrap_or(Value::Null))
            }
            "process.cancel" => {
                let Some(token) = req.params.get("cancel_token").and_then(Value::as_str) else {
                    return RpcResponse::err(id, ERR_INVALID_PARAMS, "missing `cancel_token`");
                };
                let handle = self
                    .active_runs
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(token);
                let cancelled = if let Some(h) = handle {
                    h.abort();
                    true
                } else {
                    false
                };
                RpcResponse::ok(id, json!({ "cancelled": cancelled }))
            }
            _ => RpcResponse::err(
                id,
                ERR_METHOD_NOT_FOUND,
                format!("unknown method `{}`", req.method),
            ),
        }
    }
}

/// Run the NDJSON JSON-RPC server loop over stdin/stdout until EOF.
pub async fn serve_stdio() -> std::io::Result<()> {
    serve_stdio_with_sandbox(true).await
}

/// Run the NDJSON JSON-RPC server loop over stdin/stdout with explicit sandbox toggle.
pub async fn serve_stdio_with_sandbox(sandbox_enabled: bool) -> std::io::Result<()> {
    serve_streams_with_handler(
        ExecServerHandler::with_sandbox(sandbox_enabled),
        tokio::io::stdin(),
        tokio::io::stdout(),
    )
    .await
}

/// Run the NDJSON JSON-RPC server loop over arbitrary async streams (also usable in tests).
pub async fn serve_streams<R, W>(reader: R, writer: W) -> std::io::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    serve_streams_with_handler(ExecServerHandler::new(), reader, writer).await
}

pub async fn serve_streams_with_handler<R, W>(
    handler: ExecServerHandler,
    reader: R,
    writer: W,
) -> std::io::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let writer = Arc::new(tokio::sync::Mutex::new(writer));
    let mut lines = BufReader::new(reader).lines();
    let mut tasks = Vec::new();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: RpcRequest = match serde_json::from_str(trimmed) {
            Ok(req) => req,
            Err(error) => {
                let resp = RpcResponse::err(0, ERR_INVALID_PARAMS, format!("invalid JSON: {error}"));
                let mut payload = serde_json::to_string(&resp).unwrap_or_default();
                payload.push('\n');
                let mut guard = writer.lock().await;
                let _ = guard.write_all(payload.as_bytes()).await;
                let _ = guard.flush().await;
                continue;
            }
        };
        let handler = handler.clone();
        let writer = writer.clone();
        tasks.push(tokio::spawn(async move {
            let resp = handler.handle_request(req).await;
            let mut payload = serde_json::to_string(&resp).unwrap_or_default();
            payload.push('\n');
            let mut guard = writer.lock().await;
            let _ = guard.write_all(payload.as_bytes()).await;
            let _ = guard.flush().await;
        }));
    }

    for task in tasks {
        let _ = task.await;
    }
    Ok(())
}
