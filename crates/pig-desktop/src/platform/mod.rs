use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
mod macos;
pub(crate) mod parse;
#[cfg(target_os = "windows")]
mod windows;

/// Rectangle in OS screen coordinates (pixels matching the host's screen coordinate space).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn center(self) -> (i32, i32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }
}

/// One physical display monitor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
    pub primary: bool,
}

/// Top-level visible desktop window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: String,
    pub title: String,
    pub app: String,
    pub pid: u32,
    pub bounds: Rect,
    pub focused: bool,
}

/// Window lifecycle / geometry operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WindowAction {
    Minimize,
    Maximize,
    Restore,
    Close,
    Move { x: i32, y: i32 },
    Resize { width: i32, height: i32 },
}

/// Normalized cross-platform accessibility tree node.
#[derive(Clone, Debug, Default)]
pub struct A11yNode {
    pub role: String,
    pub name: String,
    pub automation_id: Option<String>,
    pub value: Option<String>,
    pub toggle_state: Option<String>,
    pub expanded: Option<bool>,
    pub selected: Option<bool>,
    pub bounds: Rect,
    pub enabled: bool,
    pub offscreen: bool,
    pub interactive: bool,
    pub runtime_id: Vec<i32>,
    pub children: Vec<A11yNode>,
}

/// Host OS permission & capability diagnostics for `Desktop status`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PermissionDiagnostics {
    pub os: String,
    pub visual_capture: bool,
    pub input_injection: bool,
    pub accessibility_tree: bool,
    pub notes: Vec<String>,
}

/// Platform-specific desktop & accessibility adapter contract.
/// Implemented uniformly across Windows (Win32 + UIA), macOS (AXUIElement + AppKit + xcap),
/// and Linux (AT-SPI2 over D-Bus + X11/Wayland).
pub(crate) trait PlatformAdapter: Send + Sync {
    fn check_permissions(&self) -> PermissionDiagnostics;
    fn list_windows(
        &self,
        app_filter: Option<&str>,
        title_filter: Option<&str>,
    ) -> Result<Vec<WindowInfo>, String>;
    fn foreground_window(&self) -> Result<Option<WindowInfo>, String>;
    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<WindowInfo>, String>;
    fn focus_window(&self, window_id: &str) -> Result<WindowInfo, String>;
    fn launch_app(&self, app: &str, args: &[String]) -> Result<Option<u32>, String>;
    fn window_action(&self, window_id: &str, action: WindowAction) -> Result<String, String>;
    fn snapshot_window(
        &self,
        window_id: Option<&str>,
        root_runtime_id: Option<&[i32]>,
        max_depth: usize,
        max_nodes: usize,
    ) -> Result<(WindowInfo, A11yNode), String>;
    /// Native semantic invocation (UIA Invoke/Toggle/SelectionItem, AXPress, AT-SPI2 DoAction).
    /// Returns `Ok(true)` if handled natively, or `Ok(false)` to fall back to coordinate click.
    fn invoke_element(&self, window_id: &str, runtime_id: &[i32]) -> Result<bool, String>;
    /// Native semantic text setting (UIA ValuePattern, AXValue, AT-SPI2 EditableText).
    /// Returns `Ok(true)` if handled natively, or `Ok(false)` to fall back to keyboard/clipboard input.
    fn set_element_value(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        text: &str,
    ) -> Result<bool, String>;
    /// Idempotent checkbox/toggle state change. Returns `Ok(true)` if handled natively.
    fn set_element_checked(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        checked: bool,
    ) -> Result<bool, String>;
    /// Idempotent expand/collapse for tree items, disclosures, or combo boxes.
    fn set_element_expanded(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        expanded: bool,
    ) -> Result<bool, String>;
    /// Select a list/tab/combo item directly or by option label.
    fn select_element_option(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        option: Option<&str>,
    ) -> Result<bool, String>;
    /// Scroll an offscreen or clipped accessibility element into view.
    fn scroll_element_into_view(&self, window_id: &str, runtime_id: &[i32])
    -> Result<bool, String>;
    /// Best-effort background click delivered directly to `window_id` at `(screen_x, screen_y)`
    /// without moving the physical cursor or bringing the window to the foreground.
    /// Returns `Ok(true)` if dispatched, or `Ok(false)` if unsupported on the target.
    fn background_click(
        &self,
        window_id: &str,
        screen_x: i32,
        screen_y: i32,
        button: crate::input::MouseButton,
        count: u8,
    ) -> Result<bool, String>;
}

pub(crate) fn current_adapter() -> Box<dyn PlatformAdapter> {
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsAdapter)
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacosAdapter)
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxAdapter)
    }
}
