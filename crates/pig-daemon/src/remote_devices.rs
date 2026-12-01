//! Remote execution device management (SSH, WSL, Docker) and automatic
//! `pig-exec-server` binary provisioning (local download + upload, or remote
//! server download) with NDJSON `initialize` handshake verification.

use std::collections::HashMap;
use std::io::{Cursor, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use pig_exec_server::backends::posix_quote;
use pig_exec_server::protocol::{EnvHelloResponse, RpcRequest, RpcResponse};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const DEFAULT_RELEASE_BASE_URL: &str =
    "https://github.com/zhuwjin/pig-code/releases/download";
pub const DEFAULT_RELEASE_TAG: &str = "exec-server-v0.1.0";
pub const REMOTE_POSIX_BINARY_PATH: &str = "$HOME/.pigcode/bin/pig-exec-server";

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDeviceKind {
    Ssh,
    Wsl,
    Docker,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SshAuthMethod {
    #[default]
    Password,
    PrivateKey,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvisionMode {
    #[default]
    LocalUpload,
    RemoteDownload,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteDeviceStatus {
    #[default]
    Idle,
    Connecting,
    Downloading,
    Uploading,
    Verifying,
    Connected,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteDeviceRecord {
    pub id: String,
    pub name: String,
    pub kind: RemoteDeviceKind,
    // SSH fields
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default)]
    pub auth_method: SshAuthMethod,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub has_password: bool,
    // WSL fields
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distro: Option<String>,
    // Docker fields
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    // Common options
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
    #[serde(default)]
    pub provision_mode: ProvisionMode,
    #[serde(default = "default_release_tag")]
    pub release_tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_base_url: Option<String>,
    // Live / last-known state
    #[serde(default)]
    pub status: RemoteDeviceStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_arch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_backend: Option<String>,
    #[serde(default)]
    pub supports_sandbox: bool,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_ms: Option<u64>,
}

impl RemoteDeviceRecord {
    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            RemoteDeviceKind::Ssh => "ssh",
            RemoteDeviceKind::Wsl => "wsl",
            RemoteDeviceKind::Docker => "docker",
        }
    }
}

impl pig_core::task::EnvironmentResolver for RemoteDeviceManager {
    fn resolve(&self, remote_device_id: &str) -> Result<pig_core::task::ExecutionEnvironment, String> {
        self.resolve_environment(remote_device_id)
    }
}

fn default_release_tag() -> String {
    DEFAULT_RELEASE_TAG.to_string()
}

#[derive(Clone, Debug, Deserialize)]
pub struct RemoteDeviceInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub kind: RemoteDeviceKind,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub auth_method: SshAuthMethod,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub distro: Option<String>,
    #[serde(default)]
    pub container: Option<String>,
    #[serde(default)]
    pub default_path: Option<String>,
    #[serde(default)]
    pub provision_mode: ProvisionMode,
    #[serde(default)]
    pub release_tag: Option<String>,
    #[serde(default)]
    pub release_base_url: Option<String>,
    #[serde(default = "default_true")]
    pub auto_connect: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshConfigHostEntry {
    pub alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockerContainerEntry {
    pub name: String,
    pub image: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RemoteDiscoveryResult {
    pub ssh_hosts: Vec<SshConfigHostEntry>,
    pub wsl_distros: Vec<String>,
    pub docker_containers: Vec<DockerContainerEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxLibc {
    Gnu,
    Musl,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemotePlatform {
    pub os: String,
    pub arch: String,
    pub libc: LinuxLibc,
    pub glibc_version: Option<(u32, u32)>,
    pub has_libssl3: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAssetSpec {
    pub os: String,
    pub arch: String,
    pub libc: Option<LinuxLibc>,
    pub asset_name: String,
    pub binary_name: String,
    pub is_zip: bool,
}

struct CachedRemoteEnv {
    client: pig_exec_server::ExecServerClient,
    env: pig_core::task::ExecutionEnvironment,
    home_dir: Option<String>,
}

#[derive(Default)]
struct InnerState {
    devices: Vec<RemoteDeviceRecord>,
    secrets: HashMap<String, String>,
}

#[derive(Clone)]
pub struct RemoteDeviceManager {
    data_dir: PathBuf,
    selftest: bool,
    state: Arc<Mutex<InnerState>>,
    clients: Arc<Mutex<HashMap<String, CachedRemoteEnv>>>,
}

impl RemoteDeviceManager {
    pub fn new(data_dir: PathBuf, selftest: bool) -> Self {
        let devices = load_devices(&data_dir);
        let secrets = load_secrets(&data_dir);
        Self {
            data_dir,
            selftest,
            state: Arc::new(Mutex::new(InnerState { devices, secrets })),
            clients: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn invalidate_client(&self, id: &str) {
        self.clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(id);
    }

    /// Resolve (or lazily spawn and cache) a live [`ExecutionEnvironment`] backed
    /// by `pig-exec-server` on the configured remote device.
    pub fn resolve_environment(
        &self,
        id: &str,
    ) -> Result<pig_core::task::ExecutionEnvironment, String> {
        let device = self
            .get(id)
            .ok_or_else(|| format!("remote device `{id}` not found"))?;
        if self.selftest {
            let label = format!("selftest:{}", device.name);
            let caps = pig_core::task::EnvCapabilities::local_host();
            return Ok(pig_core::task::ExecutionEnvironment::custom_with_capabilities(
                pig_core::task::EnvironmentKind::ExecServer { label },
                caps,
                Arc::new(pig_core::task::LocalFileSystem),
                Arc::new(pig_core::task::LocalProcessService),
            ));
        }

        if let Some(env) = {
            let mut cache = self
                .clients
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(cached) = cache.get(id) {
                if cached.client.is_alive() {
                    Some(cached.env.clone())
                } else {
                    cache.remove(id);
                    None
                }
            } else {
                None
            }
        } {
            return Ok(env);
        }

        let password = self.secret_for(id);
        let remote_script = format!("exec {REMOTE_POSIX_BINARY_PATH}");
        let remote_cmd = match device.kind {
            RemoteDeviceKind::Ssh => format!("sh -lc {}", posix_quote(&remote_script)),
            RemoteDeviceKind::Wsl | RemoteDeviceKind::Docker => remote_script,
        };
        let (cmd, _askpass_guard) =
            build_transport_command(&device, password.as_deref(), &remote_cmd)?;
        let label = format!("{}:{}", device.kind_label(), device.name);
        let client = pig_exec_server::ExecServerClient::spawn_command(cmd, label)
            .map_err(|e| format!("failed to connect to remote device `{}`: {e}", device.name))?;
        let env = client.clone().into_environment();
        self.clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                id.to_string(),
                CachedRemoteEnv {
                    client,
                    env: env.clone(),
                    home_dir: None,
                },
            );
        if device.status != RemoteDeviceStatus::Connected {
            let _ = self.mutate_device(id, |d| {
                d.status = RemoteDeviceStatus::Connected;
                d.status_detail = Some("pig-exec-server ready".to_string());
                d.last_error = None;
                d.last_connected_ms = Some(now_ms());
            });
        }
        Ok(env)
    }

    /// Query (and cache) the remote device's default home directory so directory
    /// browsing starts in a useful location (e.g. `/home/jin`).
    pub fn remote_home_dir(&self, id: &str) -> Result<String, String> {
        let device = self
            .get(id)
            .ok_or_else(|| format!("remote device `{id}` not found"))?;
        if let Some(default_path) = device
            .default_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            return Ok(default_path.to_string());
        }
        if self.selftest {
            return Ok(std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| self.data_dir.display().to_string()));
        }
        if let Some(home) = self
            .clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(id)
            .and_then(|c| c.home_dir.clone())
        {
            return Ok(home);
        }
        let env = self.resolve_environment(id)?;
        let detected = env
            .process
            .run_captured(
                Path::new("/"),
                "sh",
                &["-lc", "printf %s \"$HOME\""],
                &[],
                Duration::from_secs(5),
            )
            .ok()
            .filter(|out| out.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/".to_string());
        if let Some(cached) = self
            .clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_mut(id)
        {
            cached.home_dir = Some(detected.clone());
        }
        Ok(detected)
    }

    /// Build an interactive PTY command to open a shell on the remote device at `cwd`.
    pub fn build_interactive_terminal_command(
        &self,
        id: &str,
        cwd: &Path,
        shell: Option<&str>,
    ) -> Result<(portable_pty::CommandBuilder, String, Option<Box<dyn Send + Sync>>), String> {
        let device = self
            .get(id)
            .ok_or_else(|| format!("remote device `{id}` not found"))?;
        let cwd_str = cwd.to_string_lossy().trim().to_string();
        if self.selftest {
            #[cfg(windows)]
            let mut cmd = portable_pty::CommandBuilder::new("cmd.exe");
            #[cfg(not(windows))]
            let mut cmd = portable_pty::CommandBuilder::new("sh");
            if Path::new(&cwd_str).is_dir() {
                cmd.cwd(&cwd_str);
            }
            cmd.env("TERM", "xterm-256color");
            cmd.env("COLORTERM", "truecolor");
            return Ok((cmd, format!("{} (remote)", device.name), None));
        }

        let password = self.secret_for(id);
        let shell_exec = match shell.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => format!("exec {} -l", posix_quote(s)),
            None => "exec \"${SHELL:-/bin/sh}\" -l".to_string(),
        };
        let cd_prefix = if !cwd_str.is_empty() && cwd_str != "." {
            format!("cd {} 2>/dev/null || true; ", posix_quote(&cwd_str))
        } else {
            String::new()
        };
        let remote_shell_cmd = format!("{cd_prefix}{shell_exec}");

        match device.kind {
            RemoteDeviceKind::Ssh => {
                let host = device
                    .host
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "SSH host is required".to_string())?;
                let target = match device.username.as_deref().filter(|s| !s.is_empty()) {
                    Some(user) => format!("{user}@{host}"),
                    None => host.to_string(),
                };
                let mut cmd = portable_pty::CommandBuilder::new("ssh");
                cmd.args([
                    "-tt",
                    "-o",
                    "StrictHostKeyChecking=accept-new",
                    "-o",
                    "ServerAliveInterval=15",
                    "-o",
                    "ServerAliveCountMax=3",
                ]);
                if let Some(port) = device.port {
                    cmd.args(["-p", &port.to_string()]);
                }
                let cleanup: Option<Box<dyn Send + Sync>> =
                    if device.auth_method == SshAuthMethod::Password {
                        let secret = password.ok_or_else(|| {
                            "SSH password is missing; edit the connection and re-enter the password."
                                .to_string()
                        })?;
                        let guard = create_askpass_helper()?;
                        cmd.args([
                            "-o",
                            "PubkeyAuthentication=no",
                            "-o",
                            "PreferredAuthentications=password,keyboard-interactive",
                        ]);
                        cmd.env("SSH_ASKPASS", &guard.path);
                        cmd.env("SSH_ASKPASS_REQUIRE", "force");
                        cmd.env("DISPLAY", "pig:0");
                        cmd.env("PIG_SSH_ASKPASS_SECRET", secret);
                        Some(Box::new(guard))
                    } else {
                        if let Some(id_file) =
                            device.identity_file.as_deref().filter(|s| !s.is_empty())
                        {
                            cmd.arg("-i");
                            cmd.arg(expand_tilde(id_file));
                        }
                        None
                    };
                cmd.arg(&target);
                cmd.arg(&remote_shell_cmd);
                cmd.env("TERM", "xterm-256color");
                cmd.env("COLORTERM", "truecolor");
                Ok((cmd, format!("SSH · {}", device.name), cleanup))
            }
            RemoteDeviceKind::Wsl => {
                let mut cmd = portable_pty::CommandBuilder::new("wsl.exe");
                if let Some(distro) = device.distro.as_deref().filter(|s| !s.is_empty()) {
                    cmd.args(["-d", distro]);
                }
                if let Some(user) = device.username.as_deref().filter(|s| !s.is_empty()) {
                    cmd.args(["-u", user]);
                }
                cmd.args(["--", "sh", "-lc", &remote_shell_cmd]);
                cmd.env("TERM", "xterm-256color");
                cmd.env("COLORTERM", "truecolor");
                Ok((cmd, format!("WSL · {}", device.name), None))
            }
            RemoteDeviceKind::Docker => {
                let container = device
                    .container
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Docker container name is required".to_string())?;
                let mut cmd = portable_pty::CommandBuilder::new("docker");
                cmd.args(["exec", "-it"]);
                if let Some(user) = device.username.as_deref().filter(|s| !s.is_empty()) {
                    cmd.args(["-u", user]);
                }
                if !cwd_str.is_empty() && cwd_str != "." {
                    cmd.args(["-w", &cwd_str]);
                }
                cmd.arg(container);
                cmd.args(["sh", "-lc", &shell_exec]);
                cmd.env("TERM", "xterm-256color");
                cmd.env("COLORTERM", "truecolor");
                Ok((cmd, format!("Docker · {}", device.name), None))
            }
        }
    }

    pub fn list(&self) -> Vec<RemoteDeviceRecord> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .devices
            .clone()
    }

    pub fn get(&self, id: &str) -> Option<RemoteDeviceRecord> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .devices
            .iter()
            .find(|d| d.id == id)
            .cloned()
    }

    pub fn discover(&self) -> RemoteDiscoveryResult {
        if self.selftest {
            return RemoteDiscoveryResult {
                ssh_hosts: vec![SshConfigHostEntry {
                    alias: "dev-box".to_string(),
                    hostname: Some("192.168.1.100".to_string()),
                    port: Some(22),
                    user: Some("root".to_string()),
                    identity_file: Some("~/.ssh/id_ed25519".to_string()),
                }],
                wsl_distros: vec!["Ubuntu".to_string()],
                docker_containers: vec![DockerContainerEntry {
                    name: "pig-dev".to_string(),
                    image: "ubuntu:24.04".to_string(),
                    status: "Up 2 hours".to_string(),
                }],
            };
        }
        let ssh_hosts = discover_ssh_config_hosts();
        let wsl_distros = discover_wsl_distros();
        let docker_containers = discover_docker_containers();
        RemoteDiscoveryResult {
            ssh_hosts,
            wsl_distros,
            docker_containers,
        }
    }

    pub fn add(&self, input: RemoteDeviceInput) -> Result<RemoteDeviceRecord, String> {
        validate_input(&input)?;
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("rdev-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
        let name = derive_display_name(&input);
        let password = input
            .password
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let record = RemoteDeviceRecord {
            id: id.clone(),
            name,
            kind: input.kind,
            host: normalize_opt(input.host),
            port: match input.kind {
                RemoteDeviceKind::Ssh => Some(input.port.unwrap_or(22)),
                _ => None,
            },
            username: normalize_opt(input.username),
            auth_method: input.auth_method,
            identity_file: normalize_opt(input.identity_file),
            has_password: password.is_some(),
            distro: normalize_opt(input.distro),
            container: normalize_opt(input.container),
            default_path: normalize_opt(input.default_path),
            provision_mode: input.provision_mode,
            release_tag: normalize_opt(input.release_tag)
                .unwrap_or_else(|| DEFAULT_RELEASE_TAG.to_string()),
            release_base_url: normalize_opt(input.release_base_url),
            status: if input.auto_connect {
                RemoteDeviceStatus::Connecting
            } else {
                RemoteDeviceStatus::Idle
            },
            status_detail: if input.auto_connect {
                Some("Initializing connection...".to_string())
            } else {
                None
            },
            last_error: None,
            remote_os: None,
            remote_arch: None,
            server_version: None,
            binary_path: None,
            sandbox_backend: None,
            supports_sandbox: false,
            created_at_ms: now_ms(),
            last_connected_ms: None,
        };
        {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.devices.push(record.clone());
            if let Some(secret) = password {
                guard.secrets.insert(id.clone(), secret);
            }
            save_devices(&self.data_dir, &guard.devices)?;
            save_secrets(&self.data_dir, &guard.secrets)?;
        }
        if input.auto_connect {
            self.spawn_provision(id);
        }
        Ok(record)
    }

    pub fn update(&self, input: RemoteDeviceInput) -> Result<RemoteDeviceRecord, String> {
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing remote device id".to_string())?
            .to_string();
        validate_input(&input)?;
        let updated = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let new_password = input
                .password
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(secret) = new_password {
                guard.secrets.insert(id.clone(), secret);
            } else if input.auth_method == SshAuthMethod::PrivateKey {
                guard.secrets.remove(&id);
            }
            let has_password = guard.secrets.contains_key(&id);
            let Some(existing) = guard.devices.iter_mut().find(|d| d.id == id) else {
                return Err(format!("remote device `{id}` not found"));
            };
            existing.name = derive_display_name(&input);
            existing.kind = input.kind;
            existing.host = normalize_opt(input.host);
            existing.port = match input.kind {
                RemoteDeviceKind::Ssh => Some(input.port.unwrap_or(22)),
                _ => None,
            };
            existing.username = normalize_opt(input.username);
            existing.auth_method = input.auth_method;
            existing.identity_file = normalize_opt(input.identity_file);
            existing.has_password = has_password;
            existing.distro = normalize_opt(input.distro);
            existing.container = normalize_opt(input.container);
            existing.default_path = normalize_opt(input.default_path);
            existing.provision_mode = input.provision_mode;
            if let Some(tag) = normalize_opt(input.release_tag) {
                existing.release_tag = tag;
            }
            existing.release_base_url = normalize_opt(input.release_base_url);
            if input.auto_connect {
                existing.status = RemoteDeviceStatus::Connecting;
                existing.status_detail = Some("Reconnecting...".to_string());
                existing.last_error = None;
            }
            let snapshot = existing.clone();
            save_devices(&self.data_dir, &guard.devices)?;
            save_secrets(&self.data_dir, &guard.secrets)?;
            snapshot
        };
        self.invalidate_client(&id);
        if input.auto_connect {
            self.spawn_provision(id);
        }
        Ok(updated)
    }

    pub fn delete(&self, id: &str) -> Result<bool, String> {
        self.invalidate_client(id);
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = guard.devices.len();
        guard.devices.retain(|d| d.id != id);
        guard.secrets.remove(id);
        let removed = guard.devices.len() < before;
        if removed {
            save_devices(&self.data_dir, &guard.devices)?;
            save_secrets(&self.data_dir, &guard.secrets)?;
        }
        Ok(removed)
    }

    pub fn trigger_connect(&self, id: &str) -> Result<RemoteDeviceRecord, String> {
        self.invalidate_client(id);
        let updated = self.mutate_device(id, |device| {
            device.status = RemoteDeviceStatus::Connecting;
            device.status_detail = Some("Connecting to remote host...".to_string());
            device.last_error = None;
        })?;
        self.spawn_provision(id.to_string());
        Ok(updated)
    }

    fn mutate_device(
        &self,
        id: &str,
        mutate: impl FnOnce(&mut RemoteDeviceRecord),
    ) -> Result<RemoteDeviceRecord, String> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(device) = guard.devices.iter_mut().find(|d| d.id == id) else {
            return Err(format!("remote device `{id}` not found"));
        };
        mutate(device);
        let snapshot = device.clone();
        let _ = save_devices(&self.data_dir, &guard.devices);
        Ok(snapshot)
    }

    fn secret_for(&self, id: &str) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .secrets
            .get(id)
            .cloned()
    }

    fn spawn_provision(&self, id: String) {
        let manager = self.clone();
        tokio::spawn(async move {
            manager.run_provision_flow(&id).await;
        });
    }

    async fn run_provision_flow(&self, id: &str) {
        let Some(device) = self.get(id) else {
            return;
        };
        let password = self.secret_for(id);
        if self.selftest {
            let _ = self.mutate_device(id, |d| {
                d.status = RemoteDeviceStatus::Downloading;
                d.status_detail = Some(format!(
                    "Preparing pig-exec-server ({})...",
                    d.release_tag
                ));
            });
            tokio::time::sleep(Duration::from_millis(60)).await;
            let _ = self.mutate_device(id, |d| {
                d.status = RemoteDeviceStatus::Uploading;
                d.status_detail = Some("Uploading pig-exec-server to remote host...".to_string());
            });
            tokio::time::sleep(Duration::from_millis(60)).await;
            let _ = self.mutate_device(id, |d| {
                d.status = RemoteDeviceStatus::Verifying;
                d.status_detail = Some("Verifying pig-exec-server handshake...".to_string());
            });
            tokio::time::sleep(Duration::from_millis(40)).await;
            let sandbox = match device.kind {
                RemoteDeviceKind::Docker => Some("docker-container".to_string()),
                _ => Some("linux-bwrap".to_string()),
            };
            let _ = self.mutate_device(id, |d| {
                d.status = RemoteDeviceStatus::Connected;
                d.status_detail = Some("pig-exec-server ready".to_string());
                d.last_error = None;
                d.remote_os = Some("linux".to_string());
                d.remote_arch = Some("x86_64".to_string());
                d.server_version = Some(env!("CARGO_PKG_VERSION").to_string());
                d.binary_path = Some("~/.pigcode/bin/pig-exec-server".to_string());
                d.sandbox_backend = sandbox;
                d.supports_sandbox = true;
                d.last_connected_ms = Some(now_ms());
            });
            return;
        }

        let result = self.provision_and_verify(&device, password.as_deref()).await;
        match result {
            Ok(outcome) => {
                let _ = self.mutate_device(id, |d| {
                    d.status = RemoteDeviceStatus::Connected;
                    d.status_detail = Some("pig-exec-server ready".to_string());
                    d.last_error = None;
                    d.remote_os = Some(outcome.remote_os);
                    d.remote_arch = Some(outcome.remote_arch);
                    d.server_version = Some(format!("v{}", outcome.hello.protocol_version));
                    d.binary_path = Some(outcome.binary_path);
                    d.sandbox_backend = outcome.hello.capabilities.sandbox_backend;
                    d.supports_sandbox = outcome.hello.capabilities.supports_sandbox;
                    d.last_connected_ms = Some(now_ms());
                });
            }
            Err(error) => {
                let _ = self.mutate_device(id, |d| {
                    d.status = RemoteDeviceStatus::Error;
                    d.status_detail = None;
                    d.last_error = Some(error);
                });
            }
        }
    }

    async fn provision_and_verify(
        &self,
        device: &RemoteDeviceRecord,
        password: Option<&str>,
    ) -> Result<ProvisionOutcome, String> {
        let id = device.id.clone();
        let _ = self.mutate_device(&id, |d| {
            d.status = RemoteDeviceStatus::Connecting;
            d.status_detail = Some("Detecting remote OS and architecture...".to_string());
        });

        let device_clone = device.clone();
        let password_owned = password.map(str::to_string);
        let platform = tokio::task::spawn_blocking(move || {
            detect_remote_platform(&device_clone, password_owned.as_deref())
        })
        .await
        .map_err(|e| format!("platform detection task failed: {e}"))??;

        let asset = resolve_release_asset_for_platform(&platform)?;
        let remote_os = platform.os.clone();
        let remote_arch = match asset.libc {
            Some(LinuxLibc::Musl) => format!("{} (musl)", platform.arch),
            Some(LinuxLibc::Gnu) => format!("{} (glibc)", platform.arch),
            _ => platform.arch.clone(),
        };
        let release_base = device
            .release_base_url
            .as_deref()
            .unwrap_or(DEFAULT_RELEASE_BASE_URL)
            .trim_end_matches('/')
            .to_string();
        let tag = device.release_tag.trim().to_string();

        match device.provision_mode {
            ProvisionMode::LocalUpload => {
                let _ = self.mutate_device(&id, |d| {
                    d.status = RemoteDeviceStatus::Downloading;
                    d.status_detail = Some(format!("Downloading {} ({tag})...", asset.asset_name));
                    d.remote_os = Some(remote_os.clone());
                    d.remote_arch = Some(remote_arch.clone());
                });
                let binary_bytes =
                    fetch_or_cache_binary(&self.data_dir, &release_base, &tag, &asset).await?;
                let _ = self.mutate_device(&id, |d| {
                    d.status = RemoteDeviceStatus::Uploading;
                    d.status_detail = Some(format!(
                        "Uploading pig-exec-server ({:.1} MB)...",
                        binary_bytes.len() as f64 / (1024.0 * 1024.0)
                    ));
                });
                let device_clone = device.clone();
                let password_owned = password.map(str::to_string);
                let is_windows_remote = asset.os == "windows";
                tokio::task::spawn_blocking(move || {
                    upload_binary_to_remote(
                        &device_clone,
                        password_owned.as_deref(),
                        &binary_bytes,
                        is_windows_remote,
                    )
                })
                .await
                .map_err(|e| format!("upload task failed: {e}"))??;
            }
            ProvisionMode::RemoteDownload => {
                if asset.os == "windows" {
                    return Err(
                        "Remote server download is currently supported for Linux/macOS targets; \
                         switch to Local Download & Upload for Windows remotes."
                            .to_string(),
                    );
                }
                let _ = self.mutate_device(&id, |d| {
                    d.status = RemoteDeviceStatus::Downloading;
                    d.status_detail = Some(format!(
                        "Downloading {} directly on remote host...",
                        asset.asset_name
                    ));
                    d.remote_os = Some(remote_os.clone());
                    d.remote_arch = Some(remote_arch.clone());
                });
                let device_clone = device.clone();
                let password_owned = password.map(str::to_string);
                let asset_name = asset.asset_name.clone();
                let release_base_clone = release_base.clone();
                let tag_clone = tag.clone();
                tokio::task::spawn_blocking(move || {
                    remote_download_and_install(
                        &device_clone,
                        password_owned.as_deref(),
                        &release_base_clone,
                        &tag_clone,
                        &asset_name,
                    )
                })
                .await
                .map_err(|e| format!("remote download task failed: {e}"))??;
            }
        }

        let _ = self.mutate_device(&id, |d| {
            d.status = RemoteDeviceStatus::Verifying;
            d.status_detail = Some("Verifying pig-exec-server handshake...".to_string());
        });

        let device_clone = device.clone();
        let password_owned = password.map(str::to_string);
        let is_windows_remote = asset.os == "windows";
        let (hello, binary_path) = tokio::task::spawn_blocking(move || {
            verify_remote_exec_server(&device_clone, password_owned.as_deref(), is_windows_remote)
        })
        .await
        .map_err(|e| format!("verify task failed: {e}"))??;

        Ok(ProvisionOutcome {
            remote_os,
            remote_arch,
            binary_path,
            hello,
        })
    }
}

struct ProvisionOutcome {
    remote_os: String,
    remote_arch: String,
    binary_path: String,
    hello: EnvHelloResponse,
}

fn normalize_opt(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn validate_input(input: &RemoteDeviceInput) -> Result<(), String> {
    match input.kind {
        RemoteDeviceKind::Ssh => {
            if input.host.as_deref().map(str::trim).unwrap_or("").is_empty() {
                return Err("SSH host is required".to_string());
            }
            if input
                .username
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err("SSH username is required".to_string());
            }
            if let Some(port) = input.port
                && port == 0
            {
                return Err("SSH port must be between 1 and 65535".to_string());
            }
        }
        RemoteDeviceKind::Wsl => {
            if input
                .distro
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err("WSL distribution name is required".to_string());
            }
        }
        RemoteDeviceKind::Docker => {
            if input
                .container
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                return Err("Docker container name or ID is required".to_string());
            }
        }
    }
    Ok(())
}

fn derive_display_name(input: &RemoteDeviceInput) -> String {
    if let Some(name) = normalize_opt(input.name.clone()) {
        return name;
    }
    match input.kind {
        RemoteDeviceKind::Ssh => {
            let user = input.username.as_deref().unwrap_or("root").trim();
            let host = input.host.as_deref().unwrap_or("host").trim();
            let port = input.port.unwrap_or(22);
            if port == 22 {
                format!("{user}@{host}")
            } else {
                format!("{user}@{host}:{port}")
            }
        }
        RemoteDeviceKind::Wsl => {
            let distro = input.distro.as_deref().unwrap_or("WSL").trim();
            format!("WSL · {distro}")
        }
        RemoteDeviceKind::Docker => {
            let container = input.container.as_deref().unwrap_or("container").trim();
            format!("Docker · {container}")
        }
    }
}

fn devices_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("daemon").join("remote-devices.json")
}

fn secrets_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("daemon").join("remote-device-secrets.json")
}

fn load_devices(data_dir: &Path) -> Vec<RemoteDeviceRecord> {
    let Ok(bytes) = std::fs::read(devices_file_path(data_dir)) else {
        return Vec::new();
    };
    let mut devices: Vec<RemoteDeviceRecord> = serde_json::from_slice(&bytes).unwrap_or_default();
    // Transient in-flight states from a previous daemon process revert to Idle on reload.
    for device in &mut devices {
        if matches!(
            device.status,
            RemoteDeviceStatus::Connecting
                | RemoteDeviceStatus::Downloading
                | RemoteDeviceStatus::Uploading
                | RemoteDeviceStatus::Verifying
        ) {
            device.status = RemoteDeviceStatus::Idle;
            device.status_detail = None;
        }
    }
    devices
}

fn save_devices(data_dir: &Path, devices: &[RemoteDeviceRecord]) -> Result<(), String> {
    write_restricted_json(&devices_file_path(data_dir), devices)
}

fn load_secrets(data_dir: &Path) -> HashMap<String, String> {
    let Ok(bytes) = std::fs::read(secrets_file_path(data_dir)) else {
        return HashMap::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_secrets(data_dir: &Path, secrets: &HashMap<String, String>) -> Result<(), String> {
    write_restricted_json(&secrets_file_path(data_dir), secrets)
}

fn write_restricted_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        #[cfg(windows)]
        crate::server::restrict_windows_permissions(parent);
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let encoded = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp).map_err(|e| e.to_string())?;
    file.write_all(&encoded).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    crate::server::restrict_windows_permissions(path);
    Ok(())
}

/// Minimum glibc version required by the `*-unknown-linux-gnu` release builds
/// compiled on `ubuntu-latest` (Ubuntu 24.04 = glibc 2.39). Older glibc hosts
/// automatically select the static `*-musl` binary so execution succeeds everywhere.
const MIN_GNU_GLIBC_VERSION: (u32, u32) = (2, 39);

/// Parse a `major.minor` version string (e.g. `"2.39"`, `"2.35"`).
pub fn parse_major_minor(raw: &str) -> Option<(u32, u32)> {
    let mut parts = raw.trim().split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts
        .next()?
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse::<u32>()
        .ok()?;
    Some((major, minor))
}

/// Map remote OS + architecture + detected Linux libc to the exact release
/// artifact produced by `.github/workflows/release-exec-server.yml`.
pub fn resolve_release_asset_for_platform(
    platform: &RemotePlatform,
) -> Result<ReleaseAssetSpec, String> {
    let os_lower = platform.os.trim().to_ascii_lowercase();
    let os = if os_lower.contains("linux") {
        "linux"
    } else if os_lower.contains("darwin") || os_lower.contains("macos") {
        "macos"
    } else if os_lower.contains("windows")
        || os_lower.contains("mingw")
        || os_lower.contains("msys")
        || os_lower.contains("cygwin")
    {
        "windows"
    } else {
        return Err(format!("unsupported remote OS `{}`", platform.os));
    };

    let arch_lower = platform.arch.trim().to_ascii_lowercase();
    let arch = match arch_lower.as_str() {
        "x86_64" | "amd64" | "x64" => "x64",
        "aarch64" | "arm64" => "arm64",
        _ => return Err(format!("unsupported remote architecture `{}`", platform.arch)),
    };

    if os == "windows" {
        return Ok(ReleaseAssetSpec {
            os: os.to_string(),
            arch: arch.to_string(),
            libc: None,
            asset_name: format!("pig-exec-server-windows-{arch}.zip"),
            binary_name: "pig-exec-server.exe".to_string(),
            is_zip: true,
        });
    }

    if os == "linux" {
        let use_gnu = platform.libc == LinuxLibc::Gnu
            && platform.has_libssl3
            && platform
                .glibc_version
                .is_some_and(|v| v >= MIN_GNU_GLIBC_VERSION);
        let (libc, asset_name) = if use_gnu {
            (LinuxLibc::Gnu, format!("pig-exec-server-linux-{arch}.tar.gz"))
        } else {
            (
                LinuxLibc::Musl,
                format!("pig-exec-server-linux-{arch}-musl.tar.gz"),
            )
        };
        return Ok(ReleaseAssetSpec {
            os: os.to_string(),
            arch: arch.to_string(),
            libc: Some(libc),
            asset_name,
            binary_name: "pig-exec-server".to_string(),
            is_zip: false,
        });
    }

    Ok(ReleaseAssetSpec {
        os: os.to_string(),
        arch: arch.to_string(),
        libc: None,
        asset_name: format!("pig-exec-server-{os}-{arch}.tar.gz"),
        binary_name: "pig-exec-server".to_string(),
        is_zip: false,
    })
}

/// Convenience helper for resolving an OS + arch pair with explicit libc preference.
pub fn resolve_release_asset(os_raw: &str, arch_raw: &str) -> Result<ReleaseAssetSpec, String> {
    resolve_release_asset_for_platform(&RemotePlatform {
        os: os_raw.to_string(),
        arch: arch_raw.to_string(),
        libc: LinuxLibc::Musl,
        glibc_version: None,
        has_libssl3: false,
    })
}

/// Parse `SHA256SUMS.txt` and return the expected hex digest for `asset_name`.
pub fn parse_sha256sums(contents: &str, asset_name: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == asset_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Extract `binary_name` from a `.tar.gz` or `.zip` release archive in memory.
pub fn extract_binary_from_archive(
    archive_bytes: &[u8],
    binary_name: &str,
    is_zip: bool,
) -> Result<Vec<u8>, String> {
    if is_zip {
        let mut archive = zip::ZipArchive::new(Cursor::new(archive_bytes))
            .map_err(|e| format!("failed to open zip archive: {e}"))?;
        for idx in 0..archive.len() {
            let mut file = archive
                .by_index(idx)
                .map_err(|e| format!("failed to read zip entry: {e}"))?;
            let raw_name = file
                .name()
                .map_err(|e| format!("invalid zip entry name: {e}"))?;
            let name = raw_name.replace('\\', "/");
            if name == binary_name || name.ends_with(&format!("/{binary_name}")) {
                let mut out = Vec::with_capacity(file.size() as usize);
                file.read_to_end(&mut out)
                    .map_err(|e| format!("failed to extract {binary_name} from zip: {e}"))?;
                return Ok(out);
            }
        }
        return Err(format!("binary `{binary_name}` not found in zip archive"));
    }

    let mut decoder = GzDecoder::new(Cursor::new(archive_bytes));
    let mut tar_bytes = Vec::new();
    decoder
        .read_to_end(&mut tar_bytes)
        .map_err(|e| format!("failed to decompress tar.gz archive: {e}"))?;
    extract_binary_from_tar(&tar_bytes, binary_name)
}

fn extract_binary_from_tar(tar_bytes: &[u8], binary_name: &str) -> Result<Vec<u8>, String> {
    let mut offset = 0usize;
    while offset + 512 <= tar_bytes.len() {
        let header = &tar_bytes[offset..offset + 512];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let name_end = header[0..100].iter().position(|&b| b == 0).unwrap_or(100);
        let name = String::from_utf8_lossy(&header[0..name_end]).to_string();
        let prefix_end = header[345..500]
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(155);
        let prefix = String::from_utf8_lossy(&header[345..345 + prefix_end]).to_string();
        let full_name = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let typeflag = header[156];
        let is_regular_file = typeflag == 0 || typeflag == b'0';
        let size_field = String::from_utf8_lossy(&header[124..136]);
        let size_trimmed = size_field.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
        let size = usize::from_str_radix(size_trimmed, 8).unwrap_or(0);
        let data_start = offset + 512;
        let data_end = data_start.saturating_add(size).min(tar_bytes.len());
        let normalized = full_name.trim_start_matches("./");
        if is_regular_file
            && (normalized == binary_name || normalized.ends_with(&format!("/{binary_name}")))
        {
            return Ok(tar_bytes[data_start..data_end].to_vec());
        }
        let padded = (size + 511) & !511;
        offset = data_start.saturating_add(padded);
    }
    Err(format!("binary `{binary_name}` not found in tar archive"))
}

async fn fetch_or_cache_binary(
    data_dir: &Path,
    release_base_url: &str,
    tag: &str,
    asset: &ReleaseAssetSpec,
) -> Result<Vec<u8>, String> {
    let cache_dir = data_dir.join("exec-server-cache").join(sanitize_segment(tag));
    let _ = std::fs::create_dir_all(&cache_dir);
    let archive_path = cache_dir.join(&asset.asset_name);
    let sums_path = cache_dir.join("SHA256SUMS.txt");

    // Reuse cached archive if it already matches cached SHA256SUMS.txt.
    if let (Ok(archive_bytes), Ok(sums_text)) = (
        std::fs::read(&archive_path),
        std::fs::read_to_string(&sums_path),
    ) && let Some(expected) = parse_sha256sums(&sums_text, &asset.asset_name)
        && sha256_hex(&archive_bytes) == expected
    {
        return extract_binary_from_archive(&archive_bytes, &asset.binary_name, asset.is_zip);
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(format!("pig-daemon/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))?;

    let archive_url = format!("{release_base_url}/{tag}/{}", asset.asset_name);
    let sums_url = format!("{release_base_url}/{tag}/SHA256SUMS.txt");

    let archive_resp = client.get(&archive_url).send().await;
    let archive_bytes = match archive_resp {
        Ok(resp) if resp.status().is_success() => resp
            .bytes()
            .await
            .map_err(|e| format!("failed to read `{archive_url}` body: {e}"))?
            .to_vec(),
        Ok(resp) => {
            if let Some(local) = try_local_matching_exec_server(asset) {
                return Ok(local);
            }
            return Err(format!(
                "failed to download `{archive_url}`: HTTP {}",
                resp.status()
            ));
        }
        Err(err) => {
            if let Some(local) = try_local_matching_exec_server(asset) {
                return Ok(local);
            }
            return Err(format!("failed to download `{archive_url}`: {err}"));
        }
    };

    if let Ok(sums_resp) = client.get(&sums_url).send().await
        && sums_resp.status().is_success()
        && let Ok(sums_text) = sums_resp.text().await
    {
        if let Some(expected) = parse_sha256sums(&sums_text, &asset.asset_name) {
            let actual = sha256_hex(&archive_bytes);
            if actual != expected {
                return Err(format!(
                    "SHA256 mismatch for {}: expected {expected}, got {actual}",
                    asset.asset_name
                ));
            }
        }
        let _ = std::fs::write(&sums_path, &sums_text);
    }

    let _ = std::fs::write(&archive_path, &archive_bytes);
    extract_binary_from_archive(&archive_bytes, &asset.binary_name, asset.is_zip)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn sanitize_segment(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "latest".to_string()
    } else {
        clean
    }
}

fn try_local_matching_exec_server(asset: &ReleaseAssetSpec) -> Option<Vec<u8>> {
    let host_os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        return None;
    };
    let host_arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    if host_os != asset.os || host_arch != asset.arch {
        return None;
    }
    let current = std::env::current_exe().ok()?;
    let candidate = current.parent()?.join(&asset.binary_name);
    std::fs::read(candidate).ok()
}

struct AskpassGuard {
    path: PathBuf,
}

impl Drop for AskpassGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn create_askpass_helper() -> Result<AskpassGuard, String> {
    let id = uuid::Uuid::new_v4().simple();
    #[cfg(windows)]
    let (path, content) = (
        std::env::temp_dir().join(format!("pig-ssh-askpass-{id}.cmd")),
        "@echo off\r\necho %PIG_SSH_ASKPASS_SECRET%\r\n",
    );
    #[cfg(unix)]
    let (path, content) = (
        std::env::temp_dir().join(format!("pig-ssh-askpass-{id}.sh")),
        "#!/bin/sh\nprintf '%s\\n' \"$PIG_SSH_ASKPASS_SECRET\"\n",
    );
    let mut opts = std::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o700);
    }
    let mut file = opts
        .open(&path)
        .map_err(|e| format!("failed to create SSH askpass helper: {e}"))?;
    file.write_all(content.as_bytes())
        .map_err(|e| format!("failed to write SSH askpass helper: {e}"))?;
    Ok(AskpassGuard { path })
}

fn expand_tilde(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest).display().to_string();
    }
    raw.to_string()
}

fn build_transport_command(
    device: &RemoteDeviceRecord,
    password: Option<&str>,
    remote_cmd: &str,
) -> Result<(Command, Option<AskpassGuard>), String> {
    match device.kind {
        RemoteDeviceKind::Ssh => {
            let host = device.host.as_deref().unwrap_or("").trim();
            let user = device.username.as_deref().unwrap_or("").trim();
            let target = if user.is_empty() {
                host.to_string()
            } else {
                format!("{user}@{host}")
            };
            let mut cmd = Command::new("ssh");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt as _;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            cmd.args([
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "ConnectTimeout=15",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
            ]);
            if let Some(port) = device.port {
                cmd.arg("-p").arg(port.to_string());
            }
            let askpass_guard = if device.auth_method == SshAuthMethod::Password {
                let secret = password.ok_or_else(|| {
                    "SSH password is missing; edit the connection and re-enter the password."
                        .to_string()
                })?;
                let guard = create_askpass_helper()?;
                cmd.args([
                    "-o",
                    "PubkeyAuthentication=no",
                    "-o",
                    "PreferredAuthentications=password,keyboard-interactive",
                ]);
                cmd.env("SSH_ASKPASS", &guard.path);
                cmd.env("SSH_ASKPASS_REQUIRE", "force");
                cmd.env("DISPLAY", "pig:0");
                cmd.env("PIG_SSH_ASKPASS_SECRET", secret);
                Some(guard)
            } else {
                cmd.args(["-o", "BatchMode=yes"]);
                if let Some(id_file) = device.identity_file.as_deref().filter(|s| !s.is_empty()) {
                    cmd.arg("-i").arg(expand_tilde(id_file));
                }
                None
            };
            cmd.arg(&target);
            cmd.arg(remote_cmd);
            Ok((cmd, askpass_guard))
        }
        RemoteDeviceKind::Wsl => {
            let mut cmd = Command::new("wsl.exe");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt as _;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            if let Some(distro) = device.distro.as_deref().filter(|s| !s.is_empty()) {
                cmd.arg("-d").arg(distro);
            }
            if let Some(user) = device.username.as_deref().filter(|s| !s.is_empty()) {
                cmd.arg("-u").arg(user);
            }
            cmd.args(["--", "sh", "-lc", remote_cmd]);
            Ok((cmd, None))
        }
        RemoteDeviceKind::Docker => {
            let container = device
                .container
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Docker container name is required".to_string())?;
            let mut cmd = Command::new("docker");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt as _;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            cmd.args(["exec", "-i"]);
            if let Some(user) = device.username.as_deref().filter(|s| !s.is_empty()) {
                cmd.arg("-u").arg(user);
            }
            cmd.arg(container);
            cmd.args(["sh", "-lc", remote_cmd]);
            Ok((cmd, None))
        }
    }
}

fn run_remote_script(
    device: &RemoteDeviceRecord,
    password: Option<&str>,
    script: &str,
    stdin_bytes: Option<&[u8]>,
) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    let remote_cmd = match device.kind {
        RemoteDeviceKind::Ssh => format!("sh -lc {}", posix_quote(script)),
        RemoteDeviceKind::Wsl | RemoteDeviceKind::Docker => script.to_string(),
    };
    let (mut cmd, _guard) = build_transport_command(device, password, &remote_cmd)?;
    cmd.stdin(if stdin_bytes.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to start remote transport command: {e}"))?;
    if let Some(bytes) = stdin_bytes
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin
            .write_all(bytes)
            .map_err(|e| format!("failed to stream data to remote host: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("remote command failed: {e}"))?;
    Ok((out.status.code().unwrap_or(-1), out.stdout, out.stderr))
}

pub fn parse_platform_probe(stdout: &str) -> Option<RemotePlatform> {
    let line = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())?
        .trim();
    let mut parts = line.split_whitespace();
    let os = parts.next()?.to_string();
    let arch = parts.next()?.to_string();
    let libc = match parts.next().unwrap_or("unknown") {
        "gnu" | "glibc" => LinuxLibc::Gnu,
        "musl" => LinuxLibc::Musl,
        _ => LinuxLibc::Unknown,
    };
    let glibc_version = parts
        .next()
        .filter(|s| *s != "-" && !s.is_empty())
        .and_then(parse_major_minor);
    let has_libssl3 = parts.next().is_some_and(|s| s == "1" || s == "yes");
    Some(RemotePlatform {
        os,
        arch,
        libc,
        glibc_version,
        has_libssl3,
    })
}

fn detect_remote_platform(
    device: &RemoteDeviceRecord,
    password: Option<&str>,
) -> Result<RemotePlatform, String> {
    let script = r#"OS=$(uname -s)
ARCH=$(uname -m)
LIBC=unknown
GLIBC_VER=-
HAS_SSL3=0
if [ "$OS" = "Linux" ]; then
  if [ -e /etc/alpine-release ] || ls /lib/ld-musl-*.so.1 >/dev/null 2>&1; then
    LIBC=musl
  elif ldd --version 2>&1 | grep -qi musl; then
    LIBC=musl
  elif command -v getconf >/dev/null 2>&1 && getconf GNU_LIBC_VERSION >/dev/null 2>&1; then
    LIBC=gnu
    GLIBC_VER=$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}')
  elif ldd --version 2>&1 | grep -qiE 'glibc|gnu libc'; then
    LIBC=gnu
    GLIBC_VER=$(ldd --version 2>&1 | head -n 1 | grep -oE '[0-9]+\.[0-9]+' | tail -n 1)
  else
    LIBC=musl
  fi
  if [ -z "$GLIBC_VER" ]; then GLIBC_VER=-; fi
  if command -v ldconfig >/dev/null 2>&1 && ldconfig -p 2>/dev/null | grep -q 'libssl\.so\.3'; then
    HAS_SSL3=1
  elif ls /lib*/libssl.so.3 /usr/lib*/libssl.so.3 /usr/lib/*/libssl.so.3 >/dev/null 2>&1; then
    HAS_SSL3=1
  fi
fi
printf '%s %s %s %s %s\n' "$OS" "$ARCH" "$LIBC" "$GLIBC_VER" "$HAS_SSL3""#;
    let (code, stdout, stderr) = run_remote_script(device, password, script, None)?;
    if code == 0 {
        let stdout_str = String::from_utf8_lossy(&stdout);
        if let Some(platform) = parse_platform_probe(&stdout_str) {
            return Ok(platform);
        }
    }
    let err = String::from_utf8_lossy(&stderr).trim().to_string();
    Err(if err.is_empty() {
        format!("failed to detect remote OS/arch (exit code {code})")
    } else {
        format!("failed to connect / detect remote OS/arch: {err}")
    })
}

fn upload_binary_to_remote(
    device: &RemoteDeviceRecord,
    password: Option<&str>,
    binary_bytes: &[u8],
    is_windows_remote: bool,
) -> Result<(), String> {
    if is_windows_remote {
        return Err(
            "Uploading directly to a Windows remote via POSIX sh is not yet supported.".to_string(),
        );
    }
    let script = "set -e; mkdir -p \"$HOME/.pigcode/bin\"; \
                  TMP=\"$HOME/.pigcode/bin/pig-exec-server.tmp.$$\"; \
                  cat > \"$TMP\"; \
                  chmod 755 \"$TMP\"; \
                  mv -f \"$TMP\" \"$HOME/.pigcode/bin/pig-exec-server\"";
    let (code, _stdout, stderr) = run_remote_script(device, password, script, Some(binary_bytes))?;
    if code != 0 {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(format!("failed to upload pig-exec-server: {err}"));
    }
    Ok(())
}

fn remote_download_and_install(
    device: &RemoteDeviceRecord,
    password: Option<&str>,
    release_base_url: &str,
    tag: &str,
    asset_name: &str,
) -> Result<(), String> {
    let archive_url = format!("{release_base_url}/{tag}/{asset_name}");
    let sums_url = format!("{release_base_url}/{tag}/SHA256SUMS.txt");
    let script = format!(
        "set -e; \
         WORK=$(mktemp -d 2>/dev/null || printf '/tmp/pig-exec-install-%s' \"$$\"); \
         trap 'rm -rf \"$WORK\"' EXIT; \
         mkdir -p \"$WORK\" \"$HOME/.pigcode/bin\"; \
         if command -v curl >/dev/null 2>&1; then \
           curl -fsSL {archive_url} -o \"$WORK/archive.tar.gz\"; \
           curl -fsSL {sums_url} -o \"$WORK/SHA256SUMS.txt\" || true; \
         elif command -v wget >/dev/null 2>&1; then \
           wget -qO \"$WORK/archive.tar.gz\" {archive_url}; \
           wget -qO \"$WORK/SHA256SUMS.txt\" {sums_url} || true; \
         else \
           echo 'neither curl nor wget is installed on the remote host' >&2; exit 127; \
         fi; \
         if [ -s \"$WORK/SHA256SUMS.txt\" ]; then \
           EXPECTED=$(awk -v f={asset} '$2==f || $2==\"*\"f {{print $1; exit}}' \"$WORK/SHA256SUMS.txt\"); \
           if [ -n \"$EXPECTED\" ]; then \
             if command -v sha256sum >/dev/null 2>&1; then \
               ACTUAL=$(sha256sum \"$WORK/archive.tar.gz\" | awk '{{print $1}}'); \
             elif command -v shasum >/dev/null 2>&1; then \
               ACTUAL=$(shasum -a 256 \"$WORK/archive.tar.gz\" | awk '{{print $1}}'); \
             else \
               ACTUAL=\"\"; \
             fi; \
             if [ -n \"$ACTUAL\" ] && [ \"$ACTUAL\" != \"$EXPECTED\" ]; then \
               echo \"SHA256 mismatch: expected $EXPECTED got $ACTUAL\" >&2; exit 1; \
             fi; \
           fi; \
         fi; \
         tar -xzf \"$WORK/archive.tar.gz\" -C \"$WORK\"; \
         BIN=$(find \"$WORK\" -type f -name pig-exec-server | head -n 1); \
         if [ -z \"$BIN\" ]; then echo 'pig-exec-server binary missing from archive' >&2; exit 1; fi; \
         chmod 755 \"$BIN\"; \
         mv -f \"$BIN\" \"$HOME/.pigcode/bin/pig-exec-server\"",
        archive_url = posix_quote(&archive_url),
        sums_url = posix_quote(&sums_url),
        asset = posix_quote(asset_name),
    );
    let (code, _stdout, stderr) = run_remote_script(device, password, &script, None)?;
    if code != 0 {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("remote download failed with exit code {code}")
        } else {
            format!("remote download failed: {err}")
        });
    }
    Ok(())
}

fn verify_remote_exec_server(
    device: &RemoteDeviceRecord,
    password: Option<&str>,
    is_windows_remote: bool,
) -> Result<(EnvHelloResponse, String), String> {
    if is_windows_remote {
        return Err("Windows remote verification is not yet supported".to_string());
    }
    let hello_req = RpcRequest {
        id: 1,
        method: "env.hello".to_string(),
        params: serde_json::json!({}),
    };
    let mut payload = serde_json::to_string(&hello_req).map_err(|e| e.to_string())?;
    payload.push('\n');

    let (code, stdout, stderr) = run_remote_script(
        device,
        password,
        &format!("exec {REMOTE_POSIX_BINARY_PATH}"),
        Some(payload.as_bytes()),
    )?;
    let stdout_str = String::from_utf8_lossy(&stdout);
    for line in stdout_str.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(resp) = serde_json::from_str::<RpcResponse>(trimmed) {
            if let Some(err) = resp.error {
                return Err(format!("pig-exec-server env.hello error: {}", err.message));
            }
            if let Some(result) = resp.result {
                let hello: EnvHelloResponse = serde_json::from_value(result)
                    .map_err(|e| format!("invalid env.hello response: {e}"))?;
                return Ok((hello, "~/.pigcode/bin/pig-exec-server".to_string()));
            }
        }
    }
    let err = String::from_utf8_lossy(&stderr).trim().to_string();
    Err(if err.is_empty() {
        format!("pig-exec-server did not return a valid env.hello response (exit {code})")
    } else {
        format!("pig-exec-server verification failed: {err}")
    })
}

/// Parse an OpenSSH client config file (`~/.ssh/config`) into concrete host entries.
pub fn parse_ssh_config(contents: &str) -> Vec<SshConfigHostEntry> {
    let mut entries: Vec<SshConfigHostEntry> = Vec::new();
    let mut current_indices: Vec<usize> = Vec::new();

    for raw_line in contents.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_ascii_whitespace() || c == '=') {
            Some((k, v)) => (k.trim().to_ascii_lowercase(), v.trim().trim_start_matches('=').trim()),
            None => continue,
        };
        if value.is_empty() {
            continue;
        }
        if key == "host" {
            current_indices.clear();
            for pattern in value.split_whitespace() {
                if pattern.contains('*') || pattern.contains('?') || pattern.starts_with('!') {
                    continue;
                }
                if let Some(existing_idx) = entries.iter().position(|e| e.alias == pattern) {
                    current_indices.push(existing_idx);
                } else {
                    entries.push(SshConfigHostEntry {
                        alias: pattern.to_string(),
                        hostname: None,
                        port: None,
                        user: None,
                        identity_file: None,
                    });
                    current_indices.push(entries.len() - 1);
                }
            }
            continue;
        }
        for &idx in &current_indices {
            let entry = &mut entries[idx];
            match key.as_str() {
                "hostname" if entry.hostname.is_none() => {
                    entry.hostname = Some(value.to_string());
                }
                "port" if entry.port.is_none() => {
                    entry.port = value.parse::<u16>().ok();
                }
                "user" if entry.user.is_none() => {
                    entry.user = Some(value.to_string());
                }
                "identityfile" if entry.identity_file.is_none() => {
                    entry.identity_file = Some(value.trim_matches('"').to_string());
                }
                _ => {}
            }
        }
    }
    entries
}

fn discover_ssh_config_hosts() -> Vec<SshConfigHostEntry> {
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else {
        return Vec::new();
    };
    let path = PathBuf::from(home).join(".ssh").join("config");
    let Ok(contents) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_ssh_config(&contents)
}

fn discover_wsl_distros() -> Vec<String> {
    #[cfg(not(windows))]
    {
        Vec::new()
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Ok(out) = Command::new("wsl.exe")
            .args(["-l", "-q"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        decode_wsl_list_output(&out.stdout)
    }
}

pub fn decode_wsl_list_output(bytes: &[u8]) -> Vec<String> {
    let text = if bytes.contains(&0) && bytes.len() >= 2 {
        let u16s: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.lines()
        .map(|l| l.trim_matches(|c: char| c == '\u{feff}' || c.is_whitespace() || c == '\0'))
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn discover_docker_containers() -> Vec<DockerContainerEntry> {
    let mut cmd = Command::new("docker");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let Ok(out) = cmd
        .args(["ps", "--format", "{{.Names}}\t{{.Image}}\t{{.Status}}"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let name = parts.next()?.trim();
            let image = parts.next()?.trim();
            let status = parts.next().unwrap_or("").trim();
            if name.is_empty() {
                return None;
            }
            Some(DockerContainerEntry {
                name: name.to_string(),
                image: image.to_string(),
                status: status.to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pig-remote-devices-{name}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ssh_config_parser_extracts_hosts_and_skips_wildcards() {
        let cfg = r#"
# Comment
Host *
    ServerAliveInterval 60

Host prod-api staging
    HostName 10.0.1.50
    User deploy
    Port 2222
    IdentityFile "~/.ssh/id_ed25519"

Host dev-box
    HostName 192.168.1.100
    User root
"#;
        let hosts = parse_ssh_config(cfg);
        assert_eq!(hosts.len(), 3);
        assert_eq!(hosts[0].alias, "prod-api");
        assert_eq!(hosts[0].hostname.as_deref(), Some("10.0.1.50"));
        assert_eq!(hosts[0].user.as_deref(), Some("deploy"));
        assert_eq!(hosts[0].port, Some(2222));
        assert_eq!(hosts[0].identity_file.as_deref(), Some("~/.ssh/id_ed25519"));
        assert_eq!(hosts[2].alias, "dev-box");
        assert_eq!(hosts[2].port, None);
    }

    #[test]
    fn release_asset_mapping_covers_all_eight_targets_and_auto_detects_libc() {
        let cases = [
            // Alpine / musl Linux -> musl static
            (
                RemotePlatform {
                    os: "Linux".into(),
                    arch: "x86_64".into(),
                    libc: LinuxLibc::Musl,
                    glibc_version: None,
                    has_libssl3: false,
                },
                "pig-exec-server-linux-x64-musl.tar.gz",
                false,
            ),
            (
                RemotePlatform {
                    os: "Linux".into(),
                    arch: "aarch64".into(),
                    libc: LinuxLibc::Musl,
                    glibc_version: None,
                    has_libssl3: false,
                },
                "pig-exec-server-linux-arm64-musl.tar.gz",
                false,
            ),
            // Older glibc (Ubuntu 22.04 = 2.35) -> auto-select musl static
            (
                RemotePlatform {
                    os: "Linux".into(),
                    arch: "x86_64".into(),
                    libc: LinuxLibc::Gnu,
                    glibc_version: Some((2, 35)),
                    has_libssl3: true,
                },
                "pig-exec-server-linux-x64-musl.tar.gz",
                false,
            ),
            // Modern glibc (>= 2.39) with libssl.so.3 -> gnu
            (
                RemotePlatform {
                    os: "Linux".into(),
                    arch: "x86_64".into(),
                    libc: LinuxLibc::Gnu,
                    glibc_version: Some((2, 39)),
                    has_libssl3: true,
                },
                "pig-exec-server-linux-x64.tar.gz",
                false,
            ),
            (
                RemotePlatform {
                    os: "Linux".into(),
                    arch: "aarch64".into(),
                    libc: LinuxLibc::Gnu,
                    glibc_version: Some((2, 39)),
                    has_libssl3: true,
                },
                "pig-exec-server-linux-arm64.tar.gz",
                false,
            ),
            // Modern glibc without libssl.so.3 -> auto-select musl static
            (
                RemotePlatform {
                    os: "Linux".into(),
                    arch: "x86_64".into(),
                    libc: LinuxLibc::Gnu,
                    glibc_version: Some((2, 39)),
                    has_libssl3: false,
                },
                "pig-exec-server-linux-x64-musl.tar.gz",
                false,
            ),
            // macOS & Windows
            (
                RemotePlatform {
                    os: "Darwin".into(),
                    arch: "arm64".into(),
                    libc: LinuxLibc::Unknown,
                    glibc_version: None,
                    has_libssl3: false,
                },
                "pig-exec-server-macos-arm64.tar.gz",
                false,
            ),
            (
                RemotePlatform {
                    os: "Darwin".into(),
                    arch: "x86_64".into(),
                    libc: LinuxLibc::Unknown,
                    glibc_version: None,
                    has_libssl3: false,
                },
                "pig-exec-server-macos-x64.tar.gz",
                false,
            ),
            (
                RemotePlatform {
                    os: "Windows".into(),
                    arch: "AMD64".into(),
                    libc: LinuxLibc::Unknown,
                    glibc_version: None,
                    has_libssl3: false,
                },
                "pig-exec-server-windows-x64.zip",
                true,
            ),
            (
                RemotePlatform {
                    os: "Windows".into(),
                    arch: "ARM64".into(),
                    libc: LinuxLibc::Unknown,
                    glibc_version: None,
                    has_libssl3: false,
                },
                "pig-exec-server-windows-arm64.zip",
                true,
            ),
        ];
        for (platform, expected_asset, is_zip) in cases {
            let spec = resolve_release_asset_for_platform(&platform).expect("supported target");
            assert_eq!(spec.asset_name, expected_asset, "platform={platform:?}");
            assert_eq!(spec.is_zip, is_zip);
        }

        let probed_musl = parse_platform_probe("Linux x86_64 musl - 0\n").unwrap();
        assert_eq!(probed_musl.libc, LinuxLibc::Musl);
        assert_eq!(probed_musl.glibc_version, None);

        let probed_gnu = parse_platform_probe("Linux aarch64 gnu 2.39 1\n").unwrap();
        assert_eq!(probed_gnu.libc, LinuxLibc::Gnu);
        assert_eq!(probed_gnu.glibc_version, Some((2, 39)));
        assert!(probed_gnu.has_libssl3);
    }

    #[test]
    fn sha256sums_parser_matches_standard_and_binary_mode_lines() {
        let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let text = format!("{digest}  pig-exec-server-linux-x64.tar.gz\n{digest} *pig-exec-server-windows-x64.zip\n");
        assert_eq!(
            parse_sha256sums(&text, "pig-exec-server-linux-x64.tar.gz").as_deref(),
            Some(digest)
        );
        assert_eq!(
            parse_sha256sums(&text, "pig-exec-server-windows-x64.zip").as_deref(),
            Some(digest)
        );
        assert_eq!(parse_sha256sums(&text, "missing.tar.gz"), None);
    }

    #[test]
    fn pure_rust_tar_gz_and_zip_extractors_recover_exec_server_binary() {
        let payload = b"#!/bin/sh\necho pig-exec-server\n";
        // Build a minimal POSIX ustar archive in memory.
        let mut tar = vec![0u8; 512];
        let name = b"pig-exec-server";
        tar[..name.len()].copy_from_slice(name);
        let size_oct = format!("{:011o}\0", payload.len());
        tar[124..136].copy_from_slice(size_oct.as_bytes());
        tar.extend_from_slice(payload);
        let pad = (512 - (payload.len() % 512)) % 512;
        tar.extend(std::iter::repeat_n(0u8, pad));
        tar.extend(std::iter::repeat_n(0u8, 1024));

        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar).unwrap();
        let gz_bytes = gz.finish().unwrap();

        let extracted = extract_binary_from_archive(&gz_bytes, "pig-exec-server", false).unwrap();
        assert_eq!(extracted, payload);

        // Also test zip extraction.
        let mut zip_buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut zip_buf);
            let opts = zip::write::SimpleFileOptions::default();
            writer.start_file("pig-exec-server.exe", opts).unwrap();
            writer.write_all(payload).unwrap();
            writer.finish().unwrap();
        }
        let extracted_zip =
            extract_binary_from_archive(zip_buf.get_ref(), "pig-exec-server.exe", true).unwrap();
        assert_eq!(extracted_zip, payload);
    }

    #[test]
    fn wsl_utf16_output_decodes_cleanly() {
        let utf16: Vec<u8> = "Ubuntu-24.04\r\nDebian\r\n"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(
            decode_wsl_list_output(&utf16),
            vec!["Ubuntu-24.04".to_string(), "Debian".to_string()]
        );
    }

    #[tokio::test]
    async fn selftest_add_persists_without_leaking_password_and_auto_provisions() {
        let dir = temp_dir("selftest-add");
        let mgr = RemoteDeviceManager::new(dir.clone(), true);
        let added = mgr
            .add(RemoteDeviceInput {
                id: None,
                name: None,
                kind: RemoteDeviceKind::Ssh,
                host: Some("192.168.1.100".to_string()),
                port: Some(22),
                username: Some("root".to_string()),
                auth_method: SshAuthMethod::Password,
                password: Some("super-secret-pass".to_string()),
                identity_file: None,
                distro: None,
                container: None,
                default_path: None,
                provision_mode: ProvisionMode::LocalUpload,
                release_tag: None,
                release_base_url: None,
                auto_connect: true,
            })
            .expect("add ssh device");
        assert!(added.has_password);
        assert_eq!(added.name, "root@192.168.1.100");

        // Ensure password is NOT written to remote-devices.json.
        let raw_json = std::fs::read_to_string(devices_file_path(&dir)).unwrap();
        assert!(!raw_json.contains("super-secret-pass"));

        // Wait for selftest auto-provisioning to reach Connected.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let current = mgr.get(&added.id).unwrap();
            if current.status == RemoteDeviceStatus::Connected {
                assert_eq!(current.remote_os.as_deref(), Some("linux"));
                assert_eq!(
                    current.binary_path.as_deref(),
                    Some("~/.pigcode/bin/pig-exec-server")
                );
                break;
            }
            assert!(std::time::Instant::now() < deadline, "did not connect: {current:?}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        assert!(mgr.delete(&added.id).unwrap());
        assert!(mgr.list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
