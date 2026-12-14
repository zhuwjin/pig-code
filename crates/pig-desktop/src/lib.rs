//! Cross-platform built-in Computer Use engine for Pig Code.
//!
//! Provides identical high-level desktop automation across Windows, macOS, and Linux:
//! 1. **Semantic accessibility tree** (Windows UIA, macOS AXUIElement, Linux AT-SPI2)
//!    producing compact snapshots with stable short refs (`@d1`, `@d2`, ...), targeted
//!    `find` / `get_element` / `wait_for`, and native semantic actions (`invoke`, `select`,
//!    `check`/`uncheck`, `expand`/`collapse`, `scroll_to`, `set_value`).
//! 2. **Visual capture + synthetic input** with automatic DPI/resize coordinate mapping
//!    and optional Set-of-Mark (SoM) overlays for custom-drawn UIs and canvases.

mod annotate;
mod capture;
mod clipboard;
mod input;
pub mod platform;
pub mod policy;
mod session;
mod snapshot;

pub use platform::{
    A11yNode, MonitorInfo, PermissionDiagnostics, Rect, WindowAction, WindowInfo,
};
pub use policy::{
    DEFAULT_DENIED_APPS, DesktopRuntimeConfig, is_mutation_action, register_protected_pid,
};
pub use session::{
    CaptureResult, CaptureTarget, CaptureTransform, ClickArgs, CoordMode, DesktopSession,
    DesktopStatus, DragArgs, FindArgs, LaunchAppArgs, MouseButton, ScrollArgs, ScrollDirection,
    SnapshotOptions, SnapshotResult, TypeArgs, WaitForArgs,
};
pub use snapshot::{ElementInfo, ElementQuery};
