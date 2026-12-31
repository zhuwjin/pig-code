//! Native local `pig-daemon` lifecycle manager and updater (`nshm`) for Pig Code Desktop.
//!
//! Exports `DaemonLauncher`:
//! - `status(): Promise<DaemonBinaryStatus>`
//! - `discover(timeoutMs?: number | null): Promise<DaemonDiscoverResult>`
//! - `start(options?: DaemonStartOptions | null): Promise<DaemonStartResult>`
//! - `stop(): Promise<boolean>`
//! - `checkUpdate(repo?: string | null): Promise<DaemonUpdateInfo>`
//! - `installOrUpdate(downloadUrl: string, expectedSha256?: string | null, expectedVersion?: string | null): Promise<DaemonInstallResult>`

mod process;
mod resolve;
mod shell;
mod updater;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use nsh_core::prelude::*;

/// Key-value environment variable entry passed when launching `pig-daemon`.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct DaemonEnvEntry {
    /// Environment variable name (filtered against an internal allowlist).
    pub key: String,
    /// Environment variable value.
    pub value: String,
}

/// Options for starting a client-managed `pig-daemon` process.
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
pub struct DaemonStartOptions {
    /// Launch mode: `"default"`, `"selftest"`, or `"selftest-untrusted"`.
    pub mode: Option<String>,
    /// Working directory for the daemon process.
    pub cwd: Option<String>,
    /// Allowlisted environment variables forwarded to the daemon.
    pub env: Option<Vec<DaemonEnvEntry>>,
    /// Startup endpoint discovery timeout in milliseconds (default `15000`).
    pub timeout_ms: Option<u32>,
}

/// Current installation and runtime status of the local `pig-daemon` binary.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct DaemonBinaryStatus {
    /// Whether a `pig-daemon` binary was found on this machine.
    pub installed: bool,
    /// Resolved absolute path to the `pig-daemon` executable, if installed.
    pub path: Option<String>,
    /// Discovery source: `"user_bin"` (`~/.pigcode/bin`) or `"path"`.
    pub source: Option<String>,
    /// Installed daemon version string when available.
    pub version: Option<String>,
    /// Target directory used when downloading or updating `pig-daemon`.
    pub install_dir: String,
    /// Platform asset key (e.g. `"windows-x64"`, `"macos-arm64"`, `"linux-x64"`).
    pub platform_key: String,
    /// Whether this client currently owns a running managed `pig-daemon` child process.
    pub managed_running: bool,
    /// PID of the client-managed `pig-daemon` process, if running.
    pub managed_pid: Option<u32>,
}

/// Result returned by `DaemonLauncher.discover`.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct DaemonDiscoverResult {
    /// Whether an already-running local daemon endpoint was discovered.
    pub found: bool,
    /// Raw single-line JSON endpoint printed by `pig-daemon --discover`.
    pub endpoint_json: Option<String>,
    /// `true` when no `pig-daemon` executable could be found.
    pub not_found: bool,
    /// Error message when discovery failed unexpectedly.
    pub error: Option<String>,
}

/// Result returned by `DaemonLauncher.start`.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct DaemonStartResult {
    /// Whether `pig-daemon` started and published its endpoint JSON.
    pub ok: bool,
    /// Raw single-line JSON endpoint printed by `pig-daemon`.
    pub endpoint_json: Option<String>,
    /// Process ID of the newly launched managed daemon.
    pub pid: Option<u32>,
    /// Resolved executable path that was launched.
    pub path: Option<String>,
    /// Discovery source of the launched binary.
    pub source: Option<String>,
    /// `true` when no `pig-daemon` executable was found on disk.
    pub not_found: bool,
    /// Error message when launching failed.
    pub error: Option<String>,
}

/// Result returned by `DaemonLauncher.checkUpdate`.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct DaemonUpdateInfo {
    /// Whether the release lookup succeeded.
    pub ok: bool,
    /// Failure description when `ok` is `false`.
    pub error: Option<String>,
    /// Whether a local `pig-daemon` binary is currently installed.
    pub installed: bool,
    /// Currently installed `pig-daemon` version, if known.
    pub current_version: Option<String>,
    /// Latest available release version, if found.
    pub latest_version: Option<String>,
    /// GitHub Release tag name (e.g. `"daemon-v0.1.0"` or `"v0.1.0"`).
    pub tag_name: Option<String>,
    /// `true` when `pig-daemon` is missing or a newer release is available.
    pub update_available: bool,
    /// Matched release asset filename.
    pub asset_name: Option<String>,
    /// Matched release asset size in bytes.
    pub asset_size: Option<f64>,
    /// Direct download URL for the matched platform archive.
    pub download_url: Option<String>,
    /// Expected hex SHA-256 checksum from `pig-daemon-SHA256SUMS.txt`, if published.
    pub sha256: Option<String>,
    /// Web URL of the GitHub Release page.
    pub release_url: Option<String>,
    /// ISO-8601 publication timestamp of the release.
    pub published_at: Option<String>,
}

impl DaemonUpdateInfo {
    pub(crate) fn err(
        installed: bool,
        current_version: Option<String>,
        error: impl Into<String>,
    ) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
            installed,
            current_version,
            latest_version: None,
            tag_name: None,
            update_available: false,
            asset_name: None,
            asset_size: None,
            download_url: None,
            sha256: None,
            release_url: None,
            published_at: None,
        }
    }
}

/// Live progress snapshot reported while `DaemonLauncher.installOrUpdate` is running.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct DaemonDownloadProgress {
    /// Current phase: `"idle"`, `"downloading"`, `"verifying"`, `"extracting"`, or `"installing"`.
    pub phase: String,
    /// Bytes received so far during the active download.
    pub received_bytes: f64,
    /// Total archive size in bytes when known from `Content-Length`.
    pub total_bytes: Option<f64>,
}

/// Result returned by `DaemonLauncher.installOrUpdate`.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct DaemonInstallResult {
    /// Whether download, verification, and extraction succeeded.
    pub ok: bool,
    /// Failure reason when `ok` is `false`.
    pub error: Option<String>,
    /// Installed path of `pig-daemon(.exe)` when `ok` is `true`.
    pub path: Option<String>,
    /// Directory where the daemon binaries were installed.
    pub install_dir: Option<String>,
    /// Installed version string, if known.
    pub version: Option<String>,
    /// List of extracted binary filenames (e.g. `pig-daemon.exe`, `pig-windows-sandbox.exe`).
    pub installed_files: Vec<String>,
}

impl DaemonInstallResult {
    pub(crate) fn err(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
            path: None,
            install_dir: None,
            version: None,
            installed_files: Vec::new(),
        }
    }
}

/// Result returned by `DaemonLauncher.revealPath` and `DaemonLauncher.openPath`.
#[derive(Debug, Clone, PartialEq, Eq, JsObject)]
pub struct DesktopPathResult {
    /// Whether the native file manager or default application opened the path.
    pub ok: bool,
    /// Failure reason when `ok` is `false`.
    pub error: Option<String>,
}

impl DesktopPathResult {
    pub(crate) fn ok() -> Self {
        Self {
            ok: true,
            error: None,
        }
    }

    pub(crate) fn err(error: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(error.into()),
        }
    }
}

struct BlockingState<T> {
    result: Option<T>,
    waker: Option<Waker>,
}

struct BlockingTask<T> {
    state: Arc<Mutex<BlockingState<T>>>,
}

impl<T> Future for BlockingTask<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self.state.lock().expect("blocking task mutex poisoned");
        if let Some(value) = guard.result.take() {
            Poll::Ready(value)
        } else {
            guard.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

/// Runs a blocking closure on a dedicated OS thread without assuming a specific async runtime.
fn spawn_blocking<T, F>(task: F) -> BlockingTask<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let state = Arc::new(Mutex::new(BlockingState {
        result: None,
        waker: None,
    }));
    let worker_state = Arc::clone(&state);
    std::thread::spawn(move || {
        let value = task();
        let waker = {
            let mut guard = worker_state.lock().expect("blocking task mutex poisoned");
            guard.result = Some(value);
            guard.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    });
    BlockingTask { state }
}

/// Registers the `pig-daemon-launcher` native module.
#[native_module("pig-daemon-launcher")]
fn native_exports(registry: &mut Registry) {
    registry.module::<DaemonLauncher>();
}

/// Static helpers for resolving, starting, stopping, and updating the local `pig-daemon`.
#[module]
pub struct DaemonLauncher;

#[module]
impl DaemonLauncher {
    /// Inspects whether `pig-daemon` is installed, where it was found, and its running state.
    pub async fn status() -> DaemonBinaryStatus {
        spawn_blocking(|| {
            let resolved = resolve::find_daemon_binary();
            let pid = process::managed_pid();
            let version = resolved
                .as_ref()
                .and_then(|r| resolve::probe_installed_version(&r.path));
            DaemonBinaryStatus {
                installed: resolved.is_some(),
                path: resolved
                    .as_ref()
                    .map(|r| r.path.to_string_lossy().into_owned()),
                source: resolved.map(|r| r.source.to_string()),
                version,
                install_dir: resolve::choose_install_dir().to_string_lossy().into_owned(),
                platform_key: resolve::platform_key(),
                managed_running: pid.is_some(),
                managed_pid: pid,
            }
        })
        .await
    }

    /// Runs `pig-daemon --discover` to locate an already-running local daemon without spawning one.
    pub async fn discover(timeout_ms: Option<u32>) -> DaemonDiscoverResult {
        spawn_blocking(move || process::discover_daemon(timeout_ms)).await
    }

    /// Launches `pig-daemon` with native OS lifecycle ownership (Win32 Job Object / Unix signals).
    pub async fn start(options: Option<DaemonStartOptions>) -> DaemonStartResult {
        spawn_blocking(move || process::start_daemon(options)).await
    }

    /// Stops a specific client-managed `pig-daemon` process by PID, or all managed daemons when omitted.
    pub async fn stop(pid: Option<u32>) -> bool {
        spawn_blocking(move || process::stop_managed(pid)).await
    }

    /// Checks GitHub Releases for the latest `pig-daemon` archive matching this platform.
    pub async fn check_update(repo: Option<String>) -> DaemonUpdateInfo {
        spawn_blocking(move || updater::check_update(repo)).await
    }

    /// Downloads, verifies, extracts, and installs a `pig-daemon` release archive.
    pub async fn install_or_update(
        download_url: String,
        expected_sha256: Option<String>,
        expected_version: Option<String>,
    ) -> DaemonInstallResult {
        spawn_blocking(move || {
            updater::install_or_update(download_url, expected_sha256, expected_version)
        })
        .await
    }

    /// Returns the latest download/install progress snapshot for `installOrUpdate`.
    pub async fn install_progress() -> DaemonDownloadProgress {
        updater::current_progress()
    }

    /// Reveals a local file or folder in the operating system's native file manager.
    pub async fn reveal_path(path: String) -> DesktopPathResult {
        spawn_blocking(move || shell::reveal_path(&path)).await
    }

    /// Opens a local file or folder in the operating system's default application.
    pub async fn open_path(path: String) -> DesktopPathResult {
        spawn_blocking(move || shell::open_path(&path)).await
    }
}

#[cfg(test)]
mod tests {
    use super::resolve::{
        daemon_binary_name, find_daemon_binary_with, normalize_version_string,
        parse_version_output,
    };
    use super::shell::{normalize_windows_path_str, prepare_local_path};
    use super::updater::{
        extract_archive_binaries, extract_tag_from_release_location, extract_tags_from_atom,
        is_newer_version, is_preferred_daemon_tag, parse_sha256sums,
    };
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write_dummy_exe(path: &std::path::Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, b"dummy-binary").expect("write dummy");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod +x");
        }
    }

    #[test]
    fn binary_lookup_prefers_user_bin_over_path() {
        let root = make_temp_dir("pig-daemon-resolve");
        let user_bin = root.join("user-bin");
        let path_dir = root.join("path-dir");

        write_dummy_exe(&path_dir.join(daemon_binary_name()));
        let r1 = find_daemon_binary_with(&user_bin, Some(path_dir.as_os_str().to_os_string()));
        assert_eq!(r1.as_ref().map(|r| r.source), Some("path"));

        write_dummy_exe(&user_bin.join(daemon_binary_name()));
        let r2 = find_daemon_binary_with(&user_bin, Some(path_dir.as_os_str().to_os_string()));
        assert_eq!(r2.as_ref().map(|r| r.source), Some("user_bin"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn version_parsing_and_comparison() {
        assert_eq!(normalize_version_string("daemon-v0.2.1"), "0.2.1");
        assert_eq!(normalize_version_string("v1.0.0"), "1.0.0");
        assert_eq!(
            parse_version_output("pig-daemon 0.1.3\n"),
            Some("0.1.3".to_string())
        );
        assert!(is_newer_version(Some("0.1.0"), "0.1.1"));
        assert!(is_newer_version(Some("0.1.9"), "0.2.0"));
        assert!(!is_newer_version(Some("0.2.0"), "0.2.0"));
        assert!(!is_newer_version(Some("0.2.1"), "0.2.0"));
        assert!(is_newer_version(None, "0.1.0"));
    }

    #[test]
    fn sha256sums_parser_matches_target_asset() {
        let hash = "a".repeat(64);
        let other = "b".repeat(64);
        let txt = format!(
            "{other}  pig-daemon-macos-arm64.tar.gz\n{hash} *pig-daemon-windows-x64.zip\n"
        );
        assert_eq!(
            parse_sha256sums(&txt, "pig-daemon-windows-x64.zip"),
            Some(hash)
        );
        assert_eq!(parse_sha256sums(&txt, "missing.zip"), None);
    }

    #[test]
    fn web_release_location_and_atom_parsers_extract_tags() {
        assert_eq!(
            extract_tag_from_release_location(
                "https://github.com/zhuwjin/pig-code/releases/tag/v0.1.2"
            ),
            Some("v0.1.2".to_string())
        );
        assert_eq!(
            extract_tag_from_release_location(
                "https://github.com/zhuwjin/pig-code/releases/tag/daemon-v0.2.0/?foo=1"
            ),
            Some("daemon-v0.2.0".to_string())
        );
        assert_eq!(
            extract_tag_from_release_location("https://github.com/zhuwjin/pig-code/releases"),
            None
        );

        let atom = r#"
            <feed>
              <entry><link rel="alternate" type="text/html" href="https://github.com/zhuwjin/pig-code/releases/tag/relay-v0.1.3"/></entry>
              <entry><link rel="alternate" type="text/html" href="https://github.com/zhuwjin/pig-code/releases/tag/v0.1.2"/></entry>
              <entry><link rel="alternate" type="text/html" href="https://github.com/zhuwjin/pig-code/releases/tag/v0.1.2"/></entry>
              <entry><link rel="alternate" type="text/html" href="https://github.com/zhuwjin/pig-code/releases/tag/daemon-v0.1.0"/></entry>
            </feed>
        "#;
        assert_eq!(
            extract_tags_from_atom(atom),
            vec!["relay-v0.1.3", "v0.1.2", "daemon-v0.1.0"]
        );
        assert!(is_preferred_daemon_tag("v0.1.2"));
        assert!(is_preferred_daemon_tag("daemon-v0.1.0"));
        assert!(!is_preferred_daemon_tag("relay-v0.1.3"));
    }

    #[test]
    fn zip_extraction_filters_allowlisted_files_and_rejects_traversal() {
        let root = make_temp_dir("pig-daemon-zip");
        let zip_path = root.join("daemon.zip");
        let stage_dir = root.join("stage");

        let file = std::fs::File::create(&zip_path).expect("create zip");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();

        writer
            .start_file(daemon_binary_name(), options)
            .expect("start daemon entry");
        writer.write_all(b"daemon-bytes").expect("write daemon");

        writer
            .start_file("../evil.exe", options)
            .expect("start traversal entry");
        writer.write_all(b"evil").expect("write evil");

        writer
            .start_file("README.txt", options)
            .expect("start readme entry");
        writer.write_all(b"ignored").expect("write readme");

        writer.finish().expect("finish zip");

        let extracted = extract_archive_binaries(&zip_path, &stage_dir, true).expect("extract");
        assert_eq!(extracted, vec![daemon_binary_name().to_string()]);
        assert!(stage_dir.join(daemon_binary_name()).is_file());
        assert!(!stage_dir.join("README.txt").exists());
        assert!(!root.join("evil.exe").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_path_normalization_strips_verbatim_and_trailing_slashes() {
        assert_eq!(
            normalize_windows_path_str(r"\\?\D:\Code\Test4\"),
            r"D:\Code\Test4"
        );
        assert_eq!(
            normalize_windows_path_str(r"D:/Code/Test4/"),
            r"D:\Code\Test4"
        );
        assert_eq!(normalize_windows_path_str(r"D:\"), r"D:\");
        assert_eq!(
            normalize_windows_path_str(r"\\?\UNC\server\share\dir\"),
            r"\\server\share\dir"
        );
    }

    #[test]
    fn prepare_local_path_validates_absolute_existing_paths() {
        assert!(prepare_local_path("").is_err());
        assert!(prepare_local_path("relative/path").is_err());
        assert!(prepare_local_path("bad\0path").is_err());

        let root = make_temp_dir("pig-shell-path");
        let prepared = prepare_local_path(&root.to_string_lossy()).expect("existing dir");
        assert!(prepared.is_absolute());
        assert!(prepared.exists());

        let missing = root.join("does-not-exist");
        assert!(prepare_local_path(&missing.to_string_lossy()).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }
}
