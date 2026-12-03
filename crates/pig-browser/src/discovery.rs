use std::path::{Path, PathBuf};

/// Environment variable allowing users or tests to pin a specific Chromium-family
/// executable (Chrome, Edge, Chromium, Brave).
pub const BROWSER_EXECUTABLE_ENV: &str = "PIG_BROWSER_EXECUTABLE";

/// Locate a locally installed Chromium-family browser binary that speaks CDP.
pub fn find_browser_executable() -> Result<PathBuf, String> {
    if let Some(override_path) = std::env::var_os(BROWSER_EXECUTABLE_ENV) {
        let path = PathBuf::from(override_path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "{BROWSER_EXECUTABLE_ENV} points to a missing file: {}",
            path.display()
        ));
    }

    for candidate in platform_candidates() {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    for binary in path_binary_names() {
        if let Some(found) = find_on_path(binary) {
            return Ok(found);
        }
    }

    Err(
        "No Chromium-based browser (Chrome, Edge, Chromium, or Brave) was found on this machine. \
         Install Google Chrome or Microsoft Edge, or set PIG_BROWSER_EXECUTABLE to the browser binary path."
            .to_string(),
    )
}

#[cfg(target_os = "windows")]
fn platform_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let program_files = std::env::var_os("PROGRAMFILES").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("PROGRAMFILES(X86)").map(PathBuf::from);
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    let relative_targets = [
        r"Google\Chrome\Application\chrome.exe",
        r"Microsoft\Edge\Application\msedge.exe",
        r"BraveSoftware\Brave-Browser\Application\brave.exe",
        r"Chromium\Application\chrome.exe",
    ];

    for rel in relative_targets {
        if let Some(base) = &program_files {
            paths.push(base.join(rel));
        }
        if let Some(base) = &program_files_x86 {
            paths.push(base.join(rel));
        }
        if let Some(base) = &local_app_data {
            paths.push(base.join(rel));
        }
    }
    paths
}

#[cfg(target_os = "macos")]
fn platform_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
        PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
        PathBuf::from("/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary"),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/bin/google-chrome"),
        PathBuf::from("/usr/bin/google-chrome-stable"),
        PathBuf::from("/usr/bin/chromium"),
        PathBuf::from("/usr/bin/chromium-browser"),
        PathBuf::from("/usr/bin/microsoft-edge"),
        PathBuf::from("/usr/bin/microsoft-edge-stable"),
        PathBuf::from("/usr/bin/brave-browser"),
        PathBuf::from("/snap/bin/chromium"),
    ]
}

#[cfg(target_os = "windows")]
fn path_binary_names() -> &'static [&'static str] {
    &["chrome.exe", "msedge.exe", "brave.exe", "chromium.exe"]
}

#[cfg(not(target_os = "windows"))]
fn path_binary_names() -> &'static [&'static str] {
    &[
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "microsoft-edge-stable",
        "brave-browser",
    ]
}

fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path_env = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_env) {
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}
