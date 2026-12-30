use std::path::{Path, PathBuf};

use crate::DesktopPathResult;

/// Normalizes a Windows path string by stripping `\\?\` verbatim prefixes,
/// converting forward slashes to backslashes, and trimming redundant trailing
/// backslashes (while keeping drive roots like `D:\` intact).
pub(crate) fn normalize_windows_path_str(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_verbatim = if let Some(unc) = trimmed
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| trimmed.strip_prefix(r"\\?\unc\"))
    {
        format!(r"\\{unc}")
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        trimmed.to_string()
    };

    let mut normalized = without_verbatim.replace('/', r"\");

    // Strip redundant trailing backslashes except on drive roots (`C:\`) or UNC root (`\\`).
    while normalized.ends_with('\\') && normalized.len() > 3 {
        let bytes = normalized.as_bytes();
        // Keep `X:\` intact (already guarded by len > 3, this is defensive).
        if bytes.len() == 3 && bytes[1] == b':' && bytes[2] == b'\\' {
            break;
        }
        normalized.pop();
    }

    // Ensure bare drive root like `C:` is not accidentally created; `C:\` has len 3.
    normalized
}

/// Validates and normalizes an absolute local filesystem path.
pub(crate) fn prepare_local_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("path is empty".to_string());
    }
    if trimmed.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
        return Err("path contains invalid control characters".to_string());
    }

    #[cfg(windows)]
    let path = {
        let normalized = normalize_windows_path_str(trimmed);
        if normalized.contains('"') {
            return Err("path contains invalid quote character".to_string());
        }
        PathBuf::from(normalized)
    };

    #[cfg(not(windows))]
    let path = PathBuf::from(trimmed);

    if !path.is_absolute() {
        return Err("path must be absolute".to_string());
    }

    if std::fs::symlink_metadata(&path).is_err() && !path.exists() {
        return Err(format!("path does not exist: {}", path.display()));
    }

    Ok(path)
}

/// Reveals a local file or directory in the operating system's file manager.
pub(crate) fn reveal_path(raw: &str) -> DesktopPathResult {
    let path = match prepare_local_path(raw) {
        Ok(p) => p,
        Err(error) => return DesktopPathResult::err(error),
    };

    match reveal_path_native(&path) {
        Ok(()) => DesktopPathResult::ok(),
        Err(error) => DesktopPathResult::err(error),
    }
}

/// Opens a local file or directory with the operating system's default handler.
pub(crate) fn open_path(raw: &str) -> DesktopPathResult {
    let path = match prepare_local_path(raw) {
        Ok(p) => p,
        Err(error) => return DesktopPathResult::err(error),
    };

    match open_path_native(&path) {
        Ok(()) => DesktopPathResult::ok(),
        Err(error) => DesktopPathResult::err(error),
    }
}

#[cfg(windows)]
fn to_wide_null(text: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
fn shell_execute_open(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb = to_wide_null("open");
    let target = to_wide_null(&path.to_string_lossy());
    // SAFETY: `verb` and `target` are NUL-terminated UTF-16 buffers that outlive the call.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) > 32 {
        Ok(())
    } else {
        Err(format!(
            "ShellExecuteW failed with code {}",
            result as isize
        ))
    }
}

#[cfg(windows)]
fn reveal_with_com(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::Foundation::S_OK;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};

    let target = to_wide_null(&path.to_string_lossy());
    // SAFETY: Runs on our dedicated blocking worker thread; COM is balanced when initialized.
    unsafe {
        let init_hr = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let should_uninit = init_hr >= 0;

        let pidl = ILCreateFromPathW(target.as_ptr());
        if pidl.is_null() {
            if should_uninit {
                CoUninitialize();
            }
            return Err("ILCreateFromPathW returned null".to_string());
        }

        let hr = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
        ILFree(pidl);
        if should_uninit {
            CoUninitialize();
        }

        if hr == S_OK {
            Ok(())
        } else {
            Err(format!("SHOpenFolderAndSelectItems failed: 0x{hr:08x}"))
        }
    }
}

#[cfg(windows)]
fn reveal_with_explorer(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    let path_str = path.to_string_lossy();
    let mut cmd = std::process::Command::new("explorer.exe");
    if path.parent().is_none() {
        cmd.arg(path_str.as_ref());
    } else {
        cmd.raw_arg(format!("/select,\"{path_str}\""));
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch explorer.exe: {e}"))
}

#[cfg(windows)]
fn reveal_path_native(path: &Path) -> Result<(), String> {
    if path.parent().is_none() {
        return shell_execute_open(path).or_else(|_| reveal_with_explorer(path));
    }
    reveal_with_com(path).or_else(|_| reveal_with_explorer(path))
}

#[cfg(windows)]
fn open_path_native(path: &Path) -> Result<(), String> {
    shell_execute_open(path)
}

#[cfg(target_os = "macos")]
fn reveal_path_native(path: &Path) -> Result<(), String> {
    std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch Finder: {e}"))
}

#[cfg(target_os = "macos")]
fn open_path_native(path: &Path) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch open: {e}"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn percent_encode_file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(all(unix, not(target_os = "macos")))]
fn reveal_path_native(path: &Path) -> Result<(), String> {
    let uri = percent_encode_file_uri(path);
    let dbus_ok = std::process::Command::new("dbus-send")
        .args([
            "--session",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
            &format!("array:string:{uri}"),
            "string:",
        ])
        .status()
        .is_ok_and(|s| s.success());
    if dbus_ok {
        return Ok(());
    }

    let target = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    std::process::Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch xdg-open: {e}"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_path_native(path: &Path) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch xdg-open: {e}"))
}
