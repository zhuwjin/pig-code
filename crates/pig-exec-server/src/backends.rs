//! Agentless remote execution backends (`DockerEnv`, `WslEnv`, `SshEnv`).
//!
//! These backends work against running Docker containers, WSL distributions, and
//! SSH hosts WITHOUT requiring `pig-exec-server` or `pig-daemon` to be pre-installed
//! on the target environment. Each backend declares its truthful [`EnvCapabilities`]
//! (e.g. `SshEnv` explicitly sets `supports_sandbox = false` so permission gates
//! stay fail-closed instead of silently degrading).

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use futures_util::future::BoxFuture;
use pig_core::task::{
    CapturedOutput, EnvCapabilities, EnvOs, EnvironmentKind, ExecutionEnvironment,
    ExecutorFileSystem, ForegroundOutcome, FsDirEntry, FsMetadata, PathStyle,
    ProcessBackgroundRequest, ProcessRunRequest, ProcessService, SessionToolState,
};

use crate::protocol::b64_encode;

/// Single-quote a POSIX shell argument safely (immune to `$`, `` ` ``, `\`, globbing).
pub fn posix_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Normalize a target path to POSIX forward-slash representation for Linux/container targets.
pub fn posix_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellTransport {
    Docker {
        container: String,
    },
    Wsl {
        distro: Option<String>,
    },
    Ssh {
        target: String,
        port: Option<u16>,
        identity_file: Option<String>,
        extra_args: Vec<String>,
    },
}

impl ShellTransport {
    pub fn kind(&self) -> EnvironmentKind {
        match self {
            Self::Docker { container } => EnvironmentKind::Docker {
                container: container.clone(),
            },
            Self::Wsl { distro } => EnvironmentKind::Wsl {
                distro: distro.clone(),
            },
            Self::Ssh { target, .. } => EnvironmentKind::Ssh {
                target: target.clone(),
            },
        }
    }

    pub fn capabilities(&self) -> EnvCapabilities {
        match self {
            Self::Docker { .. } => EnvCapabilities {
                os: EnvOs::Linux,
                path_style: PathStyle::Posix,
                supports_pty: false,
                supports_sandbox: true,
                sandbox_backend: Some("docker-container".to_string()),
                supports_network_isolation: false,
                supports_exec_server_rpc: false,
            },
            Self::Wsl { .. } | Self::Ssh { .. } => {
                EnvCapabilities::remote_unboxed(EnvOs::Linux, PathStyle::Posix)
            }
        }
    }

    /// Build the host command that executes `script` inside the target POSIX shell.
    pub fn build_shell_command(&self, script: &str) -> (String, Vec<String>) {
        match self {
            Self::Docker { container } => (
                "docker".to_string(),
                vec![
                    "exec".to_string(),
                    "-i".to_string(),
                    container.clone(),
                    "sh".to_string(),
                    "-lc".to_string(),
                    script.to_string(),
                ],
            ),
            Self::Wsl { distro } => {
                let mut args = Vec::new();
                if let Some(d) = distro.as_deref().filter(|s| !s.is_empty()) {
                    args.push("-d".to_string());
                    args.push(d.to_string());
                }
                args.extend([
                    "--".to_string(),
                    "sh".to_string(),
                    "-lc".to_string(),
                    script.to_string(),
                ]);
                ("wsl.exe".to_string(), args)
            }
            Self::Ssh {
                target,
                port,
                identity_file,
                extra_args,
            } => {
                let mut args = vec![
                    "-o".to_string(),
                    "BatchMode=yes".to_string(),
                    "-o".to_string(),
                    "ServerAliveInterval=15".to_string(),
                    "-o".to_string(),
                    "ServerAliveCountMax=3".to_string(),
                ];
                if let Some(p) = port {
                    args.push("-p".to_string());
                    args.push(p.to_string());
                }
                if let Some(id) = identity_file.as_deref().filter(|s| !s.is_empty()) {
                    args.push("-i".to_string());
                    args.push(id.to_string());
                }
                args.extend(extra_args.iter().cloned());
                args.push(target.clone());
                // SSH concatenates remote args through the remote login shell;
                // passing `sh -lc <quoted>` preserves exact whitespace and quoting.
                args.push(format!("sh -lc {}", posix_quote(script)));
                ("ssh".to_string(), args)
            }
        }
    }

    fn exec_script(&self, script: &str, stdin_bytes: Option<&[u8]>) -> io::Result<CapturedOutput> {
        let (program, args) = self.build_shell_command(script);
        let mut cmd = Command::new(&program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.args(&args)
            .stdin(if stdin_bytes.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        if let Some(data) = stdin_bytes
            && let Some(mut stdin) = child.stdin.take()
        {
            stdin.write_all(data)?;
        }
        let output = child.wait_with_output()?;
        Ok(CapturedOutput {
            status_code: output.status.code().unwrap_or(-1),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// Shared agentless remote backend implementing [`ExecutorFileSystem`] + [`ProcessService`].
#[derive(Clone)]
pub struct ShellTransportEnv {
    transport: ShellTransport,
}

impl ShellTransportEnv {
    pub fn new(transport: ShellTransport) -> Self {
        Self { transport }
    }

    pub fn docker(container: impl Into<String>) -> Self {
        Self::new(ShellTransport::Docker {
            container: container.into(),
        })
    }

    pub fn wsl(distro: Option<String>) -> Self {
        Self::new(ShellTransport::Wsl { distro })
    }

    pub fn ssh(
        target: impl Into<String>,
        port: Option<u16>,
        identity_file: Option<String>,
        extra_args: Vec<String>,
    ) -> Self {
        Self::new(ShellTransport::Ssh {
            target: target.into(),
            port,
            identity_file,
            extra_args,
        })
    }

    pub fn transport(&self) -> &ShellTransport {
        &self.transport
    }

    pub fn into_environment(self) -> ExecutionEnvironment {
        let kind = self.transport.kind();
        let caps = self.transport.capabilities();
        let shared = Arc::new(self);
        ExecutionEnvironment::custom_with_capabilities(kind, caps, shared.clone(), shared)
    }

    fn stat_impl(&self, path: &Path, follow_links: bool) -> io::Result<FsMetadata> {
        let p = posix_quote(&posix_path(path));
        let flag = if follow_links { "-L" } else { "" };
        let script = format!(
            "if [ ! -e {p} ] && [ ! -L {p} ]; then exit 44; fi; \
             if [ -L {p} ]; then SL=1; else SL=0; fi; \
             if [ -d {p} ]; then D=1; else D=0; fi; \
             if [ -f {p} ]; then F=1; else F=0; fi; \
             SZ=$(stat {flag} -c '%s' {p} 2>/dev/null || wc -c < {p} 2>/dev/null || echo 0); \
             MT=$(stat {flag} -c '%Y' {p} 2>/dev/null || echo 0); \
             printf '%s %s %s %s %s\\n' \"$SZ\" \"$F\" \"$D\" \"$SL\" \"$MT\""
        );
        let out = self.transport.exec_script(&script, None)?;
        if out.status_code == 44 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not found: {}", path.display()),
            ));
        }
        if !out.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        let line = String::from_utf8_lossy(&out.stdout);
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected stat output: {line}"),
            ));
        }
        let len = parts[0].parse::<u64>().unwrap_or(0);
        let is_file = parts[1] == "1";
        let is_dir = parts[2] == "1";
        let is_symlink = parts[3] == "1";
        let mtime_secs = parts[4].parse::<u64>().unwrap_or(0);
        let modified = (mtime_secs > 0).then(|| UNIX_EPOCH + Duration::from_secs(mtime_secs));
        Ok(FsMetadata {
            len,
            is_file,
            is_dir,
            is_symlink,
            modified,
        })
    }
}

/// Convenience constructors matching Issue #20 backend names.
pub type DockerEnv = ShellTransportEnv;
pub type WslEnv = ShellTransportEnv;
pub type SshEnv = ShellTransportEnv;

impl ExecutorFileSystem for ShellTransportEnv {
    fn read_bytes_bounded(&self, path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
        let p = posix_quote(&posix_path(path));
        let limit = max_bytes.saturating_add(1);
        let script = format!("if [ ! -f {p} ]; then exit 44; fi; head -c {limit} {p}");
        let out = self.transport.exec_script(&script, None)?;
        if out.status_code == 44 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not found: {}", path.display()),
            ));
        }
        if !out.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        Ok(out.stdout)
    }

    fn read_all(&self, path: &Path) -> io::Result<Vec<u8>> {
        let p = posix_quote(&posix_path(path));
        let script = format!("if [ ! -f {p} ]; then exit 44; fi; cat {p}");
        let out = self.transport.exec_script(&script, None)?;
        if out.status_code == 44 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not found: {}", path.display()),
            ));
        }
        if !out.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        Ok(out.stdout)
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let p = posix_quote(&posix_path(path));
        let b64 = b64_encode(bytes);
        let script = format!(
            "dir=$(dirname {p}); mkdir -p \"$dir\" && tmp=$(mktemp \"$dir/.pig.XXXXXX\") && \
             base64 -d > \"$tmp\" && mv -f \"$tmp\" {p}"
        );
        let out = self.transport.exec_script(&script, Some(b64.as_bytes()))?;
        if !out.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        Ok(())
    }

    fn metadata(&self, path: &Path) -> io::Result<FsMetadata> {
        self.stat_impl(path, true)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FsMetadata> {
        self.stat_impl(path, false)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let p = posix_quote(&posix_path(path));
        let script = format!(
            "if [ ! -e {p} ] && [ ! -L {p} ]; then exit 44; fi; \
             readlink -f {p} 2>/dev/null || realpath {p}"
        );
        let out = self.transport.exec_script(&script, None)?;
        if out.status_code == 44 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not found: {}", path.display()),
            ));
        }
        if !out.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        Ok(PathBuf::from(
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        ))
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        let p = posix_quote(&posix_path(path));
        let out = self.transport.exec_script(&format!("mkdir -p {p}"), None)?;
        if !out.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        let p = posix_quote(&posix_path(path));
        let script = format!("if [ ! -e {p} ] && [ ! -L {p} ]; then exit 44; fi; rm -f {p}");
        let out = self.transport.exec_script(&script, None)?;
        if out.status_code == 44 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not found: {}", path.display()),
            ));
        }
        if !out.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        Ok(())
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<FsDirEntry>> {
        let dir = posix_path(path);
        let p = posix_quote(&dir);
        let script = format!(
            "if [ ! -d {p} ]; then exit 44; fi; \
             for e in {p}/* {p}/.[!.]* {p}/..?*; do \
               [ -e \"$e\" ] || [ -L \"$e\" ] || continue; \
               name=$(basename \"$e\"); \
               if [ -L \"$e\" ]; then t=l; elif [ -d \"$e\" ]; then t=d; elif [ -f \"$e\" ]; then t=f; else t=o; fi; \
               printf '%s\\t%s\\n' \"$t\" \"$name\"; \
             done"
        );
        let out = self.transport.exec_script(&script, None)?;
        if out.status_code == 44 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not found: {}", path.display()),
            ));
        }
        if !out.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        let mut entries = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let Some((kind, name)) = line.split_once('\t') else {
                continue;
            };
            if name.is_empty() || name == "." || name == ".." {
                continue;
            }
            let full = if dir.ends_with('/') {
                PathBuf::from(format!("{dir}{name}"))
            } else {
                PathBuf::from(format!("{dir}/{name}"))
            };
            entries.push(FsDirEntry {
                name: name.to_string(),
                path: full,
                is_dir: kind == "d",
                is_file: kind == "f",
                is_symlink: kind == "l",
            });
        }
        Ok(entries)
    }
}

impl ProcessService for ShellTransportEnv {
    fn run_foreground(
        &self,
        _state: SessionToolState,
        request: ProcessRunRequest,
    ) -> BoxFuture<'static, ForegroundOutcome> {
        let transport = self.transport.clone();
        Box::pin(async move {
            let workdir = posix_quote(&posix_path(&request.workdir));
            let script = format!("cd {workdir} && {}", request.command);
            let (program, args) = transport.build_shell_command(&script);
            let mut child = match tokio::process::Command::new(&program)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
            {
                Ok(child) => child,
                Err(error) => {
                    return ForegroundOutcome::SpawnFailed {
                        error: format!("failed to spawn `{program}`: {error}"),
                    };
                }
            };

            let mut stdout_pipe = child.stdout.take();
            let mut stderr_pipe = child.stderr.take();
            let read_out = tokio::spawn(async move {
                let mut buf = Vec::new();
                if let Some(mut s) = stdout_pipe.take() {
                    let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
                }
                buf
            });
            let read_err = tokio::spawn(async move {
                let mut buf = Vec::new();
                if let Some(mut s) = stderr_pipe.take() {
                    let _ = tokio::io::AsyncReadExt::read_to_end(&mut s, &mut buf).await;
                }
                buf
            });

            match tokio::time::timeout(request.timeout, child.wait()).await {
                Ok(Ok(status)) => {
                    let out = read_out.await.unwrap_or_default();
                    let err = read_err.await.unwrap_or_default();
                    let mut combined = String::from_utf8_lossy(&out).into_owned();
                    if !err.is_empty() {
                        if !combined.is_empty() && !combined.ends_with('\n') {
                            combined.push('\n');
                        }
                        combined.push_str(&String::from_utf8_lossy(&err));
                    }
                    ForegroundOutcome::Completed {
                        output: combined,
                        code: status.code().unwrap_or(-1),
                        spill_path: None,
                    }
                }
                Ok(Err(error)) => ForegroundOutcome::SpawnFailed {
                    error: error.to_string(),
                },
                Err(_) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    ForegroundOutcome::Completed {
                        output: "Remote command timed out and was terminated.".to_string(),
                        code: 124,
                        spill_path: None,
                    }
                }
            }
        })
    }

    fn spawn_background(
        &self,
        state: SessionToolState,
        request: ProcessBackgroundRequest,
    ) -> String {
        let env = self.clone();
        let id = format!(
            "remote-bg-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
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
            let _ = env.run_foreground(state, run_req).await;
        });
        id
    }

    fn run_captured(
        &self,
        workdir: &Path,
        program: &str,
        args: &[&str],
        env_vars: &[(&str, &str)],
        _timeout: Duration,
    ) -> io::Result<CapturedOutput> {
        let mut script = format!("cd {} && ", posix_quote(&posix_path(workdir)));
        for (k, v) in env_vars {
            script.push_str(&format!("{k}={} ", posix_quote(v)));
        }
        script.push_str(&posix_quote(program));
        for arg in args {
            script.push(' ');
            script.push_str(&posix_quote(arg));
        }
        self.transport.exec_script(&script, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_quote_neutralizes_shell_metacharacters() {
        assert_eq!(posix_quote("a'b$c`d`"), "'a'\\''b$c`d`'");
        assert_eq!(posix_path(Path::new(r"\workspace\sub\file.rs")), "/workspace/sub/file.rs");
    }

    #[test]
    fn transport_command_builders_and_capability_matrices_are_truthful() {
        let docker = DockerEnv::docker("dev-box");
        let (prog, args) = docker.transport().build_shell_command("ls -la");
        assert_eq!(prog, "docker");
        assert_eq!(args, vec!["exec", "-i", "dev-box", "sh", "-lc", "ls -la"]);
        let docker_env = docker.into_environment();
        assert_eq!(docker_env.env_id(), "docker:dev-box");
        assert!(docker_env.capabilities().supports_sandbox);
        assert_eq!(
            docker_env.capabilities().sandbox_backend.as_deref(),
            Some("docker-container")
        );

        let wsl = WslEnv::wsl(Some("Ubuntu-24.04".to_string()));
        let (prog, args) = wsl.transport().build_shell_command("pwd");
        assert_eq!(prog, "wsl.exe");
        assert_eq!(args, vec!["-d", "Ubuntu-24.04", "--", "sh", "-lc", "pwd"]);
        let wsl_env = wsl.into_environment();
        assert_eq!(wsl_env.env_id(), "wsl:Ubuntu-24.04");
        assert!(!wsl_env.capabilities().supports_sandbox);

        let ssh = SshEnv::ssh(
            "dev@10.0.0.5",
            Some(2222),
            Some("/keys/id_ed25519".to_string()),
            vec!["-J".to_string(), "bastion".to_string()],
        );
        let (prog, args) = ssh.transport().build_shell_command("echo hi");
        assert_eq!(prog, "ssh");
        assert!(args.contains(&"-p".to_string()));
        assert!(args.contains(&"2222".to_string()));
        assert!(args.contains(&"-i".to_string()));
        assert!(args.contains(&"dev@10.0.0.5".to_string()));
        let ssh_env = ssh.into_environment();
        assert_eq!(ssh_env.env_id(), "ssh:dev@10.0.0.5");
        assert!(
            !ssh_env.capabilities().supports_sandbox,
            "agentless SSH must report supports_sandbox=false truthfully"
        );
    }
}
