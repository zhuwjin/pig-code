//! Pure-Rust Chrome DevTools Protocol (CDP) browser automation crate for Pig Code.
//!
//! Launches a locally installed Chromium-family browser (Chrome, Edge, Chromium,
//! Brave) with an isolated `--user-data-dir` profile and ephemeral loopback
//! debugging port, exposing token-efficient `@eN` interactive snapshots,
//! trusted CDP mouse/keyboard actions, PNG screenshots, and SSRF URL policy
//! enforcement with zero Node.js or Playwright dependency.

mod attach;
mod cdp;
mod discovery;
mod policy;
mod process;
mod session;
mod snapshot;

pub use attach::{
    BROWSER_CDP_URL_ENV, BROWSER_HEADED_ENV, env_cdp_url, env_headed_default, resolve_cdp_ws_url,
};
pub use cdp::{ConsoleEntry, NetworkEntry};
pub use discovery::{BROWSER_EXECUTABLE_ENV, find_browser_executable};
pub use policy::{
    is_metadata_host, is_metadata_ip, validate_navigation_url, validate_navigation_url_resolved,
    validate_post_navigation_url,
};
pub use session::{
    BrowserLaunchMode, BrowserProfileConfig, BrowserSession, BrowserSessionDefaults,
    ScreenshotResult, TabInfo,
};
pub use snapshot::{PageSnapshot, SnapshotElement};
