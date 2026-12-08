//! Execution environment abstraction (`ExecutorFileSystem` + `ProcessService`).
//!
//! Decouples core tools (`Read`, `Write`, `Edit`, `ExecCommand`, etc.) from
//! direct local OS calls (`std::fs`, `tokio::process::Command`) so local
//! workspaces, test doubles, and future remote executors (SSH / Docker /
//! exec-server) share one uniform contract.

use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::NoConsoleExt as _;
use super::process::{
    ForegroundOutcome, run_foreground_with_profile, spawn_background_with_profile,
};
use super::registry::SessionToolState;
use super::sandbox::{
    AdditionalPermissions, SandboxOverride, SandboxProfile, platform_sandbox_status,
};
use super::shell::ModelShell;

/// Target operating system of an [`ExecutionEnvironment`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvOs {
    Linux,
    MacOs,
    Windows,
    #[default]
    Unknown,
}

impl EnvOs {
    pub fn host() -> Self {
        if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Unknown
        }
    }
}

/// Path separator and root semantics of an [`ExecutionEnvironment`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathStyle {
    #[default]
    Posix,
    Windows,
}

impl PathStyle {
    pub fn host() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Posix
        }
    }
}

/// Explicit capability matrix advertised by an [`ExecutionEnvironment`].
///
/// Unsupported capabilities (especially sandboxing) MUST be reported truthfully
/// so callers and permission gates can fail closed instead of silently degrading.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvCapabilities {
    pub os: EnvOs,
    pub path_style: PathStyle,
    pub supports_pty: bool,
    pub supports_sandbox: bool,
    #[serde(default)]
    pub sandbox_backend: Option<String>,
    pub supports_network_isolation: bool,
    pub supports_exec_server_rpc: bool,
}

impl EnvCapabilities {
    pub fn local_host() -> Self {
        let status = platform_sandbox_status();
        Self {
            os: EnvOs::host(),
            path_style: PathStyle::host(),
            supports_pty: true,
            supports_sandbox: status.supported,
            sandbox_backend: status.supported.then_some(status.backend),
            supports_network_isolation: status.supported,
            supports_exec_server_rpc: false,
        }
    }

    pub fn remote_unboxed(os: EnvOs, path_style: PathStyle) -> Self {
        Self {
            os,
            path_style,
            supports_pty: false,
            supports_sandbox: false,
            sandbox_backend: None,
            supports_network_isolation: false,
            supports_exec_server_rpc: false,
        }
    }
}

impl Default for EnvCapabilities {
    fn default() -> Self {
        Self::local_host()
    }
}

/// Captured stdout/stderr output from a short-lived non-interactive subprocess
/// executed via [`ProcessService::run_captured`] (e.g. read-only `git` queries).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturedOutput {
    pub status_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl CapturedOutput {
    pub fn success(&self) -> bool {
        self.status_code == 0
    }
}

/// Platform-neutral file metadata returned by [`ExecutorFileSystem`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FsMetadata {
    pub len: u64,
    pub is_file: bool,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub modified: Option<std::time::SystemTime>,
}

impl From<std::fs::Metadata> for FsMetadata {
    fn from(meta: std::fs::Metadata) -> Self {
        let ft = meta.file_type();
        Self {
            len: meta.len(),
            is_file: meta.is_file(),
            is_dir: meta.is_dir(),
            is_symlink: ft.is_symlink(),
            modified: meta.modified().ok(),
        }
    }
}

/// One directory entry returned by [`ExecutorFileSystem::read_dir`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsDirEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
}

/// Abstract filesystem boundary for tool execution (modeled on Codex
/// `ExecutorFileSystem` / Kimi `IHostFileSystem` / DeepSeek `ctx.fs`).
pub trait ExecutorFileSystem: Send + Sync {
    /// Bounded read: reads at most `max_bytes + 1` bytes so callers can enforce
    /// size caps even if a file grows between `metadata` and read.
    fn read_bytes_bounded(&self, path: &Path, max_bytes: u64) -> io::Result<Vec<u8>>;

    /// Read the full file contents.
    fn read_all(&self, path: &Path) -> io::Result<Vec<u8>>;

    /// Atomic file write (temp file in same directory + rename on local FS,
    /// preserving existing Unix file mode).
    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;

    /// Stat following symlinks.
    fn metadata(&self, path: &Path) -> io::Result<FsMetadata>;

    /// Stat without following a final symlink.
    fn symlink_metadata(&self, path: &Path) -> io::Result<FsMetadata>;

    /// Whether `path` currently exists.
    fn exists(&self, path: &Path) -> bool {
        self.metadata(path).is_ok()
    }

    /// Resolve a canonical absolute path (stripping `\\?\` verbatim prefixes on Windows).
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;

    /// Recursively create directories.
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;

    /// Remove a file.
    fn remove_file(&self, path: &Path) -> io::Result<()>;

    /// List entries of a directory.
    fn read_dir(&self, path: &Path) -> io::Result<Vec<FsDirEntry>>;
}

/// Owned foreground command execution request passed to [`ProcessService`].
#[derive(Clone, Debug)]
pub struct ProcessRunRequest {
    pub workspace: PathBuf,
    pub workdir: PathBuf,
    pub command: String,
    pub shell: ModelShell,
    pub timeout: Duration,
    pub sandbox_override: SandboxOverride,
    pub sandbox_profile: SandboxProfile,
    pub additional_permissions: AdditionalPermissions,
}

/// Owned background command execution request passed to [`ProcessService`].
#[derive(Clone, Debug)]
pub struct ProcessBackgroundRequest {
    pub workspace: PathBuf,
    pub workdir: PathBuf,
    pub command: String,
    pub shell: ModelShell,
    pub sandbox_override: SandboxOverride,
    pub sandbox_profile: SandboxProfile,
    pub additional_permissions: AdditionalPermissions,
}

/// Abstract process execution boundary (modeled on Kimi `IHostProcessService`
/// / DeepSeek `ctx.subprocess` / Codex `codex-exec-server`).
pub trait ProcessService: Send + Sync {
    fn run_foreground(
        &self,
        state: SessionToolState,
        request: ProcessRunRequest,
    ) -> BoxFuture<'static, ForegroundOutcome>;

    fn spawn_background(
        &self,
        state: SessionToolState,
        request: ProcessBackgroundRequest,
    ) -> String;

    fn supports_pty(&self) -> bool {
        false
    }

    /// Run a short-lived, non-interactive command (e.g. hardened read-only `git`)
    /// directly inside this environment and return captured stdout/stderr.
    fn run_captured(
        &self,
        _workdir: &Path,
        _program: &str,
        _args: &[&str],
        _env_vars: &[(&str, &str)],
        _timeout: Duration,
    ) -> io::Result<CapturedOutput> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "run_captured is not implemented for this ProcessService",
        ))
    }
}

/// Target environment classification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EnvironmentKind {
    Local,
    Docker { container: String },
    Wsl { distro: Option<String> },
    Ssh { target: String },
    ExecServer { label: String },
    Remote { label: String },
}

impl EnvironmentKind {
    /// Stable environment identifier used to scope `WorkspaceTrust` tokens so a
    /// trust decision for one environment never leaks into another.
    pub fn env_id(&self) -> String {
        match self {
            Self::Local => "local".to_string(),
            Self::Docker { container } => format!("docker:{container}"),
            Self::Wsl { distro } => match distro.as_deref() {
                Some(name) if !name.is_empty() => format!("wsl:{name}"),
                _ => "wsl:default".to_string(),
            },
            Self::Ssh { target } => format!("ssh:{target}"),
            Self::ExecServer { label } => format!("exec-server:{label}"),
            Self::Remote { label } => format!("remote:{label}"),
        }
    }
}

/// Unified execution environment attached to a [`SessionToolState`].
#[derive(Clone)]
pub struct ExecutionEnvironment {
    pub kind: EnvironmentKind,
    pub capabilities: EnvCapabilities,
    pub fs: Arc<dyn ExecutorFileSystem>,
    pub process: Arc<dyn ProcessService>,
}

impl ExecutionEnvironment {
    pub fn local() -> Self {
        Self {
            kind: EnvironmentKind::Local,
            capabilities: EnvCapabilities::local_host(),
            fs: Arc::new(LocalFileSystem),
            process: Arc::new(LocalProcessService),
        }
    }

    pub fn custom(
        kind: EnvironmentKind,
        fs: Arc<dyn ExecutorFileSystem>,
        process: Arc<dyn ProcessService>,
    ) -> Self {
        let mut capabilities = match &kind {
            EnvironmentKind::Local => EnvCapabilities::local_host(),
            EnvironmentKind::Docker { .. } => EnvCapabilities {
                os: EnvOs::Linux,
                path_style: PathStyle::Posix,
                supports_pty: process.supports_pty(),
                supports_sandbox: true,
                sandbox_backend: Some("docker-container".to_string()),
                supports_network_isolation: false,
                supports_exec_server_rpc: false,
            },
            EnvironmentKind::Wsl { .. } => {
                EnvCapabilities::remote_unboxed(EnvOs::Linux, PathStyle::Posix)
            }
            EnvironmentKind::Ssh { .. }
            | EnvironmentKind::ExecServer { .. }
            | EnvironmentKind::Remote { .. } => {
                EnvCapabilities::remote_unboxed(EnvOs::Unknown, PathStyle::Posix)
            }
        };
        capabilities.supports_pty = process.supports_pty();
        Self {
            kind,
            capabilities,
            fs,
            process,
        }
    }

    pub fn custom_with_capabilities(
        kind: EnvironmentKind,
        capabilities: EnvCapabilities,
        fs: Arc<dyn ExecutorFileSystem>,
        process: Arc<dyn ProcessService>,
    ) -> Self {
        Self {
            kind,
            capabilities,
            fs,
            process,
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self.kind, EnvironmentKind::Local)
    }

    pub fn env_id(&self) -> String {
        self.kind.env_id()
    }

    pub fn capabilities(&self) -> &EnvCapabilities {
        &self.capabilities
    }
}

impl Default for ExecutionEnvironment {
    fn default() -> Self {
        Self::local()
    }
}

/// Host local filesystem implementation of [`ExecutorFileSystem`].
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalFileSystem;

impl ExecutorFileSystem for LocalFileSystem {
    fn read_bytes_bounded(&self, path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
        let file = std::fs::File::open(path)?;
        let mut bytes = Vec::new();
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = dir.join(format!(".{name}.{}.{}.tmp", std::process::id(), nanos));
        let result = (|| -> io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            let mut file = options.open(&tmp)?;
            file.write_all(bytes)?;
            file.flush()?;
            drop(file);
            #[cfg(unix)]
            if let Ok(metadata) = std::fs::metadata(path) {
                let permissions = metadata.permissions();
                if let Err(error) = std::fs::set_permissions(&tmp, permissions) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(error);
                }
            }
            std::fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    fn metadata(&self, path: &Path) -> io::Result<FsMetadata> {
        std::fs::metadata(path).map(FsMetadata::from)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FsMetadata> {
        std::fs::symlink_metadata(path).map(FsMetadata::from)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir_all(path)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<FsDirEntry>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let ft = entry.file_type()?;
            entries.push(FsDirEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path(),
                is_dir: ft.is_dir(),
                is_file: ft.is_file(),
                is_symlink: ft.is_symlink(),
            });
        }
        Ok(entries)
    }
}

/// Host local process implementation of [`ProcessService`].
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalProcessService;

impl ProcessService for LocalProcessService {
    fn run_foreground(
        &self,
        state: SessionToolState,
        request: ProcessRunRequest,
    ) -> BoxFuture<'static, ForegroundOutcome> {
        Box::pin(async move {
            run_foreground_with_profile(
                &state,
                &request.workspace,
                &request.workdir,
                &request.command,
                &request.shell,
                request.timeout,
                request.sandbox_override,
                request.sandbox_profile,
                &request.additional_permissions,
            )
            .await
        })
    }

    fn spawn_background(
        &self,
        state: SessionToolState,
        request: ProcessBackgroundRequest,
    ) -> String {
        spawn_background_with_profile(
            &state,
            &request.workspace,
            &request.workdir,
            &request.command,
            &request.shell,
            request.sandbox_override,
            request.sandbox_profile,
            &request.additional_permissions,
        )
    }

    fn supports_pty(&self) -> bool {
        true
    }

    fn run_captured(
        &self,
        workdir: &Path,
        program: &str,
        args: &[&str],
        env_vars: &[(&str, &str)],
        _timeout: Duration,
    ) -> io::Result<CapturedOutput> {
        let mut cmd = std::process::Command::new(program);
        cmd.no_console().current_dir(workdir).args(args);
        for (k, v) in env_vars {
            cmd.env(k, v);
        }
        let output = cmd.output()?;
        Ok(CapturedOutput {
            status_code: output.status.code().unwrap_or(-1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// Dependency-inverted resolver implemented by the host runtime (`pig-daemon`)
/// to materialize a live [`ExecutionEnvironment`] for a configured remote device ID.
///
/// Keeping only the abstract trait in `pig-core` preserves the architecture boundary
/// between core session orchestration and concrete remote transports.
pub trait EnvironmentResolver: Send + Sync {
    fn resolve(&self, remote_device_id: &str) -> Result<ExecutionEnvironment, String>;
}

/// Shared late-bound handle so the daemon can attach its concrete remote-device
/// resolver onto [`crate::AgentHandle`] right after spawning the core runtime.
#[derive(Clone, Default)]
pub struct EnvironmentResolverHandle {
    inner: Arc<OnceLock<Arc<dyn EnvironmentResolver>>>,
}

impl EnvironmentResolverHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, resolver: Arc<dyn EnvironmentResolver>) -> Result<(), String> {
        self.inner
            .set(resolver)
            .map_err(|_| "environment resolver already registered".to_string())
    }

    pub fn get(&self) -> Option<Arc<dyn EnvironmentResolver>> {
        self.inner.get().cloned()
    }

    pub fn resolve(&self, remote_device_id: Option<&str>) -> Result<ExecutionEnvironment, String> {
        let Some(id) = remote_device_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            return Ok(ExecutionEnvironment::local());
        };
        let resolver = self.get().ok_or_else(|| {
            format!("Remote device '{id}' requires an active daemon environment resolver")
        })?;
        resolver.resolve(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Pure in-memory remote environment proving core file & shell tools
    /// operate cleanly against a non-local `ExecutionEnvironment`.
    struct MemoryRemoteFs {
        files: Mutex<HashMap<PathBuf, Vec<u8>>>,
        dirs: Mutex<std::collections::HashSet<PathBuf>>,
    }

    impl MemoryRemoteFs {
        fn new(root: &Path) -> Self {
            let mut dirs = std::collections::HashSet::new();
            dirs.insert(root.to_path_buf());
            Self {
                files: Mutex::new(HashMap::new()),
                dirs: Mutex::new(dirs),
            }
        }
    }

    impl ExecutorFileSystem for MemoryRemoteFs {
        fn read_bytes_bounded(&self, path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
            let files = self.files.lock().unwrap();
            let data = files
                .get(path)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))?;
            let cap = (max_bytes as usize).saturating_add(1).min(data.len());
            Ok(data[..cap].to_vec())
        }

        fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))
        }

        fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.files
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), bytes.to_vec());
            Ok(())
        }

        fn metadata(&self, path: &Path) -> io::Result<FsMetadata> {
            if let Some(data) = self.files.lock().unwrap().get(path) {
                return Ok(FsMetadata {
                    len: data.len() as u64,
                    is_file: true,
                    is_dir: false,
                    is_symlink: false,
                    modified: None,
                });
            }
            if self.dirs.lock().unwrap().contains(path) {
                return Ok(FsMetadata {
                    len: 0,
                    is_file: false,
                    is_dir: true,
                    is_symlink: false,
                    modified: None,
                });
            }
            Err(io::Error::new(io::ErrorKind::NotFound, "not found"))
        }

        fn symlink_metadata(&self, path: &Path) -> io::Result<FsMetadata> {
            self.metadata(path)
        }

        fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
            self.metadata(path)?;
            Ok(path.to_path_buf())
        }

        fn create_dir_all(&self, path: &Path) -> io::Result<()> {
            self.dirs.lock().unwrap().insert(path.to_path_buf());
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            self.files
                .lock()
                .unwrap()
                .remove(path)
                .map(|_| ())
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))
        }

        fn read_dir(&self, path: &Path) -> io::Result<Vec<FsDirEntry>> {
            let files = self.files.lock().unwrap();
            Ok(files
                .keys()
                .filter(|p| p.parent() == Some(path))
                .map(|p| FsDirEntry {
                    name: p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    path: p.clone(),
                    is_dir: false,
                    is_file: true,
                    is_symlink: false,
                })
                .collect())
        }
    }

    struct MockRemoteProcess {
        commands: Mutex<Vec<(PathBuf, String)>>,
    }

    impl ProcessService for MockRemoteProcess {
        fn run_foreground(
            &self,
            _state: SessionToolState,
            request: ProcessRunRequest,
        ) -> BoxFuture<'static, ForegroundOutcome> {
            self.commands
                .lock()
                .unwrap()
                .push((request.workdir.clone(), request.command.clone()));
            let out = format!("remote:{}", request.command);
            Box::pin(async move {
                ForegroundOutcome::Completed {
                    output: out,
                    code: 0,
                    spill_path: None,
                }
            })
        }

        fn spawn_background(
            &self,
            _state: SessionToolState,
            request: ProcessBackgroundRequest,
        ) -> String {
            self.commands
                .lock()
                .unwrap()
                .push((request.workdir, request.command));
            "remote-bg-1".to_string()
        }
    }

    #[tokio::test]
    async fn custom_remote_environment_drives_read_write_edit_and_exec_without_local_fs() {
        let root = PathBuf::from(if cfg!(windows) {
            r"R:\remote-workspace"
        } else {
            "/remote-workspace"
        });
        let fs = Arc::new(MemoryRemoteFs::new(&root));
        let proc = Arc::new(MockRemoteProcess {
            commands: Mutex::new(Vec::new()),
        });
        let env = ExecutionEnvironment::custom(
            EnvironmentKind::Remote {
                label: "mock-ssh".into(),
            },
            fs.clone(),
            proc.clone(),
        );
        assert!(!env.is_local());

        let state = SessionToolState::for_test().with_environment(env);
        let mut tracker = crate::tool::ChangeTracker::default();

        // Write -> Read -> Edit through the remote ExecutorFileSystem
        let (out, is_err, ..) = crate::tool::execute(
            &pig_provider::ToolCall {
                id: "1".into(),
                name: "Write".into(),
                arguments: serde_json::json!({
                    "path": "hello.txt",
                    "content": "alpha\nbeta\n"
                })
                .to_string(),
            },
            crate::tool::ToolContext {
                cwd: &root,
                tracker: &mut tracker,
                state: &state,
                fs_grant: None,
                sandbox_override: Default::default(),
                sandbox_profile: SandboxProfile::WorkspaceWrite,
                additional_permissions: Default::default(),
            },
        )
        .await;
        assert!(!is_err, "remote Write failed: {out}");

        let (out, is_err, ..) = crate::tool::execute(
            &pig_provider::ToolCall {
                id: "2".into(),
                name: "Read".into(),
                arguments: serde_json::json!({ "path": "hello.txt" }).to_string(),
            },
            crate::tool::ToolContext {
                cwd: &root,
                tracker: &mut tracker,
                state: &state,
                fs_grant: None,
                sandbox_override: Default::default(),
                sandbox_profile: SandboxProfile::WorkspaceWrite,
                additional_permissions: Default::default(),
            },
        )
        .await;
        assert!(!is_err, "remote Read failed: {out}");
        assert!(out.contains("alpha"), "{out}");

        let (out, is_err, ..) = crate::tool::execute(
            &pig_provider::ToolCall {
                id: "3".into(),
                name: "Edit".into(),
                arguments: serde_json::json!({
                    "path": "hello.txt",
                    "old_string": "beta",
                    "new_string": "gamma"
                })
                .to_string(),
            },
            crate::tool::ToolContext {
                cwd: &root,
                tracker: &mut tracker,
                state: &state,
                fs_grant: None,
                sandbox_override: Default::default(),
                sandbox_profile: SandboxProfile::WorkspaceWrite,
                additional_permissions: Default::default(),
            },
        )
        .await;
        assert!(!is_err, "remote Edit failed: {out}");
        assert_eq!(
            String::from_utf8(fs.read_all(&root.join("hello.txt")).unwrap()).unwrap(),
            "alpha\ngamma\n"
        );

        // ExecCommand routes through the remote ProcessService
        let (out, is_err, ..) = crate::tool::execute(
            &pig_provider::ToolCall {
                id: "4".into(),
                name: crate::tool::EXEC_COMMAND_TOOL.into(),
                arguments: serde_json::json!({ "command": "uname -a" }).to_string(),
            },
            crate::tool::ToolContext {
                cwd: &root,
                tracker: &mut tracker,
                state: &state,
                fs_grant: None,
                sandbox_override: Default::default(),
                sandbox_profile: SandboxProfile::WorkspaceWrite,
                additional_permissions: Default::default(),
            },
        )
        .await;
        assert!(!is_err, "remote ExecCommand failed: {out}");
        assert!(out.contains("remote:uname -a"), "{out}");
        assert_eq!(proc.commands.lock().unwrap().len(), 1);
    }
}
