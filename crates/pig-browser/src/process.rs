use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

// Allow generous cold-start headroom on slower Windows/CI runners initializing a
// fresh Chromium/Edge profile; normal launches still return immediately once
// DevTools prints its WebSocket URL, and early crashes fail immediately on EOF.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);

fn claimed_profiles() -> &'static Mutex<HashSet<PathBuf>> {
    static CLAIMED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    CLAIMED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn try_claim_profile(dir: &Path) -> bool {
    claimed_profiles()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(dir.to_path_buf())
}

fn release_profile(dir: &Path) {
    claimed_profiles()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(dir);
}

#[derive(Clone, Debug)]
pub struct LaunchOptions {
    pub executable: PathBuf,
    pub profile_dir: PathBuf,
    pub headless: bool,
    pub viewport_width: u32,
    pub viewport_height: u32,
}

pub struct BrowserProcess {
    child: Child,
    ws_url: String,
    profile_dir: PathBuf,
    cleanup_profile: bool,
    claimed_profile: bool,
    #[cfg(windows)]
    _job: Option<WindowsJobGuard>,
}

impl BrowserProcess {
    pub async fn launch(mut options: LaunchOptions, mut cleanup_profile: bool) -> Result<Self, String> {
        let mut claimed_profile = false;
        if !cleanup_profile {
            if try_claim_profile(&options.profile_dir) {
                claimed_profile = true;
            } else {
                // Another live session already holds this persistent profile's SingletonLock;
                // fall back to an isolated ephemeral profile so both sessions work concurrently.
                let fallback = std::env::temp_dir().join(format!(
                    "pig-browser-fallback-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0)
                ));
                options.profile_dir = fallback;
                cleanup_profile = true;
            }
        }

        if let Err(error) = std::fs::create_dir_all(&options.profile_dir) {
            if claimed_profile {
                release_profile(&options.profile_dir);
            }
            return Err(format!(
                "Failed to create browser profile directory {}: {error}",
                options.profile_dir.display()
            ));
        }

        // Prevent Chromium's Windows startup blank-password probe
        // (`password_manager_util_win.cc` -> `LogonUser(user, ".", "", ...)`)
        // from emitting Event ID 4625 (0xc000006a) and locking out local Windows
        // accounts when launching fresh temporary profiles.
        #[cfg(windows)]
        let _ = seed_windows_local_state(&options.profile_dir);

        let mut cmd = Command::new(&options.executable);
        if options.headless {
            cmd.arg("--headless=new");
        }
        cmd.arg("--remote-debugging-port=0")
            .arg("--remote-debugging-address=127.0.0.1")
            .arg(format!("--user-data-dir={}", options.profile_dir.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-background-networking")
            .arg("--disable-background-timer-throttling")
            .arg("--disable-backgrounding-occluded-windows")
            .arg("--disable-renderer-backgrounding")
            .arg("--disable-default-apps")
            .arg("--disable-extensions")
            .arg("--disable-sync")
            .arg("--disable-dev-shm-usage")
            .arg("--metrics-recording-only")
            .arg("--disable-save-password-bubble")
            .arg("--password-store=basic")
            .arg("--use-mock-keychain")
            .arg(format!(
                "--window-size={},{}",
                options.viewport_width, options.viewport_height
            ))
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        if should_disable_sandbox() {
            cmd.arg("--no-sandbox");
        }

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            if options.headless {
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
        }

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => {
                if claimed_profile {
                    release_profile(&options.profile_dir);
                }
                return Err(format!(
                    "Failed to launch browser {}: {error}",
                    options.executable.display()
                ));
            }
        };

        #[cfg(windows)]
        let job = child.id().and_then(attach_windows_job);

        let stderr = match child.stderr.take() {
            Some(stderr) => stderr,
            None => {
                let _ = child.start_kill();
                if claimed_profile {
                    release_profile(&options.profile_dir);
                }
                return Err("Browser process stderr was not captured".to_string());
            }
        };

        let ws_url = match read_devtools_ws_url(stderr).await {
            Ok(url) => url,
            Err(error) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                if claimed_profile {
                    release_profile(&options.profile_dir);
                }
                if cleanup_profile {
                    let _ = std::fs::remove_dir_all(&options.profile_dir);
                }
                return Err(error);
            }
        };

        Ok(Self {
            child,
            ws_url,
            profile_dir: options.profile_dir,
            cleanup_profile,
            claimed_profile,
            #[cfg(windows)]
            _job: job,
        })
    }

    pub fn ws_url(&self) -> &str {
        &self.ws_url
    }

    pub fn profile_dir(&self) -> &Path {
        &self.profile_dir
    }

    pub async fn shutdown(&mut self) {
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        if self.claimed_profile {
            release_profile(&self.profile_dir);
        }
        if self.cleanup_profile {
            let dir = self.profile_dir.clone();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

async fn read_devtools_ws_url(stderr: tokio::process::ChildStderr) -> Result<String, String> {
    let mut lines = BufReader::new(stderr).lines();
    let mut tail = Vec::new();
    let result = tokio::time::timeout(LAUNCH_TIMEOUT, async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(url) = parse_devtools_listening_line(&line) {
                // Drain remaining stderr in background so the browser never blocks on a full pipe.
                tokio::spawn(async move {
                    while let Ok(Some(_)) = lines.next_line().await {}
                });
                return Ok(url);
            }
            if tail.len() >= 12 {
                tail.remove(0);
            }
            tail.push(line);
        }
        Err(format!(
            "Browser exited before publishing DevTools WebSocket URL. Last stderr lines: {}",
            tail.join(" | ")
        ))
    })
    .await;

    match result {
        Ok(inner) => inner,
        Err(_) => {
            if tail.is_empty() {
                Err(format!(
                    "Timed out after {}s waiting for browser DevTools WebSocket URL",
                    LAUNCH_TIMEOUT.as_secs()
                ))
            } else {
                Err(format!(
                    "Timed out after {}s waiting for browser DevTools WebSocket URL. Last stderr lines: {}",
                    LAUNCH_TIMEOUT.as_secs(),
                    tail.join(" | ")
                ))
            }
        }
    }
}

pub(crate) fn parse_devtools_listening_line(line: &str) -> Option<String> {
    const PREFIX: &str = "DevTools listening on ";
    let idx = line.find(PREFIX)?;
    let url = line[idx + PREFIX.len()..].trim();
    if url.starts_with("ws://") || url.starts_with("wss://") {
        Some(url.to_string())
    } else {
        None
    }
}

fn should_disable_sandbox() -> bool {
    if std::env::var_os("PIG_BROWSER_NO_SANDBOX").is_some_and(|v| v == "1" || v == "true") {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        // Chromium refuses to run with its setuid/namespace sandbox as UID 0 (Docker/CI root).
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(windows)]
struct WindowsJobGuard(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for WindowsJobGuard {}
#[cfg(windows)]
unsafe impl Sync for WindowsJobGuard {}

#[cfg(windows)]
impl Drop for WindowsJobGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
fn attach_windows_job(pid: u32) -> Option<WindowsJobGuard> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    unsafe {
        let job = CreateJobObjectW(None, None).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .is_err()
        {
            let _ = CloseHandle(job);
            return None;
        }
        let Ok(process) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) else {
            let _ = CloseHandle(job);
            return None;
        };
        let assigned = AssignProcessToJobObject(job, process).is_ok();
        let _ = CloseHandle(process);
        if !assigned {
            let _ = CloseHandle(job);
            return None;
        }
        Some(WindowsJobGuard(job))
    }
}

/// Pre-seed Chromium's `Local State` on Windows for fresh profile directories so
/// `password_manager_util_win.cc` skips its startup `LogonUser(user, ".", "", ...)`
/// blank-password probe (which otherwise logs Security Event 4625 / 0xc000006a and
/// can lock out local Windows accounts with lockout policies).
#[cfg_attr(not(windows), allow(dead_code))]
fn seed_windows_local_state(profile_dir: &std::path::Path) -> std::io::Result<()> {
    let local_state = profile_dir.join("Local State");
    if local_state.exists() {
        return Ok(());
    }
    // Chromium `base::Time` stores microseconds since 1601-01-01 00:00:00 UTC.
    // Offset between 1601-01-01 and 1970-01-01 is 11_644_473_600 seconds.
    // Add 10 years of headroom so `sam_last_changed <= pref_last_changed` always holds.
    const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    const TEN_YEARS_SECS: u64 = 10 * 365 * 24 * 3600;
    let unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1_700_000_000);
    let win_us = unix_secs
        .saturating_add(WINDOWS_TO_UNIX_EPOCH_SECS)
        .saturating_add(TEN_YEARS_SECS)
        .saturating_mul(1_000_000);
    let payload = format!(
        r#"{{"password_manager":{{"is_biometric_avaliable":false,"os_password_blank":false,"os_password_last_changed":"{win_us}"}}}}"#
    );
    std::fs::write(local_state, payload)
}

#[cfg(test)]
mod tests {
    use super::{parse_devtools_listening_line, seed_windows_local_state};

    #[test]
    fn parses_devtools_ws_url_from_stderr_line() {
        let line = "DevTools listening on ws://127.0.0.1:51234/devtools/browser/abc-123\r";
        assert_eq!(
            parse_devtools_listening_line(line).as_deref(),
            Some("ws://127.0.0.1:51234/devtools/browser/abc-123")
        );
        assert_eq!(parse_devtools_listening_line("unrelated stderr noise"), None);
    }

    #[test]
    fn seeds_local_state_without_overwriting_existing_profile() {
        let dir = std::env::temp_dir().join(format!(
            "pig-browser-seed-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        seed_windows_local_state(&dir).unwrap();
        let raw = std::fs::read_to_string(dir.join("Local State")).unwrap();
        let json: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(json["password_manager"]["os_password_blank"], false);
        let ts: u64 = json["password_manager"]["os_password_last_changed"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(ts > 13_000_000_000_000_000);

        // Must never overwrite an existing Local State file.
        std::fs::write(dir.join("Local State"), r#"{"custom":true}"#).unwrap();
        seed_windows_local_state(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("Local State")).unwrap(),
            r#"{"custom":true}"#
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
