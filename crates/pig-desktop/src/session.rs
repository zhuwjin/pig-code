use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::annotate;
use crate::capture::{self, encode_png};
use crate::clipboard;
use crate::input;
use crate::platform::{self, MonitorInfo, PermissionDiagnostics, WindowAction, WindowInfo};
use crate::policy::{DesktopRuntimeConfig, check_target_allowed};
use crate::snapshot::{ElementInfo, ElementQuery, RefEntry, SnapshotCache, build_snapshot};

pub use crate::capture::{CaptureTarget, CaptureTransform};
pub use crate::input::{MouseButton, ScrollDirection};

/// Global mutex serializing physical desktop actions across all concurrent sessions
/// so two agents cannot fight over the same mouse cursor or keyboard focus.
static GLOBAL_DESKTOP_LOCK: OnceLock<Arc<Mutex<()>>> = OnceLock::new();

fn global_desktop_lock() -> Arc<Mutex<()>> {
    GLOBAL_DESKTOP_LOCK
        .get_or_init(|| Arc::new(Mutex::new(())))
        .clone()
}

/// How `(x, y)` coordinates supplied by the caller are interpreted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordMode {
    /// Coordinates refer to pixels in the most recent `screenshot` image (default).
    #[default]
    Image,
    /// Coordinates refer directly to OS screen coordinates (matching `snapshot` bounds).
    Screen,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DesktopStatus {
    pub enabled: bool,
    pub permissions: PermissionDiagnostics,
    pub monitors: Vec<MonitorInfo>,
    pub foreground_window: Option<WindowInfo>,
    pub active_window_id: Option<String>,
    pub denied_apps: Vec<String>,
    pub allowed_apps: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct LaunchAppArgs {
    pub app: String,
    pub args: Vec<String>,
    pub wait_ms: u64,
}

#[derive(Clone, Debug)]
pub struct SnapshotOptions {
    pub window_id: Option<String>,
    pub root_ref: Option<String>,
    pub interactive_only: bool,
    pub max_depth: usize,
    pub max_nodes: usize,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            window_id: None,
            root_ref: None,
            interactive_only: false,
            max_depth: 10,
            max_nodes: 500,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SnapshotResult {
    pub window: WindowInfo,
    pub text: String,
    pub ref_count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct FindArgs {
    pub window_id: Option<String>,
    pub query: ElementQuery,
    pub refresh: bool,
    pub limit: usize,
}

#[derive(Clone, Debug, Default)]
pub struct WaitForArgs {
    pub window_id: Option<String>,
    pub window_app: Option<String>,
    pub window_title: Option<String>,
    pub query: ElementQuery,
    pub gone: bool,
    pub timeout_ms: u64,
    pub interval_ms: u64,
}

#[derive(Clone, Debug)]
pub struct CaptureResult {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub transform: CaptureTransform,
    pub description: String,
    pub annotated_refs: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ClickArgs {
    pub ref_id: Option<String>,
    pub window_id: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub coord_mode: CoordMode,
    pub button: MouseButton,
    pub count: u8,
    pub background: bool,
}

#[derive(Clone, Debug)]
pub struct DragArgs {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub coord_mode: CoordMode,
    pub button: MouseButton,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub struct TypeArgs {
    pub ref_id: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub coord_mode: CoordMode,
    pub text: String,
    pub clear: bool,
    pub submit: bool,
    pub paste: bool,
}

#[derive(Clone, Debug)]
pub struct ScrollArgs {
    pub ref_id: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub coord_mode: CoordMode,
    pub direction: ScrollDirection,
    pub amount: i32,
}

/// Per-session Desktop / Computer Use controller.
pub struct DesktopSession {
    config: RwLock<DesktopRuntimeConfig>,
    snapshot: RwLock<SnapshotCache>,
    last_transform: RwLock<Option<CaptureTransform>>,
    active_window_id: RwLock<Option<String>>,
    lock: Arc<Mutex<()>>,
}

impl Default for DesktopSession {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopSession {
    pub fn new() -> Self {
        Self {
            config: RwLock::new(DesktopRuntimeConfig::default()),
            snapshot: RwLock::new(SnapshotCache::default()),
            last_transform: RwLock::new(None),
            active_window_id: RwLock::new(None),
            lock: global_desktop_lock(),
        }
    }

    pub fn set_config(&self, config: DesktopRuntimeConfig) {
        if let Ok(mut guard) = self.config.write() {
            *guard = config;
        }
    }

    pub fn config(&self) -> DesktopRuntimeConfig {
        self.config
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn require_enabled(&self) -> Result<DesktopRuntimeConfig, String> {
        let cfg = self.config();
        if !cfg.enabled {
            return Err(
                "Desktop / Computer Use is disabled. Enable it in Settings → Security & Execution → Desktop Control."
                    .to_string(),
            );
        }
        Ok(cfg)
    }

    fn resolve_ref(&self, raw_ref: &str) -> Result<RefEntry, String> {
        self.snapshot
            .read()
            .ok()
            .and_then(|g| g.resolve(raw_ref).cloned())
            .ok_or_else(|| {
                format!(
                    "Unknown element ref `{raw_ref}`. Call `snapshot` or `find` first to obtain current `@dN` refs."
                )
            })
    }

    fn resolve_coords(&self, x: f64, y: f64, mode: CoordMode) -> Result<(i32, i32), String> {
        match mode {
            CoordMode::Screen => Ok((x.round() as i32, y.round() as i32)),
            CoordMode::Image => {
                let transform = self
                    .last_transform
                    .read()
                    .ok()
                    .and_then(|g| *g)
                    .ok_or_else(|| {
                        "No cached screenshot coordinate transform. Call `screenshot` first, or pass `coord_mode: \"screen\"`."
                            .to_string()
                    })?;
                Ok(transform.image_to_screen(x, y))
            }
        }
    }

    pub async fn status(&self) -> Result<DesktopStatus, String> {
        let cfg = self.config();
        let active_window_id = self.active_window_id.read().ok().and_then(|g| g.clone());
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            let permissions = adapter.check_permissions();
            let monitors = capture::list_monitors().unwrap_or_default();
            let foreground_window = adapter.foreground_window().ok().flatten();
            Ok(DesktopStatus {
                enabled: cfg.enabled,
                permissions,
                monitors,
                foreground_window,
                active_window_id,
                denied_apps: cfg.denied_apps,
                allowed_apps: cfg.allowed_apps,
            })
        })
        .await
        .map_err(|e| format!("desktop status task failed: {e}"))?
    }

    pub async fn list_windows(
        &self,
        app_filter: Option<String>,
        title_filter: Option<String>,
    ) -> Result<Vec<WindowInfo>, String> {
        let _cfg = self.require_enabled()?;
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            adapter.list_windows(app_filter.as_deref(), title_filter.as_deref())
        })
        .await
        .map_err(|e| format!("desktop list_windows task failed: {e}"))?
    }

    pub async fn launch_app(&self, args: LaunchAppArgs) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let app_name = args.app.trim().to_string();
        if app_name.is_empty() {
            return Err("`launch_app` requires non-empty `app`.".to_string());
        }
        check_target_allowed(&cfg, "launch_app", Some(&app_name), Some(&app_name), None)?;

        let app_for_spawn = app_name.clone();
        let argv = args.args.clone();
        let spawned_pid = tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            adapter.launch_app(&app_for_spawn, &argv)
        })
        .await
        .map_err(|e| format!("desktop launch_app task failed: {e}"))??;

        let wait_ms = args.wait_ms.min(15_000);
        if wait_ms > 0 {
            let stem = std::path::Path::new(&app_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&app_name)
                .to_ascii_lowercase();
            let deadline = Instant::now() + Duration::from_millis(wait_ms);
            while Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let windows = self.list_windows(None, None).await.unwrap_or_default();
                let found = windows.into_iter().find(|w| {
                    spawned_pid.is_some_and(|p| p != 0 && w.pid == p)
                        || w.app.to_ascii_lowercase().contains(&stem)
                        || w.title.to_ascii_lowercase().contains(&stem)
                });
                if let Some(win) = found {
                    if let Ok(mut active) = self.active_window_id.write() {
                        *active = Some(win.id.clone());
                    }
                    return Ok(format!(
                        "Launched `{app_name}` -> window \"{}\" (id: {}, app: {}, pid: {})",
                        win.title, win.id, win.app, win.pid
                    ));
                }
            }
        }
        Ok(match spawned_pid {
            Some(pid) => format!("Launched `{app_name}` (pid: {pid})"),
            None => format!("Launched `{app_name}`"),
        })
    }

    pub async fn focus_window(&self, window_id: &str) -> Result<WindowInfo, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let window_id = window_id.trim().to_string();
        if window_id.is_empty() {
            return Err("`window_id` is required for focus_window".to_string());
        }
        let focused = tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            let windows = adapter.list_windows(None, None)?;
            if let Some(target) = windows.iter().find(|w| w.id == window_id) {
                check_target_allowed(
                    &cfg,
                    "focus_window",
                    Some(&target.app),
                    Some(&target.title),
                    Some(target.pid),
                )?;
            }
            let info = adapter.focus_window(&window_id)?;
            check_target_allowed(
                &cfg,
                "focus_window",
                Some(&info.app),
                Some(&info.title),
                Some(info.pid),
            )?;
            Ok::<WindowInfo, String>(info)
        })
        .await
        .map_err(|e| format!("desktop focus_window task failed: {e}"))??;

        if let Ok(mut active) = self.active_window_id.write() {
            *active = Some(focused.id.clone());
        }
        Ok(focused)
    }

    pub async fn window_action(
        &self,
        window_id: Option<String>,
        action: WindowAction,
    ) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let resolved_id = window_id
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.active_window_id.read().ok().and_then(|g| g.clone()));

        let res = tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            let wid = match resolved_id {
                Some(id) => id,
                None => adapter
                    .foreground_window()?
                    .map(|w| w.id)
                    .ok_or_else(|| "No target window_id or active foreground window".to_string())?,
            };
            verify_window_and_point(adapter.as_ref(), &cfg, "window_action", Some(&wid), None)?;
            adapter.window_action(&wid, action)
        })
        .await
        .map_err(|e| format!("desktop window_action task failed: {e}"))??;

        if matches!(action, WindowAction::Close) {
            if let Ok(mut active) = self.active_window_id.write() {
                *active = None;
            }
        }
        Ok(res)
    }

    pub async fn snapshot(&self, opts: SnapshotOptions) -> Result<SnapshotResult, String> {
        let cfg = self.require_enabled()?;
        let (effective_window_id, root_runtime_id) = if let Some(ref raw_ref) = opts.root_ref {
            let entry = self.resolve_ref(raw_ref)?;
            (Some(entry.window_id), Some(entry.runtime_id))
        } else {
            (
                opts.window_id
                    .clone()
                    .or_else(|| self.active_window_id.read().ok().and_then(|g| g.clone())),
                None,
            )
        };
        let interactive_only = opts.interactive_only;
        let max_depth = opts.max_depth.clamp(1, 24);
        let max_nodes = opts.max_nodes.clamp(50, 2000);

        let (window, text, cache) = tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            let target_win = if let Some(ref wid) = effective_window_id {
                adapter
                    .list_windows(None, None)?
                    .into_iter()
                    .find(|w| w.id == *wid)
            } else {
                adapter.foreground_window()?
            };
            if let Some(ref win) = target_win {
                check_target_allowed(
                    &cfg,
                    "snapshot",
                    Some(&win.app),
                    Some(&win.title),
                    Some(win.pid),
                )?;
            }
            let (win, tree) = adapter.snapshot_window(
                effective_window_id.as_deref(),
                root_runtime_id.as_deref(),
                max_depth,
                max_nodes,
            )?;
            check_target_allowed(
                &cfg,
                "snapshot",
                Some(&win.app),
                Some(&win.title),
                Some(win.pid),
            )?;
            let (text, cache) = build_snapshot(&win, &tree, interactive_only);
            Ok::<(WindowInfo, String, SnapshotCache), String>((win, text, cache))
        })
        .await
        .map_err(|e| format!("desktop snapshot task failed: {e}"))??;

        let ref_count = cache.ordered.len();
        if let Ok(mut guard) = self.snapshot.write() {
            *guard = cache;
        }
        if let Ok(mut active) = self.active_window_id.write() {
            *active = Some(window.id.clone());
        }
        Ok(SnapshotResult {
            window,
            text,
            ref_count,
        })
    }

    pub async fn find(&self, args: FindArgs) -> Result<Vec<ElementInfo>, String> {
        let _cfg = self.require_enabled()?;
        let need_refresh = args.refresh
            || args.window_id.is_some()
            || self
                .snapshot
                .read()
                .map(|g| g.ordered.is_empty())
                .unwrap_or(true);
        if need_refresh {
            let _ = self
                .snapshot(SnapshotOptions {
                    window_id: args.window_id,
                    root_ref: None,
                    interactive_only: args.query.interactive_only,
                    max_depth: 12,
                    max_nodes: 800,
                })
                .await?;
        }
        let limit = if args.limit == 0 { 20 } else { args.limit.min(100) };
        let matches = self
            .snapshot
            .read()
            .map(|g| g.find_matching(&args.query, limit))
            .unwrap_or_default();
        Ok(matches)
    }

    pub async fn get_element(&self, ref_id: &str) -> Result<ElementInfo, String> {
        let _cfg = self.require_enabled()?;
        let entry = self.resolve_ref(ref_id)?;
        Ok(entry.to_info())
    }

    pub async fn screenshot(
        &self,
        target: CaptureTarget,
        annotate_som: bool,
    ) -> Result<CaptureResult, String> {
        let cfg = self.require_enabled()?;
        let max_edge = cfg.max_screenshot_edge.clamp(256, 4096);
        let cached_refs = if annotate_som {
            self.snapshot
                .read()
                .ok()
                .map(|g| g.ordered.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let result = tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            let resolved_window = match &target {
                CaptureTarget::Window(wid) => {
                    let win = adapter
                        .list_windows(None, None)?
                        .into_iter()
                        .find(|w| w.id == *wid);
                    if let Some(ref w) = win {
                        check_target_allowed(
                            &cfg,
                            "screenshot",
                            Some(&w.app),
                            Some(&w.title),
                            Some(w.pid),
                        )?;
                    }
                    win
                }
                _ => {
                    if let Ok(Some(fg)) = adapter.foreground_window() {
                        check_target_allowed(
                            &cfg,
                            "screenshot",
                            Some(&fg.app),
                            Some(&fg.title),
                            Some(fg.pid),
                        )?;
                    }
                    None
                }
            };

            let mut raw = capture::capture_image(&target, resolved_window.as_ref(), max_edge)?;
            let annotated_refs = if annotate_som && !cached_refs.is_empty() {
                annotate::overlay_set_of_mark(&mut raw.image, &cached_refs, &raw.transform)
            } else {
                0
            };
            let width = raw.image.width();
            let height = raw.image.height();
            let png_bytes = encode_png(&raw.image)?;
            Ok::<CaptureResult, String>(CaptureResult {
                png_bytes,
                width,
                height,
                transform: raw.transform,
                description: raw.description,
                annotated_refs,
            })
        })
        .await
        .map_err(|e| format!("desktop screenshot task failed: {e}"))??;

        if let Ok(mut guard) = self.last_transform.write() {
            *guard = Some(result.transform);
        }
        Ok(result)
    }

    pub async fn click(&self, args: ClickArgs) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let count = args.count.max(1);
        let button = args.button;
        let background = args.background;

        if let Some(ref raw_ref) = args.ref_id {
            let entry = self.resolve_ref(raw_ref)?;
            return tokio::task::spawn_blocking(move || {
                let adapter = platform::current_adapter();
                let (cx, cy) = entry.bounds.center();
                // Validate the target window itself first — do NOT check screen occlusion
                // before attempting native semantic invocation so UIA/AX/AT-SPI2 actions can
                // run silently in the background even if Pig Code is in front!
                verify_window_and_point(
                    adapter.as_ref(),
                    &cfg,
                    "click",
                    Some(&entry.window_id),
                    None,
                )?;
                if button == MouseButton::Left
                    && count == 1
                    && !entry.runtime_id.is_empty()
                    && adapter
                        .invoke_element(&entry.window_id, &entry.runtime_id)
                        .unwrap_or(false)
                {
                    return Ok(format!(
                        "Invoked {} \"{}\" ({}) via background accessibility action",
                        entry.role, entry.name, entry.ref_id
                    ));
                }
                if background {
                    if adapter.background_click(&entry.window_id, cx, cy, button, count)? {
                        return Ok(format!(
                            "Sent background {:?} click x{count} to {} \"{}\" ({}) at ({cx}, {cy}) without raising window",
                            button, entry.role, entry.name, entry.ref_id
                        ));
                    }
                    return Err(format!(
                        "Background click is not supported on {} \"{}\" ({}); retry without `background: true` to focus and click.",
                        entry.role, entry.name, entry.ref_id
                    ));
                }
                let _ = adapter.focus_window(&entry.window_id);
                std::thread::sleep(Duration::from_millis(60));
                verify_window_and_point(
                    adapter.as_ref(),
                    &cfg,
                    "click",
                    Some(&entry.window_id),
                    Some((cx, cy)),
                )?;
                input::click_at(cx, cy, button, count)?;
                Ok(format!(
                    "Clicked {} \"{}\" ({}) at screen ({cx}, {cy})",
                    entry.role, entry.name, entry.ref_id
                ))
            })
            .await
            .map_err(|e| format!("desktop click task failed: {e}"))?;
        }

        let (x, y) = match (args.x, args.y) {
            (Some(x), Some(y)) => self.resolve_coords(x, y, args.coord_mode)?,
            _ => {
                return Err("`click` requires either `ref` (e.g. `@d3`) or numeric `x` and `y`."
                    .to_string());
            }
        };
        let target_wid = args
            .window_id
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.active_window_id.read().ok().and_then(|g| g.clone()));

        if background {
            let wid = target_wid.ok_or_else(|| {
                "`click` with `background: true` requires `ref`, `window_id`, or an active session window."
                    .to_string()
            })?;
            return tokio::task::spawn_blocking(move || {
                let adapter = platform::current_adapter();
                verify_window_and_point(adapter.as_ref(), &cfg, "click", Some(&wid), None)?;
                if adapter.background_click(&wid, x, y, button, count)? {
                    return Ok(format!(
                        "Sent background {:?} click x{count} to window {wid} at screen ({x}, {y}) without raising window",
                        button
                    ));
                }
                Err(format!(
                    "Background click at ({x}, {y}) on window {wid} was not supported; retry without `background: true`."
                ))
            })
            .await
            .map_err(|e| format!("desktop background click task failed: {e}"))?;
        }

        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            if let Some(ref wid) = target_wid {
                verify_window_and_point(adapter.as_ref(), &cfg, "click", Some(wid), None)?;
                let is_fg = adapter
                    .foreground_window()
                    .ok()
                    .flatten()
                    .is_some_and(|w| w.id == *wid);
                if !is_fg {
                    let _ = adapter.focus_window(wid);
                    std::thread::sleep(Duration::from_millis(60));
                }
            }
            verify_window_and_point(adapter.as_ref(), &cfg, "click", target_wid.as_deref(), Some((x, y)))?;
            input::click_at(x, y, button, count)?;
            Ok(format!("Clicked {:?} x{count} at screen ({x}, {y})", button))
        })
        .await
        .map_err(|e| format!("desktop click task failed: {e}"))?
    }

    pub async fn set_checked(&self, ref_id: &str, checked: bool) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let entry = self.resolve_ref(ref_id)?;
        let action_name = if checked { "check" } else { "uncheck" };
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            let (cx, cy) = entry.bounds.center();
            verify_window_and_point(
                adapter.as_ref(),
                &cfg,
                action_name,
                Some(&entry.window_id),
                None,
            )?;
            if !entry.runtime_id.is_empty()
                && adapter
                    .set_element_checked(&entry.window_id, &entry.runtime_id, checked)
                    .unwrap_or(false)
            {
                return Ok(format!(
                    "Set {} \"{}\" ({}) to {}",
                    entry.role,
                    entry.name,
                    entry.ref_id,
                    if checked { "checked" } else { "unchecked" }
                ));
            }
            // Fallback: compare cached toggle_state and click only if needed.
            let already = match entry.toggle_state.as_deref() {
                Some("checked") => checked,
                Some("unchecked") => !checked,
                _ => false,
            };
            if !already {
                let _ = adapter.focus_window(&entry.window_id);
                std::thread::sleep(Duration::from_millis(60));
                verify_window_and_point(
                    adapter.as_ref(),
                    &cfg,
                    action_name,
                    Some(&entry.window_id),
                    Some((cx, cy)),
                )?;
                input::click_at(cx, cy, MouseButton::Left, 1)?;
            }
            Ok(format!(
                "Set {} \"{}\" ({}) to {}",
                entry.role,
                entry.name,
                entry.ref_id,
                if checked { "checked" } else { "unchecked" }
            ))
        })
        .await
        .map_err(|e| format!("desktop {action_name} task failed: {e}"))?
    }

    pub async fn set_expanded(&self, ref_id: &str, expanded: bool) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let entry = self.resolve_ref(ref_id)?;
        let action_name = if expanded { "expand" } else { "collapse" };
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            let (cx, cy) = entry.bounds.center();
            verify_window_and_point(
                adapter.as_ref(),
                &cfg,
                action_name,
                Some(&entry.window_id),
                None,
            )?;
            if !entry.runtime_id.is_empty()
                && adapter
                    .set_element_expanded(&entry.window_id, &entry.runtime_id, expanded)
                    .unwrap_or(false)
            {
                return Ok(format!(
                    "{} {} \"{}\" ({})",
                    if expanded { "Expanded" } else { "Collapsed" },
                    entry.role,
                    entry.name,
                    entry.ref_id
                ));
            }
            if entry.expanded != Some(expanded) {
                let _ = adapter.focus_window(&entry.window_id);
                std::thread::sleep(Duration::from_millis(60));
                verify_window_and_point(
                    adapter.as_ref(),
                    &cfg,
                    action_name,
                    Some(&entry.window_id),
                    Some((cx, cy)),
                )?;
                input::click_at(cx, cy, MouseButton::Left, 1)?;
            }
            Ok(format!(
                "{} {} \"{}\" ({})",
                if expanded { "Expanded" } else { "Collapsed" },
                entry.role,
                entry.name,
                entry.ref_id
            ))
        })
        .await
        .map_err(|e| format!("desktop {action_name} task failed: {e}"))?
    }

    pub async fn select_option(
        &self,
        ref_id: &str,
        option: Option<String>,
    ) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let entry = self.resolve_ref(ref_id)?;
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            let (cx, cy) = entry.bounds.center();
            verify_window_and_point(
                adapter.as_ref(),
                &cfg,
                "select",
                Some(&entry.window_id),
                None,
            )?;
            if !entry.runtime_id.is_empty()
                && adapter
                    .select_element_option(&entry.window_id, &entry.runtime_id, option.as_deref())
                    .unwrap_or(false)
            {
                return Ok(match option {
                    Some(opt) => format!(
                        "Selected \"{opt}\" in {} \"{}\" ({})",
                        entry.role, entry.name, entry.ref_id
                    ),
                    None => format!(
                        "Selected {} \"{}\" ({})",
                        entry.role, entry.name, entry.ref_id
                    ),
                });
            }
            if option.is_none() {
                let _ = adapter.focus_window(&entry.window_id);
                std::thread::sleep(Duration::from_millis(60));
                verify_window_and_point(
                    adapter.as_ref(),
                    &cfg,
                    "select",
                    Some(&entry.window_id),
                    Some((cx, cy)),
                )?;
                input::click_at(cx, cy, MouseButton::Left, 1)?;
                return Ok(format!(
                    "Selected {} \"{}\" ({}) via click",
                    entry.role, entry.name, entry.ref_id
                ));
            }
            Err(format!(
                "Could not find option \"{}\" in {} \"{}\" ({}); try `expand` then `snapshot` to inspect available items.",
                option.unwrap_or_default(),
                entry.role,
                entry.name,
                entry.ref_id
            ))
        })
        .await
        .map_err(|e| format!("desktop select task failed: {e}"))?
    }

    pub async fn scroll_to(&self, ref_id: &str) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let entry = self.resolve_ref(ref_id)?;
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            verify_window_and_point(
                adapter.as_ref(),
                &cfg,
                "scroll_to",
                Some(&entry.window_id),
                None,
            )?;
            if !entry.runtime_id.is_empty()
                && adapter
                    .scroll_element_into_view(&entry.window_id, &entry.runtime_id)
                    .unwrap_or(false)
            {
                return Ok(format!(
                    "Scrolled {} \"{}\" ({}) into view",
                    entry.role, entry.name, entry.ref_id
                ));
            }
            Err(format!(
                "Element {} \"{}\" ({}) does not support native scroll_into_view; use `scroll` instead.",
                entry.role, entry.name, entry.ref_id
            ))
        })
        .await
        .map_err(|e| format!("desktop scroll_to task failed: {e}"))?
    }

    pub async fn hover(&self, x: f64, y: f64, coord_mode: CoordMode) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let (sx, sy) = self.resolve_coords(x, y, coord_mode)?;
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            verify_window_and_point(adapter.as_ref(), &cfg, "hover", None, Some((sx, sy)))?;
            input::hover_at(sx, sy)?;
            Ok(format!("Moved cursor to screen ({sx}, {sy})"))
        })
        .await
        .map_err(|e| format!("desktop hover task failed: {e}"))?
    }

    pub async fn drag(&self, args: DragArgs) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let (sx1, sy1) = self.resolve_coords(args.x1, args.y1, args.coord_mode)?;
        let (sx2, sy2) = self.resolve_coords(args.x2, args.y2, args.coord_mode)?;
        let button = args.button;
        let duration_ms = if args.duration_ms == 0 {
            300
        } else {
            args.duration_ms
        };
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            verify_window_and_point(adapter.as_ref(), &cfg, "drag", None, Some((sx1, sy1)))?;
            verify_window_and_point(adapter.as_ref(), &cfg, "drag", None, Some((sx2, sy2)))?;
            input::drag_between(sx1, sy1, sx2, sy2, button, duration_ms)?;
            Ok(format!(
                "Dragged {:?} from ({sx1}, {sy1}) to ({sx2}, {sy2})",
                button
            ))
        })
        .await
        .map_err(|e| format!("desktop drag task failed: {e}"))?
    }

    pub async fn type_text(&self, args: TypeArgs) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;

        let resolved_ref = if let Some(ref raw_ref) = args.ref_id {
            Some(self.resolve_ref(raw_ref)?)
        } else {
            None
        };

        let resolved_point = match (args.x, args.y) {
            (Some(x), Some(y)) => Some(self.resolve_coords(x, y, args.coord_mode)?),
            _ => None,
        };

        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();

            if let Some(entry) = resolved_ref {
                let (cx, cy) = entry.bounds.center();
                verify_window_and_point(
                    adapter.as_ref(),
                    &cfg,
                    "type",
                    Some(&entry.window_id),
                    None,
                )?;
                if !args.submit
                    && !args.paste
                    && !entry.runtime_id.is_empty()
                    && (args.clear || entry.role == "edit" || entry.role == "text_field")
                    && adapter
                        .set_element_value(&entry.window_id, &entry.runtime_id, &args.text)
                        .unwrap_or(false)
                {
                    return Ok(format!(
                        "Set value on {} \"{}\" ({}) ({} chars)",
                        entry.role,
                        entry.name,
                        entry.ref_id,
                        args.text.chars().count()
                    ));
                }
                let _ = adapter.focus_window(&entry.window_id);
                std::thread::sleep(Duration::from_millis(60));
                verify_window_and_point(
                    adapter.as_ref(),
                    &cfg,
                    "type",
                    Some(&entry.window_id),
                    Some((cx, cy)),
                )?;
                input::click_at(cx, cy, MouseButton::Left, 1)?;
                std::thread::sleep(Duration::from_millis(40));
            } else if let Some((px, py)) = resolved_point {
                verify_window_and_point(adapter.as_ref(), &cfg, "type", None, Some((px, py)))?;
                input::click_at(px, py, MouseButton::Left, 1)?;
                std::thread::sleep(Duration::from_millis(40));
            } else {
                verify_foreground(adapter.as_ref(), &cfg, "type")?;
            }

            if args.clear {
                #[cfg(target_os = "macos")]
                let select_all = ["Meta+a".to_string(), "Backspace".to_string()];
                #[cfg(not(target_os = "macos"))]
                let select_all = ["Ctrl+a".to_string(), "Backspace".to_string()];
                input::press_keys(&select_all)?;
                std::thread::sleep(Duration::from_millis(30));
            }

            input::type_text(&args.text, args.paste)?;

            if args.submit {
                std::thread::sleep(Duration::from_millis(30));
                input::press_keys(&["Enter".to_string()])?;
            }

            Ok(format!(
                "Typed {} chars{}",
                args.text.chars().count(),
                if args.submit { " and pressed Enter" } else { "" }
            ))
        })
        .await
        .map_err(|e| format!("desktop type task failed: {e}"))?
    }

    pub async fn press_keys(&self, keys: Vec<String>) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        if keys.is_empty() {
            return Err("`press` requires `key` or non-empty `keys`.".to_string());
        }
        let summary = keys.join(", ");
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            verify_foreground(adapter.as_ref(), &cfg, "press")?;
            input::press_keys(&keys)?;
            Ok(format!("Pressed keys: {summary}"))
        })
        .await
        .map_err(|e| format!("desktop press task failed: {e}"))?
    }

    pub async fn scroll(&self, args: ScrollArgs) -> Result<String, String> {
        let cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;

        let target_point = if let Some(ref raw_ref) = args.ref_id {
            let entry = self.resolve_ref(raw_ref)?;
            Some(entry.bounds.center())
        } else if let (Some(x), Some(y)) = (args.x, args.y) {
            Some(self.resolve_coords(x, y, args.coord_mode)?)
        } else {
            None
        };

        let direction = args.direction;
        let amount = if args.amount == 0 { 3 } else { args.amount };
        tokio::task::spawn_blocking(move || {
            let adapter = platform::current_adapter();
            if let Some((px, py)) = target_point {
                verify_window_and_point(adapter.as_ref(), &cfg, "scroll", None, Some((px, py)))?;
            } else {
                verify_foreground(adapter.as_ref(), &cfg, "scroll")?;
            }
            input::scroll_at(target_point, direction, amount)?;
            Ok(format!("Scrolled {:?} by {amount}", direction))
        })
        .await
        .map_err(|e| format!("desktop scroll task failed: {e}"))?
    }

    pub async fn clipboard_read(&self) -> Result<String, String> {
        let _cfg = self.require_enabled()?;
        tokio::task::spawn_blocking(clipboard::read_text)
            .await
            .map_err(|e| format!("desktop clipboard_read task failed: {e}"))?
    }

    pub async fn clipboard_write(&self, text: String) -> Result<String, String> {
        let _cfg = self.require_enabled()?;
        let _guard = self.lock.lock().await;
        let len = text.chars().count();
        tokio::task::spawn_blocking(move || clipboard::write_text(&text))
            .await
            .map_err(|e| format!("desktop clipboard_write task failed: {e}"))??;
        Ok(format!("Wrote {len} chars to clipboard"))
    }

    pub async fn wait(&self, ms: u64) -> Result<String, String> {
        let _cfg = self.require_enabled()?;
        let clamped = ms.clamp(50, 30_000);
        tokio::time::sleep(Duration::from_millis(clamped)).await;
        Ok(format!("Waited {clamped} ms"))
    }

    pub async fn wait_for(&self, args: WaitForArgs) -> Result<String, String> {
        let _cfg = self.require_enabled()?;
        let timeout_ms = if args.timeout_ms == 0 {
            5_000
        } else {
            args.timeout_ms.clamp(200, 30_000)
        };
        let interval_ms = if args.interval_ms == 0 {
            250
        } else {
            args.interval_ms.clamp(100, 2_000)
        };

        let waiting_window = args.window_app.as_deref().is_some_and(|s| !s.trim().is_empty())
            || args.window_title.as_deref().is_some_and(|s| !s.trim().is_empty());
        let waiting_element = args.query.role.as_deref().is_some_and(|s| !s.trim().is_empty())
            || args.query.name.as_deref().is_some_and(|s| !s.trim().is_empty())
            || args.query.value.as_deref().is_some_and(|s| !s.trim().is_empty())
            || args
                .query
                .automation_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());

        if !waiting_window && !waiting_element {
            return Err(
                "`wait_for` requires a window condition (`app`/`title`) or element condition (`role`/`name`/`text`/`value`/`automation_id`)."
                    .to_string(),
            );
        }

        let start = Instant::now();
        let deadline = start + Duration::from_millis(timeout_ms);

        loop {
            if waiting_window && !waiting_element {
                let wins = self
                    .list_windows(args.window_app.clone(), args.window_title.clone())
                    .await
                    .unwrap_or_default();
                if args.gone {
                    if wins.is_empty() {
                        return Ok(format!(
                            "Condition met after {} ms: matching window is gone.",
                            start.elapsed().as_millis()
                        ));
                    }
                } else if let Some(win) = wins.into_iter().next() {
                    if let Ok(mut active) = self.active_window_id.write() {
                        *active = Some(win.id.clone());
                    }
                    return Ok(format!(
                        "Condition met after {} ms: window \"{}\" (id: {}, app: {}, pid: {}) appeared.",
                        start.elapsed().as_millis(),
                        win.title,
                        win.id,
                        win.app,
                        win.pid
                    ));
                }
            } else {
                let target_wid = if waiting_window {
                    self.list_windows(args.window_app.clone(), args.window_title.clone())
                        .await
                        .ok()
                        .and_then(|v| v.into_iter().next())
                        .map(|w| w.id)
                } else {
                    args.window_id.clone()
                };
                if !waiting_window || target_wid.is_some() {
                    if let Ok(matches) = self
                        .find(FindArgs {
                            window_id: target_wid,
                            query: args.query.clone(),
                            refresh: true,
                            limit: 5,
                        })
                        .await
                    {
                        if args.gone {
                            if matches.is_empty() {
                                return Ok(format!(
                                    "Condition met after {} ms: matching element is gone.",
                                    start.elapsed().as_millis()
                                ));
                            }
                        } else if !matches.is_empty() {
                            let summary: Vec<String> = matches
                                .iter()
                                .map(|m| format!("{} {} \"{}\"", m.ref_id, m.role, m.name))
                                .collect();
                            return Ok(format!(
                                "Condition met after {} ms: found {}",
                                start.elapsed().as_millis(),
                                summary.join(", ")
                            ));
                        }
                    }
                } else if args.gone {
                    return Ok(format!(
                        "Condition met after {} ms: target window is gone.",
                        start.elapsed().as_millis()
                    ));
                }
            }

            if Instant::now() >= deadline {
                return Err(format!("wait_for timed out after {timeout_ms} ms"));
            }
            tokio::time::sleep(Duration::from_millis(interval_ms)).await;
        }
    }
}

fn verify_foreground(
    adapter: &dyn platform::PlatformAdapter,
    cfg: &DesktopRuntimeConfig,
    action: &str,
) -> Result<(), String> {
    if let Ok(Some(fg)) = adapter.foreground_window() {
        check_target_allowed(cfg, action, Some(&fg.app), Some(&fg.title), Some(fg.pid))?;
    }
    Ok(())
}

fn verify_window_and_point(
    adapter: &dyn platform::PlatformAdapter,
    cfg: &DesktopRuntimeConfig,
    action: &str,
    window_id: Option<&str>,
    point: Option<(i32, i32)>,
) -> Result<(), String> {
    if let Some(wid) = window_id {
        if let Ok(windows) = adapter.list_windows(None, None) {
            if let Some(win) = windows.iter().find(|w| w.id == wid) {
                check_target_allowed(
                    cfg,
                    action,
                    Some(&win.app),
                    Some(&win.title),
                    Some(win.pid),
                )?;
            }
        }
    }
    if let Some((x, y)) = point {
        if let Ok(Some(win)) = adapter.window_at_point(x, y) {
            check_target_allowed(
                cfg,
                action,
                Some(&win.app),
                Some(&win.title),
                Some(win.pid),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disabled_session_rejects_actions() {
        let session = DesktopSession::new();
        let err = session.list_windows(None, None).await.unwrap_err();
        assert!(err.contains("disabled"));
    }

    #[tokio::test]
    async fn status_works_even_when_disabled() {
        let session = DesktopSession::new();
        let status = session.status().await.unwrap();
        assert!(!status.enabled);
        assert!(!status.permissions.os.is_empty());
    }
}
