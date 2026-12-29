//! Native lifecycle management for a client-spawned `pig-daemon` child process.
//!
//! - On Windows, the spawned daemon is assigned to a Win32 Job Object configured with
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, ensuring clean termination even if the desktop
//!   client crashes or is terminated from Task Manager.
//! - On Linux, `PR_SET_PDEATHSIG` requests `SIGTERM` if the parent dies unexpectedly.
//! - On all platforms, `stop_managed()` terminates only the daemon spawned by this process
//!   (never an externally started daemon).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt as UnixCommandExt;

use crate::resolve::{self, find_daemon_binary};
use crate::{DaemonDiscoverResult, DaemonEnvEntry, DaemonStartOptions, DaemonStartResult};

/// Strict allowlist of environment variables that JS may forward to `pig-daemon`.
const ALLOWED_ENV_KEYS: &[&str] = &[
    "PIG_LOG_API",
    "RUST_LOG",
    "PIG_DATA_DIR",
    "PIG_BROWSER_CDP_URL",
    "PIG_BROWSER_HEADED",
    "PIG_BROWSER_EXECUTABLE",
    "PIG_SELFTEST_REPO_ROOT",
];

#[cfg(windows)]
struct WinJobHandle {
    raw: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
// SAFETY: Win32 Job Object handles are kernel handles safe to send across threads.
unsafe impl Send for WinJobHandle {}

#[cfg(windows)]
impl WinJobHandle {
    fn create_kill_on_close() -> Option<Self> {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        // SAFETY: Null security attributes and name create an anonymous job object.
        let handle = unsafe { CreateJobObjectW(null_mut(), null_mut()) };
        if handle.is_null() {
            return None;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` matches `JobObjectExtendedLimitInformation` size and layout.
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        Some(Self { raw: handle })
    }

    fn assign_child(&self, child: &Child) -> bool {
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        let process_handle = child.as_raw_handle();
        // SAFETY: Both handles are valid kernel handles owned by this process.
        let ok = unsafe { AssignProcessToJobObject(self.raw, process_handle) };
        ok != 0
    }
}

#[cfg(windows)]
impl Drop for WinJobHandle {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        if !self.raw.is_null() {
            // SAFETY: Handle is owned exclusively by this wrapper.
            unsafe {
                CloseHandle(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

struct ManagedDaemon {
    child: Child,
    selftest: bool,
    #[cfg(windows)]
    _job: Option<WinJobHandle>,
}

impl ManagedDaemon {
    fn shutdown(mut self) {
        #[cfg(unix)]
        {
            let pid = self.child.id() as libc::pid_t;
            // SAFETY: `pid` is our own direct child process that has not yet been reaped.
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match self.child.try_wait() {
                    Ok(Some(_)) | Err(_) => return,
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(30));
                    }
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }

        #[cfg(windows)]
        {
            let _ = self.child.kill();
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match self.child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(25));
                    }
                }
            }
            // Dropping `self._job` closes the Job Object handle and terminates any remaining
            // descendant processes (such as sandbox workers).
        }
    }
}

fn managed_daemons() -> &'static Mutex<HashMap<u32, ManagedDaemon>> {
    static SLOTS: OnceLock<Mutex<HashMap<u32, ManagedDaemon>>> = OnceLock::new();
    SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn prune_exited(map: &mut HashMap<u32, ManagedDaemon>) {
    map.retain(|_, daemon| matches!(daemon.child.try_wait(), Ok(None)));
}

/// Returns the PID of the currently running client-managed default daemon, if any.
/// Falls back to any running managed daemon when only selftest instances exist.
pub(crate) fn managed_pid() -> Option<u32> {
    let mut guard = managed_daemons().lock().ok()?;
    prune_exited(&mut guard);
    guard
        .iter()
        .find(|(_, d)| !d.selftest)
        .or_else(|| guard.iter().next())
        .map(|(pid, _)| *pid)
}

/// Stops a specific managed daemon by `pid`, or all managed daemons when `pid` is `None`.
pub(crate) fn stop_managed(pid: Option<u32>) -> bool {
    let to_stop: Vec<ManagedDaemon> = {
        let Ok(mut guard) = managed_daemons().lock() else {
            return false;
        };
        prune_exited(&mut guard);
        if let Some(target_pid) = pid {
            guard.remove(&target_pid).into_iter().collect()
        } else {
            guard.drain().map(|(_, d)| d).collect()
        }
    };
    let stopped = !to_stop.is_empty();
    for daemon in to_stop {
        daemon.shutdown();
    }
    stopped
}

fn stop_default_managed() {
    let to_stop: Vec<ManagedDaemon> = {
        let Ok(mut guard) = managed_daemons().lock() else {
            return;
        };
        prune_exited(&mut guard);
        let default_pids: Vec<u32> = guard
            .iter()
            .filter(|(_, d)| !d.selftest)
            .map(|(pid, _)| *pid)
            .collect();
        default_pids
            .into_iter()
            .filter_map(|pid| guard.remove(&pid))
            .collect()
    };
    for daemon in to_stop {
        daemon.shutdown();
    }
}

fn mode_to_args(mode: Option<&str>) -> Result<&'static [&'static str], String> {
    match mode.map(str::trim).unwrap_or("default") {
        "" | "default" => Ok(&["--print-endpoint"]),
        "selftest" => Ok(&["--selftest"]),
        "selftest-untrusted" => Ok(&["--selftest-untrusted"]),
        other => Err(format!("Unsupported pig-daemon launch mode: {other}")),
    }
}

fn is_endpoint_json_line(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return false;
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return false;
    };
    val.get("address").and_then(|v| v.as_str()).is_some()
        && val.get("token").and_then(|v| v.as_str()).is_some()
}

fn apply_common_command_config(
    cmd: &mut Command,
    cwd: Option<&str>,
    env_entries: &[DaemonEnvEntry],
) {
    if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            cmd.current_dir(path);
        }
    }
    for entry in env_entries {
        if ALLOWED_ENV_KEYS.contains(&entry.key.as_str()) && !entry.value.is_empty() {
            cmd.env(&entry.key, &entry.value);
        }
    }
    #[cfg(windows)]
    cmd.creation_flags(resolve::CREATE_NO_WINDOW);
}

/// Runs `pig-daemon --discover` without starting a new daemon.
pub(crate) fn discover_daemon(timeout_ms: Option<u32>) -> DaemonDiscoverResult {
    let Some(resolved) = find_daemon_binary() else {
        return DaemonDiscoverResult {
            found: false,
            endpoint_json: None,
            not_found: true,
            error: Some("pig-daemon executable not found".to_string()),
        };
    };
    let timeout = Duration::from_millis(u64::from(timeout_ms.unwrap_or(5000).clamp(300, 15_000)));
    let mut cmd = Command::new(&resolved.path);
    cmd.arg("--discover")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(resolve::CREATE_NO_WINDOW);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return DaemonDiscoverResult {
                found: false,
                endpoint_json: None,
                not_found: err.kind() == std::io::ErrorKind::NotFound,
                error: Some(format!("Failed to execute {}: {err}", resolved.path.display())),
            };
        }
    };

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = match child.wait_with_output() {
                    Ok(o) => o,
                    Err(err) => {
                        return DaemonDiscoverResult {
                            found: false,
                            endpoint_json: None,
                            not_found: false,
                            error: Some(err.to_string()),
                        };
                    }
                };
                if !status.success() {
                    return DaemonDiscoverResult {
                        found: false,
                        endpoint_json: None,
                        not_found: false,
                        error: None,
                    };
                }
                let stdout = String::from_utf8_lossy(&output.stdout);
                let line = stdout
                    .lines()
                    .find(|l| is_endpoint_json_line(l))
                    .map(|l| l.trim().to_string());
                return DaemonDiscoverResult {
                    found: line.is_some(),
                    endpoint_json: line,
                    not_found: false,
                    error: None,
                };
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return DaemonDiscoverResult {
                        found: false,
                        endpoint_json: None,
                        not_found: false,
                        error: Some("Timed out waiting for pig-daemon --discover".to_string()),
                    };
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                return DaemonDiscoverResult {
                    found: false,
                    endpoint_json: None,
                    not_found: false,
                    error: Some(err.to_string()),
                };
            }
        }
    }
}

#[cfg(target_os = "linux")]
/// Spawns `cmd` from a single persistent OS thread that lives for the entire
/// process lifetime. On Linux, `PR_SET_PDEATHSIG` triggers when the *calling
/// thread* exits rather than when the parent process exits, so spawning from a
/// short-lived `spawn_blocking` thread would immediately send `SIGTERM` to
/// `pig-daemon` as soon as `start_daemon` returns.
fn spawn_child_command(mut cmd: Command) -> std::io::Result<Child> {
    type SpawnRequest = (Command, mpsc::Sender<std::io::Result<Child>>);
    static SPAWNER: OnceLock<mpsc::Sender<SpawnRequest>> = OnceLock::new();
    let tx = SPAWNER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SpawnRequest>();
        std::thread::Builder::new()
            .name("pig-daemon-spawner".to_string())
            .spawn(move || {
                while let Ok((mut cmd, reply)) = rx.recv() {
                    // SAFETY: `prctl(PR_SET_PDEATHSIG, SIGTERM)` is async-signal-safe in the child after fork.
                    unsafe {
                        cmd.pre_exec(|| {
                            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                            Ok(())
                        });
                    }
                    let _ = reply.send(cmd.spawn());
                }
            })
            .expect("spawn persistent pig-daemon-spawner thread");
        tx
    });
    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send((cmd, reply_tx)).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "pig-daemon-spawner thread is unavailable",
        )
    })?;
    reply_rx.recv().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "pig-daemon-spawner thread closed before replying",
        )
    })?
}

#[cfg(not(target_os = "linux"))]
fn spawn_child_command(mut cmd: Command) -> std::io::Result<Child> {
    cmd.spawn()
}

/// Spawns `pig-daemon` under native lifecycle ownership and waits for its endpoint JSON line.
pub(crate) fn start_daemon(options: Option<DaemonStartOptions>) -> DaemonStartResult {
    let opts = options.unwrap_or_default();
    let args = match mode_to_args(opts.mode.as_deref()) {
        Ok(a) => a,
        Err(err) => {
            return DaemonStartResult {
                ok: false,
                endpoint_json: None,
                pid: None,
                path: None,
                source: None,
                not_found: false,
                error: Some(err),
            };
        }
    };

    let Some(resolved) = find_daemon_binary() else {
        return DaemonStartResult {
            ok: false,
            endpoint_json: None,
            pid: None,
            path: None,
            source: None,
            not_found: true,
            error: Some(
                "pig-daemon is not installed. Download it from Pig Code or install pig-daemon into ~/.pigcode/bin (or PATH)."
                    .to_string(),
            ),
        };
    };

    let is_selftest = matches!(
        opts.mode.as_deref().map(str::trim),
        Some("selftest" | "selftest-untrusted")
    );

    // For normal desktop mode, stop any previous default daemon owned by this client.
    // Selftest daemons run concurrently across parallel headless test instances.
    if !is_selftest {
        stop_default_managed();
    }

    let mut cmd = Command::new(&resolved.path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_common_command_config(
        &mut cmd,
        opts.cwd.as_deref(),
        opts.env.as_deref().unwrap_or(&[]),
    );

    let mut child = match spawn_child_command(cmd) {
        Ok(c) => c,
        Err(err) => {
            return DaemonStartResult {
                ok: false,
                endpoint_json: None,
                pid: None,
                path: Some(resolved.path.to_string_lossy().into_owned()),
                source: Some(resolved.source.to_string()),
                not_found: err.kind() == std::io::ErrorKind::NotFound,
                error: Some(format!("Failed to launch {}: {err}", resolved.path.display())),
            };
        }
    };

    #[cfg(windows)]
    let job = WinJobHandle::create_kill_on_close().filter(|j| j.assign_child(&child));

    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    enum PipeEvent {
        Endpoint(String),
        StdoutClosed,
    }

    let (tx, rx) = mpsc::channel::<PipeEvent>();
    let stderr_buf = std::sync::Arc::new(Mutex::new(String::new()));

    if let Some(out) = stdout {
        let tx_out = tx.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(out);
            let mut sent_endpoint = false;
            for line in reader.lines().map_while(Result::ok) {
                if !sent_endpoint && is_endpoint_json_line(&line) {
                    sent_endpoint = true;
                    let _ = tx_out.send(PipeEvent::Endpoint(line.trim().to_string()));
                }
                // Keep draining stdout so the daemon never blocks on a full pipe buffer.
            }
            if !sent_endpoint {
                let _ = tx_out.send(PipeEvent::StdoutClosed);
            }
        });
    } else {
        let _ = tx.send(PipeEvent::StdoutClosed);
    }

    if let Some(err_stream) = stderr {
        let stderr_collect = std::sync::Arc::clone(&stderr_buf);
        std::thread::spawn(move || {
            let reader = BufReader::new(err_stream);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(mut buf) = stderr_collect.lock()
                    && buf.len() < 8192
                {
                    if !buf.is_empty() {
                        buf.push('\n');
                    }
                    buf.push_str(&line);
                }
                // Keep draining stderr after capture limit so the daemon never blocks.
            }
        });
    }

    let timeout = Duration::from_millis(u64::from(opts.timeout_ms.unwrap_or(15_000).clamp(1_000, 60_000)));
    let managed = ManagedDaemon {
        child,
        selftest: is_selftest,
        #[cfg(windows)]
        _job: job,
    };

    match rx.recv_timeout(timeout) {
        Ok(PipeEvent::Endpoint(endpoint_json)) => {
            if let Ok(mut guard) = managed_daemons().lock() {
                guard.insert(pid, managed);
            }
            DaemonStartResult {
                ok: true,
                endpoint_json: Some(endpoint_json),
                pid: Some(pid),
                path: Some(resolved.path.to_string_lossy().into_owned()),
                source: Some(resolved.source.to_string()),
                not_found: false,
                error: None,
            }
        }
        Ok(PipeEvent::StdoutClosed) => {
            let mut managed = managed;
            let exit_code = managed
                .child
                .wait()
                .ok()
                .and_then(|s| s.code())
                .map(|c| c.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            managed.shutdown();
            let err_text = stderr_buf
                .lock()
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    format!("pig-daemon exited before publishing endpoint (code {exit_code})")
                });
            DaemonStartResult {
                ok: false,
                endpoint_json: None,
                pid: None,
                path: Some(resolved.path.to_string_lossy().into_owned()),
                source: Some(resolved.source.to_string()),
                not_found: false,
                error: Some(err_text),
            }
        }
        Err(_) => {
            managed.shutdown();
            DaemonStartResult {
                ok: false,
                endpoint_json: None,
                pid: None,
                path: Some(resolved.path.to_string_lossy().into_owned()),
                source: Some(resolved.source.to_string()),
                not_found: false,
                error: Some(format!(
                    "Timed out waiting for pig-daemon {} endpoint",
                    args.join(" ")
                )),
            }
        }
    }
}
