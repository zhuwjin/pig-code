//! Client for `pig-exec-server` over any stdio transport (local subprocess,
//! `ssh <host> pig-exec-server`, `docker exec -i <container> pig-exec-server`,
//! or `wsl.exe -d <distro> pig-exec-server`).

use std::collections::HashMap;
use std::io::{self, BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use futures_util::future::BoxFuture;
use pig_core::task::{
    CapturedOutput, EnvCapabilities, EnvironmentKind, ExecutionEnvironment, ExecutorFileSystem,
    ForegroundOutcome, FsDirEntry, FsMetadata, PathStyle, ProcessBackgroundRequest,
    ProcessRunRequest, ProcessService, SandboxProfile, SessionToolState,
};
use serde_json::{Value, json};

use crate::protocol::{
    EnvHelloResponse, RpcRequest, RpcResponse, RunCapturedParams, RunForegroundParams,
    WireCapturedOutput, WireForegroundOutcome, WireFsDirEntry, WireFsMetadata, b64_decode,
    b64_encode,
};

struct ClientInner {
    label: String,
    capabilities: EnvCapabilities,
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, mpsc::SyncSender<RpcResponse>>>>,
    default_timeout: Duration,
}

impl Drop for ClientInner {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Multiplexed JSON-RPC stdio client connected to a `pig-exec-server` process.
///
/// Implements both [`ExecutorFileSystem`] and [`ProcessService`] so any
/// `pig-core` session can attach it via [`ExecServerClient::into_environment`].
#[derive(Clone)]
pub struct ExecServerClient {
    inner: Arc<ClientInner>,
}

impl ExecServerClient {
    /// Spawn a `pig-exec-server` transport command and complete the `env.hello` handshake.
    pub fn spawn_command(mut command: Command, label: impl Into<String>) -> io::Result<Self> {
        let label = label.into();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("exec-server stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("exec-server stdout unavailable"))?;

        let pending: Arc<Mutex<HashMap<u64, mpsc::SyncSender<RpcResponse>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let reader_pending = pending.clone();
        std::thread::Builder::new()
            .name(format!("pig-exec-client-{label}"))
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            if let Ok(resp) = serde_json::from_str::<RpcResponse>(trimmed) {
                                let sender = reader_pending
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .remove(&resp.id);
                                if let Some(tx) = sender {
                                    let _ = tx.send(resp);
                                }
                            }
                        }
                    }
                }
                // Wake all waiting callers on EOF so nobody hangs on disconnect.
                let mut guard = reader_pending.lock().unwrap_or_else(|p| p.into_inner());
                for (id, tx) in guard.drain() {
                    let _ = tx.send(RpcResponse::err(id, -32099, "exec-server connection closed"));
                }
            })?;

        let mut client = Self {
            inner: Arc::new(ClientInner {
                label: label.clone(),
                capabilities: EnvCapabilities::default(),
                stdin: Mutex::new(stdin),
                child: Mutex::new(child),
                next_id: AtomicU64::new(1),
                pending,
                default_timeout: Duration::from_secs(30),
            }),
        };

        let hello_val = client.call_sync("env.hello", json!({}), Duration::from_secs(10))?;
        let hello: EnvHelloResponse = serde_json::from_value(hello_val)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;

        if let Some(inner) = Arc::get_mut(&mut client.inner) {
            inner.capabilities = hello.capabilities;
        }
        Ok(client)
    }

    /// Connect to a local `pig-exec-server` binary (great for subprocess isolation & E2E tests).
    pub fn spawn_local_binary(
        binary: impl AsRef<Path>,
        label: impl Into<String>,
    ) -> io::Result<Self> {
        Self::spawn_local_binary_with_args(binary, &[], label)
    }

    /// Connect to a local `pig-exec-server` binary with explicit CLI flags (e.g. `["--no-sandbox"]`).
    pub fn spawn_local_binary_with_args(
        binary: impl AsRef<Path>,
        args: &[&str],
        label: impl Into<String>,
    ) -> io::Result<Self> {
        let mut cmd = Command::new(binary.as_ref());
        cmd.args(args);
        Self::spawn_command(cmd, label)
    }

    /// Connect to a remote `pig-exec-server` binary over SSH stdio (`ssh <target> <remote_bin>`).
    pub fn spawn_via_ssh(
        target: &str,
        remote_bin: Option<&str>,
        extra_ssh_args: &[String],
    ) -> io::Result<Self> {
        let mut cmd = Command::new("ssh");
        cmd.args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
        ]);
        cmd.args(extra_ssh_args);
        cmd.arg(target);
        cmd.arg(remote_bin.unwrap_or("pig-exec-server"));
        Self::spawn_command(cmd, format!("ssh:{target}"))
    }

    /// Connect to a `pig-exec-server` binary inside a running Docker container (`docker exec -i`).
    pub fn spawn_via_docker(container: &str, remote_bin: Option<&str>) -> io::Result<Self> {
        let mut cmd = Command::new("docker");
        cmd.args(["exec", "-i", container, remote_bin.unwrap_or("pig-exec-server")]);
        Self::spawn_command(cmd, format!("docker:{container}"))
    }

    /// Connect to a `pig-exec-server` binary inside a WSL distribution (`wsl.exe`).
    pub fn spawn_via_wsl(distro: Option<&str>, remote_bin: Option<&str>) -> io::Result<Self> {
        let mut cmd = Command::new("wsl.exe");
        if let Some(name) = distro.filter(|d| !d.is_empty()) {
            cmd.args(["-d", name]);
        }
        cmd.args(["--", remote_bin.unwrap_or("pig-exec-server")]);
        let label = match distro {
            Some(d) if !d.is_empty() => format!("wsl:{d}"),
            _ => "wsl:default".to_string(),
        };
        Self::spawn_command(cmd, label)
    }

    pub fn capabilities(&self) -> &EnvCapabilities {
        &self.inner.capabilities
    }

    pub fn label(&self) -> &str {
        &self.inner.label
    }

    /// Returns true while the underlying transport child process has not exited.
    pub fn is_alive(&self) -> bool {
        self.inner
            .child
            .lock()
            .ok()
            .and_then(|mut child| child.try_wait().ok())
            .is_some_and(|status| status.is_none())
    }

    /// Wrap this connected client into a unified [`ExecutionEnvironment`].
    pub fn into_environment(self) -> ExecutionEnvironment {
        let kind = EnvironmentKind::ExecServer {
            label: self.inner.label.clone(),
        };
        let caps = self.inner.capabilities.clone();
        let shared = Arc::new(self);
        ExecutionEnvironment::custom_with_capabilities(kind, caps, shared.clone(), shared)
    }

    pub fn cancel_run(&self, cancel_token: &str) -> io::Result<bool> {
        let val = self.call_sync(
            "process.cancel",
            json!({ "cancel_token": cancel_token }),
            Duration::from_secs(5),
        )?;
        Ok(val.get("cancelled").and_then(Value::as_bool).unwrap_or(false))
    }

    fn wire_path(&self, path: &Path) -> String {
        format_wire_path(path, self.inner.capabilities.path_style)
    }

    fn call_sync(&self, method: &str, params: Value, timeout: Duration) -> io::Result<Value> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(1);
        self.inner
            .pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, tx);

        let req = RpcRequest {
            id,
            method: method.to_string(),
            params,
        };
        let mut encoded = serde_json::to_string(&req)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        encoded.push('\n');

        {
            let mut stdin = self
                .inner
                .stdin
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Err(err) = stdin.write_all(encoded.as_bytes()).and_then(|()| stdin.flush()) {
                self.inner
                    .pending
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&id);
                return Err(err);
            }
        }

        let resp = match rx.recv_timeout(timeout) {
            Ok(resp) => resp,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.inner
                    .pending
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&id);
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("pig-exec-server RPC `{method}` timed out"),
                ));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    format!("pig-exec-server disconnected during `{method}`"),
                ));
            }
        };

        if let Some(error) = resp.error {
            return Err(error.to_io_error());
        }
        Ok(resp.result.unwrap_or(Value::Null))
    }
}

impl ExecutorFileSystem for ExecServerClient {
    fn read_bytes_bounded(&self, path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
        let val = self.call_sync(
            "fs.read_bytes_bounded",
            json!({ "path": self.wire_path(path), "max_bytes": max_bytes }),
            self.inner.default_timeout,
        )?;
        let b64 = val
            .get("data_b64")
            .and_then(Value::as_str)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing data_b64"))?;
        b64_decode(b64).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
        let val = self.call_sync(
            "fs.read_all",
            json!({ "path": self.wire_path(path) }),
            self.inner.default_timeout,
        )?;
        let b64 = val
            .get("data_b64")
            .and_then(Value::as_str)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing data_b64"))?;
        b64_decode(b64).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.call_sync(
            "fs.write_atomic",
            json!({ "path": self.wire_path(path), "data_b64": b64_encode(bytes) }),
            self.inner.default_timeout,
        )?;
        Ok(())
    }

    fn metadata(&self, path: &Path) -> io::Result<FsMetadata> {
        let val = self.call_sync(
            "fs.metadata",
            json!({ "path": self.wire_path(path) }),
            self.inner.default_timeout,
        )?;
        let wire: WireFsMetadata = serde_json::from_value(val)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(wire.into())
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FsMetadata> {
        let val = self.call_sync(
            "fs.symlink_metadata",
            json!({ "path": self.wire_path(path) }),
            self.inner.default_timeout,
        )?;
        let wire: WireFsMetadata = serde_json::from_value(val)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(wire.into())
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let val = self.call_sync(
            "fs.canonicalize",
            json!({ "path": self.wire_path(path) }),
            self.inner.default_timeout,
        )?;
        let resolved = val
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing path"))?;
        Ok(PathBuf::from(resolved))
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        self.call_sync(
            "fs.create_dir_all",
            json!({ "path": self.wire_path(path) }),
            self.inner.default_timeout,
        )?;
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.call_sync(
            "fs.remove_file",
            json!({ "path": self.wire_path(path) }),
            self.inner.default_timeout,
        )?;
        Ok(())
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<FsDirEntry>> {
        let val = self.call_sync(
            "fs.read_dir",
            json!({ "path": self.wire_path(path) }),
            self.inner.default_timeout,
        )?;
        let entries_val = val
            .get("entries")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let wire: Vec<WireFsDirEntry> = serde_json::from_value(entries_val)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(wire.into_iter().map(Into::into).collect())
    }
}

impl ProcessService for ExecServerClient {
    fn run_foreground(
        &self,
        _state: SessionToolState,
        request: ProcessRunRequest,
    ) -> BoxFuture<'static, ForegroundOutcome> {
        let client = self.clone();
        Box::pin(async move {
            let profile = match request.sandbox_profile {
                SandboxProfile::ReadOnly => "read_only",
                SandboxProfile::Unrestricted => "unrestricted",
                SandboxProfile::WorkspaceWrite => "workspace_write",
            };
            let params = RunForegroundParams {
                workspace: client.wire_path(&request.workspace),
                workdir: client.wire_path(&request.workdir),
                command: request.command,
                timeout_ms: request.timeout.as_millis().min(u64::MAX as u128) as u64,
                sandbox_profile: profile.to_string(),
                require_sandbox: false,
                cancel_token: None,
            };
            let rpc_timeout = request.timeout + Duration::from_secs(10);
            let res = tokio::task::spawn_blocking(move || {
                client.call_sync(
                    "process.run_foreground",
                    serde_json::to_value(params).unwrap_or(Value::Null),
                    rpc_timeout,
                )
            })
            .await;

            match res {
                Ok(Ok(val)) => match serde_json::from_value::<WireForegroundOutcome>(val) {
                    Ok(WireForegroundOutcome::Completed { output, code, .. }) => {
                        ForegroundOutcome::Completed {
                            output,
                            code,
                            spill_path: None,
                        }
                    }
                    Ok(WireForegroundOutcome::Failed { message }) => {
                        ForegroundOutcome::SpawnFailed { error: message }
                    }
                    Ok(WireForegroundOutcome::Cancelled { partial }) => {
                        ForegroundOutcome::Completed {
                            output: partial,
                            code: 130,
                            spill_path: None,
                        }
                    }
                    Ok(WireForegroundOutcome::TimedOut { output }) => {
                        ForegroundOutcome::Completed {
                            output,
                            code: 124,
                            spill_path: None,
                        }
                    }
                    Err(e) => ForegroundOutcome::SpawnFailed {
                        error: format!("invalid outcome payload: {e}"),
                    },
                },
                Ok(Err(err)) => ForegroundOutcome::SpawnFailed {
                    error: err.to_string(),
                },
                Err(join_err) => ForegroundOutcome::SpawnFailed {
                    error: join_err.to_string(),
                },
            }
        })
    }

    fn spawn_background(
        &self,
        state: SessionToolState,
        request: ProcessBackgroundRequest,
    ) -> String {
        let client = self.clone();
        let task_id = format!(
            "execsrv-bg-{}",
            self.inner.next_id.fetch_add(1, Ordering::Relaxed)
        );
        let run_req = ProcessRunRequest {
            workspace: request.workspace,
            workdir: request.workdir,
            command: request.command,
            shell: request.shell,
            timeout: Duration::from_secs(300),
            sandbox_override: request.sandbox_override,
            sandbox_profile: request.sandbox_profile,
            additional_permissions: request.additional_permissions,
        };
        tokio::spawn(async move {
            let _ = client.run_foreground(state, run_req).await;
        });
        task_id
    }

    fn supports_pty(&self) -> bool {
        self.inner.capabilities.supports_pty
    }

    fn run_captured(
        &self,
        workdir: &Path,
        program: &str,
        args: &[&str],
        env_vars: &[(&str, &str)],
        timeout: Duration,
    ) -> io::Result<CapturedOutput> {
        let params = RunCapturedParams {
            workdir: self.wire_path(workdir),
            program: program.to_string(),
            args: args.iter().map(|s| (*s).to_string()).collect(),
            env_vars: env_vars
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            timeout_ms: timeout.as_millis().min(u64::MAX as u128) as u64,
        };
        let val = self.call_sync(
            "process.run_captured",
            serde_json::to_value(params).unwrap_or(Value::Null),
            timeout + Duration::from_secs(5),
        )?;
        let wire: WireCapturedOutput = serde_json::from_value(val)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        Ok(CapturedOutput {
            status_code: wire.status_code,
            stdout: b64_decode(&wire.stdout_b64)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            stderr: b64_decode(&wire.stderr_b64)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
        })
    }
}

fn format_wire_path(path: &Path, style: PathStyle) -> String {
    let raw = path.display().to_string();
    match style {
        PathStyle::Posix => raw.replace('\\', "/"),
        PathStyle::Windows => raw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_path_converts_windows_separators_for_posix_remotes() {
        let joined = Path::new("/home/jin/pig-code").join("README.md");
        assert_eq!(
            format_wire_path(&joined, PathStyle::Posix),
            "/home/jin/pig-code/README.md"
        );
        assert_eq!(
            format_wire_path(Path::new(r"C:\work\app"), PathStyle::Windows),
            r"C:\work\app"
        );
    }
}
