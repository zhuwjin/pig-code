//! Binary discovery, install directory selection, and version metadata helpers.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Windows creation flag to avoid flashing a console window.
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Metadata written next to an installed `pig-daemon` binary by the updater.
pub(crate) const VERSION_META_FILE: &str = "pig-daemon.version.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InstalledVersionMeta {
    pub version: String,
    pub binary_size: u64,
    pub binary_mtime_ms: u64,
    pub installed_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedDaemon {
    pub path: PathBuf,
    pub source: &'static str,
}

/// Platform key aligned with GitHub Release assets (`pig-daemon-<platform>.{zip,tar.gz}`).
pub(crate) fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        "linux" => "linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

/// Expected archive extension for the current platform.
pub(crate) fn archive_ext() -> &'static str {
    if cfg!(windows) {
        "zip"
    } else {
        "tar.gz"
    }
}

/// Main daemon executable filename for the current platform.
pub(crate) fn daemon_binary_name() -> &'static str {
    if cfg!(windows) {
        "pig-daemon.exe"
    } else {
        "pig-daemon"
    }
}

/// Allowlisted binary filenames that may be extracted from a daemon release archive.
pub(crate) fn is_allowed_archive_binary(file_name: &str) -> bool {
    if cfg!(windows) {
        file_name.eq_ignore_ascii_case("pig-daemon.exe")
            || file_name.eq_ignore_ascii_case("pig-windows-sandbox.exe")
    } else if cfg!(target_os = "linux") {
        file_name == "pig-daemon" || file_name == "pig-linux-sandbox"
    } else {
        file_name == "pig-daemon"
    }
}

/// Returns the Pig Code data directory (`$PIG_DATA_DIR` or `~/.pigcode`).
pub(crate) fn pig_data_dir() -> PathBuf {
    if let Ok(explicit) = std::env::var("PIG_DATA_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    {
        return home.join(".pigcode");
    }
    std::env::temp_dir().join("pigcode")
}

/// User-scoped fallback bin directory (`~/.pigcode/bin`).
pub(crate) fn user_bin_dir() -> PathBuf {
    pig_data_dir().join("bin")
}

/// Returns the parent directory of the running desktop executable, if available.
pub(crate) fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
}

/// Resolves `pig-daemon` across sibling directories, bundled assets, user bin, and `PATH`.
pub(crate) fn find_daemon_binary() -> Option<ResolvedDaemon> {
    find_daemon_binary_with(
        current_exe_dir().as_deref(),
        &user_bin_dir(),
        std::env::var_os("PATH"),
    )
}

pub(crate) fn find_daemon_binary_with(
    exe_dir: Option<&Path>,
    user_bin: &Path,
    path_env: Option<OsString>,
) -> Option<ResolvedDaemon> {
    let bin_name = daemon_binary_name();
    if let Some(dir) = exe_dir {
        let sibling = dir.join(bin_name);
        if is_executable_file(&sibling) {
            return Some(ResolvedDaemon {
                path: sibling,
                source: "sibling",
            });
        }
        let sibling_subdir = dir.join("pig-daemon").join(bin_name);
        if is_executable_file(&sibling_subdir) {
            return Some(ResolvedDaemon {
                path: sibling_subdir,
                source: "sibling_subdir",
            });
        }
        let bundled = dir
            .join("nsh")
            .join("assets")
            .join("pig-daemon")
            .join(bin_name);
        if is_executable_file(&bundled) {
            return Some(ResolvedDaemon {
                path: bundled,
                source: "bundled",
            });
        }
    }

    let user_candidate = user_bin.join(bin_name);
    if is_executable_file(&user_candidate) {
        return Some(ResolvedDaemon {
            path: user_candidate,
            source: "user_bin",
        });
    }

    if let Some(paths) = path_env {
        for entry in std::env::split_paths(&paths) {
            let candidate = entry.join(bin_name);
            if is_executable_file(&candidate) {
                return Some(ResolvedDaemon {
                    path: candidate,
                    source: "path",
                });
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Returns `true` when `exe_dir` looks like a dev/test runner directory rather than a packaged app.
fn looks_like_dev_or_test_dir(dir: &Path) -> bool {
    let normalized = dir.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    normalized.contains("/.nsh/")
        || normalized.ends_with("/.nsh")
        || normalized.contains("/target/debug")
        || normalized.contains("/target/release")
        || normalized.contains("/target/deps")
        || normalized.contains("/appdata/local/nsh/")
        || normalized.contains("/.cache/nsh/")
}

/// Tests whether `dir` can be written to by creating and deleting a temporary probe file.
pub(crate) fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".pig-daemon-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Chooses the target directory where `install_or_update` places `pig-daemon` binaries.
///
/// Prefers the desktop executable's directory when running from a writable packaged bundle
/// (so `pig-daemon.exe` sits right next to `pig-code.exe`), otherwise falls back to `~/.pigcode/bin`.
pub(crate) fn choose_install_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("PIG_DAEMON_INSTALL_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(dir) = current_exe_dir()
        && !looks_like_dev_or_test_dir(&dir)
        && is_dir_writable(&dir)
    {
        return dir;
    }
    user_bin_dir()
}

pub(crate) fn file_fingerprint(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Some((size, mtime_ms))
}

pub(crate) fn write_version_meta(bin_path: &Path, version: &str) {
    let Some(parent) = bin_path.parent() else {
        return;
    };
    let Some((binary_size, binary_mtime_ms)) = file_fingerprint(bin_path) else {
        return;
    };
    let installed_at_ms = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let meta = InstalledVersionMeta {
        version: normalize_version_string(version),
        binary_size,
        binary_mtime_ms,
        installed_at_ms,
    };
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = std::fs::write(parent.join(VERSION_META_FILE), json);
    }
}

/// Normalizes tags such as `daemon-v0.1.2` or `v0.1.2` into `0.1.2`.
pub(crate) fn normalize_version_string(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("daemon-v") {
        return rest.to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("daemon-") {
        return rest.to_string();
    }
    if let Some(rest) = trimmed.strip_prefix('v') {
        return rest.to_string();
    }
    trimmed.to_string()
}

/// Parses `pig-daemon 0.1.0` or `0.1.0` from `--version` stdout.
pub(crate) fn parse_version_output(stdout: &str) -> Option<String> {
    let first_line = stdout.lines().next()?.trim();
    if first_line.is_empty() {
        return None;
    }
    let token = first_line
        .strip_prefix("pig-daemon")
        .map(str::trim)
        .unwrap_or(first_line);
    let normalized = normalize_version_string(token);
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// Probes the installed `pig-daemon` version, using cached sidecar metadata when unchanged.
pub(crate) fn probe_installed_version(bin_path: &Path) -> Option<String> {
    if let Some(parent) = bin_path.parent()
        && let Some((size, mtime_ms)) = file_fingerprint(bin_path)
        && let Ok(raw) = std::fs::read_to_string(parent.join(VERSION_META_FILE))
        && let Ok(meta) = serde_json::from_str::<InstalledVersionMeta>(&raw)
        && meta.binary_size == size
        && meta.binary_mtime_ms == mtime_ms
        && !meta.version.trim().is_empty()
    {
        return Some(meta.version);
    }

    let mut cmd = Command::new(bin_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let output = child.wait_with_output().ok()?;
                let stdout = String::from_utf8_lossy(&output.stdout);
                return parse_version_output(&stdout);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
}
