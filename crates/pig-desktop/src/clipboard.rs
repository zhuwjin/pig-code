#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) fn read_text() -> Result<String, String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("failed to access system clipboard: {e}"))?;
    match clipboard.get_text() {
        Ok(text) => Ok(text),
        Err(arboard::Error::ContentNotAvailable) => Ok(String::new()),
        Err(e) => Err(format!("failed to read clipboard text: {e}")),
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn read_text() -> Result<String, String> {
    use std::process::{Command, Stdio};

    if crate::platform::linux::is_wayland() && crate::platform::linux::cmd_exists("wl-paste") {
        let out = Command::new("wl-paste")
            .arg("--no-newline")
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("failed to run wl-paste: {e}"))?;
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    if crate::platform::linux::cmd_exists("xclip") {
        let out = Command::new("xclip")
            .args(["-o", "-selection", "clipboard"])
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("failed to run xclip: {e}"))?;
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    if crate::platform::linux::cmd_exists("xsel") {
        let out = Command::new("xsel")
            .args(["--clipboard", "--output"])
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("failed to run xsel: {e}"))?;
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    Err("No Linux clipboard tool found. Install `wl-clipboard` (Wayland) or `xclip`/`xsel` (X11).".to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(crate) fn read_text() -> Result<String, String> {
    Err("Desktop clipboard access is not supported on this platform.".to_string())
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) fn write_text(text: &str) -> Result<(), String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("failed to access system clipboard: {e}"))?;
    clipboard
        .set_text(text.to_string())
        .map_err(|e| format!("failed to write clipboard text: {e}"))
}

#[cfg(target_os = "linux")]
pub(crate) fn write_text(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let (bin, args): (&str, &[&str]) =
        if crate::platform::linux::is_wayland() && crate::platform::linux::cmd_exists("wl-copy") {
            ("wl-copy", &[])
        } else if crate::platform::linux::cmd_exists("xclip") {
            ("xclip", &["-i", "-selection", "clipboard"])
        } else if crate::platform::linux::cmd_exists("xsel") {
            ("xsel", &["--clipboard", "--input"])
        } else {
            return Err(
                "No Linux clipboard tool found. Install `wl-clipboard` (Wayland) or `xclip`/`xsel` (X11)."
                    .to_string(),
            );
        };
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to run {bin}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| format!("failed to write clipboard stdin: {e}"))?;
    }
    let status = child
        .wait()
        .map_err(|e| format!("failed waiting for {bin}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{bin} exited with {status}"))
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(crate) fn write_text(_text: &str) -> Result<(), String> {
    Err("Desktop clipboard access is not supported on this platform.".to_string())
}

/// Paste arbitrary Unicode / CJK / multiline text via clipboard and restore the previous
/// plain-text clipboard content afterward.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) fn paste_via_clipboard(text: &str) -> Result<(), String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("failed to access system clipboard: {e}"))?;
    let previous = clipboard.get_text().ok();
    clipboard
        .set_text(text.to_string())
        .map_err(|e| format!("failed to stage text in clipboard: {e}"))?;

    // Small settle delay so the OS clipboard updates before Ctrl+V / Cmd+V arrives.
    std::thread::sleep(std::time::Duration::from_millis(25));

    #[cfg(target_os = "macos")]
    let paste_res = crate::input::press_keys(&["Meta+v".to_string()]);
    #[cfg(not(target_os = "macos"))]
    let paste_res = crate::input::press_keys(&["Ctrl+v".to_string()]);

    // Give the target app time to read the clipboard before restoring the user's original text.
    std::thread::sleep(std::time::Duration::from_millis(75));

    if let Some(prev) = previous {
        let _ = clipboard.set_text(prev);
    }

    paste_res
}

#[cfg(target_os = "linux")]
pub(crate) fn paste_via_clipboard(text: &str) -> Result<(), String> {
    let previous = read_text().ok();
    write_text(text)?;
    std::thread::sleep(std::time::Duration::from_millis(30));
    let paste_res = crate::input::press_keys(&["Ctrl+v".to_string()]);
    std::thread::sleep(std::time::Duration::from_millis(80));
    if let Some(prev) = previous {
        let _ = write_text(&prev);
    }
    paste_res
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(crate) fn paste_via_clipboard(_text: &str) -> Result<(), String> {
    Err("Desktop clipboard paste is not supported on this platform.".to_string())
}
