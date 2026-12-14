use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// Default sensitive applications blocked from automated desktop inspection/control.
pub const DEFAULT_DENIED_APPS: &[&str] = &[
    "1password",
    "bitwarden",
    "keepass",
    "keepassxc",
    "lastpass",
    "dashlane",
    "enpass",
    "nordpass",
    "roboform",
    "keychain access",
    "credential manager",
    "windows security",
];

/// Global set of process IDs belonging to Pig Code itself (daemon + desktop client).
/// Mutating desktop actions targeting any protected PID are unconditionally denied
/// so an agent can never approve its own permission prompts or alter its own UI.
static PROTECTED_PIDS: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();

fn protected_pids() -> &'static Mutex<HashSet<u32>> {
    PROTECTED_PIDS.get_or_init(|| {
        let mut set = HashSet::new();
        set.insert(std::process::id());
        Mutex::new(set)
    })
}

/// Register a Pig Code process ID (e.g. a connected desktop client PID) as protected
/// from automated mutating actions.
pub fn register_protected_pid(pid: u32) {
    if pid == 0 {
        return;
    }
    if let Ok(mut guard) = protected_pids().lock() {
        guard.insert(pid);
    }
}

pub(crate) fn is_protected_pid(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    protected_pids()
        .lock()
        .map(|guard| guard.contains(&pid))
        .unwrap_or(false)
}

/// Effective runtime configuration for [`crate::DesktopSession`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopRuntimeConfig {
    pub enabled: bool,
    pub denied_apps: Vec<String>,
    pub allowed_apps: Vec<String>,
    pub max_screenshot_edge: u32,
}

impl Default for DesktopRuntimeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            denied_apps: DEFAULT_DENIED_APPS.iter().map(|s| (*s).to_string()).collect(),
            allowed_apps: Vec::new(),
            max_screenshot_edge: 1280,
        }
    }
}

/// Returns `true` when `action` changes desktop state or injects user input.
pub fn is_mutation_action(action: &str) -> bool {
    matches!(
        action,
        "launch_app"
            | "focus_window"
            | "window_action"
            | "click"
            | "hover"
            | "drag"
            | "type"
            | "press"
            | "scroll"
            | "select"
            | "check"
            | "uncheck"
            | "expand"
            | "collapse"
            | "scroll_to"
            | "clipboard_write"
    )
}

fn normalized(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn matches_pattern(haystack: &str, pattern: &str) -> bool {
    let p = normalized(pattern);
    if p.is_empty() {
        return false;
    }
    let h = normalized(haystack);
    if h.is_empty() {
        return false;
    }
    h == p || h.contains(&p)
}

fn looks_like_pig_code_window(app: Option<&str>, title: Option<&str>) -> bool {
    if let Some(app) = app {
        let low = normalized(app);
        if low.contains("pig-code") || low.contains("pig-daemon") || low == "nsh.exe" {
            if title.is_none_or(|t| normalized(t).contains("pig code")) {
                return true;
            }
        }
    }
    if let Some(title) = title {
        let low = normalized(title);
        if low == "pig code" || low.starts_with("pig code ") || low.ends_with(" - pig code") {
            return true;
        }
    }
    false
}

/// Validate that a target window/application is allowed under [`DesktopRuntimeConfig`].
pub(crate) fn check_target_allowed(
    config: &DesktopRuntimeConfig,
    action: &str,
    app: Option<&str>,
    title: Option<&str>,
    pid: Option<u32>,
) -> Result<(), String> {
    let mutating = is_mutation_action(action);

    // 1. Self-protection guard: never allow mutating actions against Pig Code's own UI.
    if mutating {
        if pid.is_some_and(is_protected_pid) || looks_like_pig_code_window(app, title) {
            return Err(format!(
                "Desktop `{action}` blocked by self-protection guard: automated input cannot target Pig Code's own window."
            ));
        }
    }

    // 2. Sensitive application denylist: always enforce built-in password managers
    //    plus any user-configured denied_apps entries.
    for denied in DEFAULT_DENIED_APPS
        .iter()
        .copied()
        .chain(config.denied_apps.iter().map(String::as_str))
    {
        let app_hit = app.is_some_and(|a| matches_pattern(a, denied));
        let title_hit = title.is_some_and(|t| matches_pattern(t, denied));
        if app_hit || title_hit {
            return Err(format!(
                "Desktop `{action}` blocked by denied_apps policy (`{denied}`)."
            ));
        }
    }

    // 3. Optional allowlist (when non-empty, only matching apps/windows are permitted for mutations).
    if mutating && !config.allowed_apps.is_empty() {
        let allowed = config.allowed_apps.iter().any(|pattern| {
            app.is_some_and(|a| matches_pattern(a, pattern))
                || title.is_some_and(|t| matches_pattern(t, pattern))
        });
        if !allowed {
            return Err(format!(
                "Desktop `{action}` blocked: target app `{}` is not in desktop.allowed_apps.",
                app.or(title).unwrap_or("unknown")
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_protection_blocks_mutations_on_pig_code_windows_and_pids() {
        let cfg = DesktopRuntimeConfig {
            enabled: true,
            ..Default::default()
        };
        let self_pid = std::process::id();
        assert!(check_target_allowed(&cfg, "click", Some("notepad.exe"), Some("Note"), Some(self_pid)).is_err());
        assert!(check_target_allowed(&cfg, "click", Some("nsh.exe"), Some("Pig Code"), None).is_err());
        assert!(check_target_allowed(&cfg, "type", Some("unknown.exe"), Some("Pig Code"), None).is_err());
        // Read-only listing/status does not trigger self-protection block.
        assert!(check_target_allowed(&cfg, "list_windows", Some("nsh.exe"), Some("Pig Code"), Some(self_pid)).is_ok());
    }

    #[test]
    fn denied_apps_blocks_password_managers() {
        let cfg = DesktopRuntimeConfig {
            enabled: true,
            ..Default::default()
        };
        assert!(check_target_allowed(&cfg, "click", Some("1Password.exe"), Some("1Password"), Some(99999)).is_err());
        assert!(check_target_allowed(&cfg, "snapshot", Some("bitwarden.exe"), Some("Vault"), Some(99999)).is_err());
        assert!(check_target_allowed(&cfg, "click", Some("notepad.exe"), Some("Notes"), Some(99999)).is_ok());
    }

    #[test]
    fn allowed_apps_restricts_mutations_when_configured() {
        let cfg = DesktopRuntimeConfig {
            enabled: true,
            allowed_apps: vec!["notepad".into()],
            ..Default::default()
        };
        assert!(check_target_allowed(&cfg, "click", Some("notepad.exe"), Some("Draft"), Some(99999)).is_ok());
        assert!(check_target_allowed(&cfg, "click", Some("calc.exe"), Some("Calculator"), Some(99999)).is_err());
    }
}
