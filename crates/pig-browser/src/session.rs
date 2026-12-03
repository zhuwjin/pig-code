use std::path::PathBuf;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::attach::{env_cdp_url, env_headed_default, resolve_cdp_ws_url};
use crate::cdp::CdpClient;
use crate::discovery::find_browser_executable;
use crate::policy::{validate_navigation_url_resolved, validate_post_navigation_url};
use crate::process::{BrowserProcess, LaunchOptions};
use crate::snapshot::{PageSnapshot, SNAPSHOT_SCRIPT, locate_target_script};

const DEFAULT_VIEWPORT_WIDTH: u32 = 1280;
const DEFAULT_VIEWPORT_HEIGHT: u32 = 800;
const NAVIGATE_LOAD_TIMEOUT: Duration = Duration::from_secs(20);
const SETTLE_AFTER_ACTION_MS: u64 = 250;
const MAX_EVAL_OUTPUT_CHARS: usize = 16_000;

#[derive(Clone, Debug)]
pub struct BrowserProfileConfig {
    pub profile_dir: PathBuf,
    pub persistent: bool,
    pub headless: bool,
}

#[derive(Clone, Debug)]
pub struct ScreenshotResult {
    pub png_bytes: Vec<u8>,
    pub url: String,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct TabInfo {
    pub index: usize,
    pub target_id: String,
    pub title: String,
    pub url: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ConnectionKind {
    Managed { headless: bool },
    Attached { cdp_url: String },
}

struct LiveBrowser {
    process: Option<BrowserProcess>,
    kind: ConnectionKind,
    cdp: CdpClient,
    active_target_id: String,
    active_session_id: String,
}

impl LiveBrowser {
    fn override_viewport(&self) -> bool {
        matches!(self.kind, ConnectionKind::Managed { headless: true })
    }

    async fn launch(profile: Option<BrowserProfileConfig>, headed_override: Option<bool>) -> Result<Self, String> {
        let executable = find_browser_executable()?;
        let (profile_dir, cleanup_profile, default_headless) = match profile {
            Some(cfg) => (cfg.profile_dir, !cfg.persistent, cfg.headless),
            None => (ephemeral_profile_dir(), true, !env_headed_default()),
        };
        let headless = match headed_override {
            Some(headed) => !headed,
            None => default_headless && !env_headed_default(),
        };
        let process = BrowserProcess::launch(
            LaunchOptions {
                executable,
                profile_dir,
                headless,
                viewport_width: DEFAULT_VIEWPORT_WIDTH,
                viewport_height: DEFAULT_VIEWPORT_HEIGHT,
            },
            cleanup_profile,
        )
        .await?;

        let cdp = CdpClient::connect(process.ws_url()).await?;
        let kind = ConnectionKind::Managed { headless };
        Self::finish_attach(Some(process), kind, cdp).await
    }

    async fn attach_external(cdp_url: &str) -> Result<Self, String> {
        let ws_url = resolve_cdp_ws_url(cdp_url).await?;
        let cdp = CdpClient::connect(&ws_url).await?;
        let kind = ConnectionKind::Attached {
            cdp_url: cdp_url.trim().to_string(),
        };
        Self::finish_attach(None, kind, cdp).await
    }

    async fn finish_attach(
        process: Option<BrowserProcess>,
        kind: ConnectionKind,
        cdp: CdpClient,
    ) -> Result<Self, String> {
        let override_viewport = matches!(kind, ConnectionKind::Managed { headless: true });
        let targets = cdp.send("Target.getTargets", json!({}), None).await?;
        let target_id = targets
            .get("targetInfos")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|t| t.get("type").and_then(Value::as_str) == Some("page"))
                    .and_then(|t| t.get("targetId").and_then(Value::as_str))
                    .map(str::to_string)
            });
        let target_id = match target_id {
            Some(id) => id,
            None => {
                let created = cdp
                    .send("Target.createTarget", json!({ "url": "about:blank" }), None)
                    .await?;
                created
                    .get("targetId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Browser failed to create an initial page target".to_string())?
                    .to_string()
            }
        };

        let session_id = attach_page_target(&cdp, &target_id, override_viewport).await?;
        Ok(Self {
            process,
            kind,
            cdp,
            active_target_id: target_id,
            active_session_id: session_id,
        })
    }

    async fn ensure_active_page(&mut self) -> Result<(), String> {
        let targets = self.cdp.send("Target.getTargets", json!({}), None).await?;
        let exists = targets
            .get("targetInfos")
            .and_then(Value::as_array)
            .is_some_and(|list| {
                list.iter().any(|t| {
                    t.get("type").and_then(Value::as_str) == Some("page")
                        && t.get("targetId").and_then(Value::as_str)
                            == Some(self.active_target_id.as_str())
                })
            });
        if exists {
            return Ok(());
        }
        let fallback = targets
            .get("targetInfos")
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|t| t.get("type").and_then(Value::as_str) == Some("page"))
                    .and_then(|t| t.get("targetId").and_then(Value::as_str))
                    .map(str::to_string)
            });
        let next_id = match fallback {
            Some(id) => id,
            None => {
                let created = self
                    .cdp
                    .send("Target.createTarget", json!({ "url": "about:blank" }), None)
                    .await?;
                created
                    .get("targetId")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Failed to create fallback page target".to_string())?
                    .to_string()
            }
        };
        let next_session = attach_page_target(&self.cdp, &next_id, self.override_viewport()).await?;
        self.active_target_id = next_id;
        self.active_session_id = next_session;
        Ok(())
    }

    async fn eval_value(&self, expression: &str) -> Result<Value, String> {
        let result = self
            .cdp
            .send(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
                Some(&self.active_session_id),
            )
            .await?;

        if let Some(exception) = result.get("exceptionDetails") {
            let text = exception
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exception.get("text").and_then(Value::as_str))
                .unwrap_or("JavaScript evaluation failed");
            return Err(format!("Page script error: {text}"));
        }

        Ok(result
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn snapshot(&self) -> Result<PageSnapshot, String> {
        let value = self.eval_value(SNAPSHOT_SCRIPT).await?;
        serde_json::from_value(value)
            .map_err(|error| format!("Failed to parse page snapshot: {error}"))
    }

    async fn current_url_and_title(&self) -> (String, String) {
        let value = self
            .eval_value("({ url: window.location.href || '', title: document.title || '' })")
            .await
            .unwrap_or(Value::Null);
        let url = value
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let title = value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        (url, title)
    }

    async fn enforce_post_navigation_policy(&self) -> Result<(), String> {
        let (final_url, _) = self.current_url_and_title().await;
        if let Err(reason) = validate_post_navigation_url(&final_url) {
            let _ = self
                .cdp
                .send(
                    "Page.navigate",
                    json!({ "url": "about:blank" }),
                    Some(&self.active_session_id),
                )
                .await;
            return Err(format!("Blocked after redirect to `{final_url}`: {reason}"));
        }
        Ok(())
    }

    async fn list_tabs(&self) -> Result<Vec<TabInfo>, String> {
        let targets = self.cdp.send("Target.getTargets", json!({}), None).await?;
        let mut tabs = Vec::new();
        if let Some(list) = targets.get("targetInfos").and_then(Value::as_array) {
            for info in list {
                if info.get("type").and_then(Value::as_str) != Some("page") {
                    continue;
                }
                let target_id = info
                    .get("targetId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let title = info
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let url = info
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                tabs.push(TabInfo {
                    index: tabs.len(),
                    active: target_id == self.active_target_id,
                    target_id,
                    title,
                    url,
                });
            }
        }
        Ok(tabs)
    }
}

async fn attach_page_target(
    cdp: &CdpClient,
    target_id: &str,
    override_viewport: bool,
) -> Result<String, String> {
    let attached = cdp
        .send(
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
            None,
        )
        .await?;
    let session_id = attached
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "CDP Target.attachToTarget did not return a sessionId".to_string())?
        .to_string();

    let _ = cdp.send("Page.enable", json!({}), Some(&session_id)).await;
    let _ = cdp
        .send("Runtime.enable", json!({}), Some(&session_id))
        .await;
    if override_viewport {
        let _ = cdp
            .send(
                "Emulation.setDeviceMetricsOverride",
                json!({
                    "width": DEFAULT_VIEWPORT_WIDTH,
                    "height": DEFAULT_VIEWPORT_HEIGHT,
                    "deviceScaleFactor": 1,
                    "mobile": false,
                }),
                Some(&session_id),
            )
            .await;
    }
    Ok(session_id)
}

/// Lazily initialized, session-scoped CDP browser controller.
///
/// Cheap to construct on every session (`BrowserSession::new()` spawns nothing).
/// Launches Chrome/Edge on the first `Browser` tool invocation and terminates
/// the browser process cleanly when `close()` is called or the session drops.
pub struct BrowserSession {
    profile: StdMutex<Option<BrowserProfileConfig>>,
    live: Mutex<Option<LiveBrowser>>,
}

impl Default for BrowserSession {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserSession {
    pub fn new() -> Self {
        Self {
            profile: StdMutex::new(None),
            live: Mutex::new(None),
        }
    }

    pub fn set_profile(&self, profile: BrowserProfileConfig) {
        *self
            .profile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(profile);
    }

    async fn ensure_live<'a>(
        &self,
        guard: &'a mut Option<LiveBrowser>,
    ) -> Result<&'a mut LiveBrowser, String> {
        self.ensure_live_with(guard, None, None).await
    }

    async fn ensure_live_with<'a>(
        &self,
        guard: &'a mut Option<LiveBrowser>,
        headed_override: Option<bool>,
        cdp_url_override: Option<&str>,
    ) -> Result<&'a mut LiveBrowser, String> {
        let desired_cdp = cdp_url_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(browser) = guard.as_mut() {
            let needs_recreate = match (&desired_cdp, headed_override, &browser.kind) {
                (Some(url), _, ConnectionKind::Attached { cdp_url }) => url != cdp_url,
                (Some(_), _, ConnectionKind::Managed { .. }) => true,
                (None, Some(headed), ConnectionKind::Managed { headless }) => *headless == headed,
                _ => false,
            };
            if !needs_recreate && browser.ensure_active_page().await.is_ok() {
                return Ok(guard.as_mut().expect("live browser present"));
            }
            if let Some(mut old) = guard.take()
                && let Some(mut proc) = old.process.take()
            {
                proc.shutdown().await;
            }
        }

        let effective_cdp = desired_cdp.or_else(env_cdp_url);
        let launched = if let Some(cdp_url) = effective_cdp {
            LiveBrowser::attach_external(&cdp_url).await?
        } else {
            let profile = self
                .profile
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            LiveBrowser::launch(profile, headed_override).await?
        };
        *guard = Some(launched);
        Ok(guard.as_mut().expect("just launched"))
    }

    /// Explicitly attach this session to an already-running local Chromium/Edge
    /// browser started with `--remote-debugging-port=<port>`.
    pub async fn connect_existing(&self, cdp_url: &str) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live_with(&mut guard, None, Some(cdp_url)).await?;
        let tabs = browser.list_tabs().await?;
        let mut out = format!("Connected to local browser via CDP ({cdp_url}).\n");
        if !tabs.is_empty() {
            out.push_str("\nOpen tabs:\n");
            for tab in &tabs {
                let marker = if tab.active { "*" } else { " " };
                out.push_str(&format!("{marker} [{}] {} — {}\n", tab.index, tab.title, tab.url));
            }
        }
        if browser.enforce_post_navigation_policy().await.is_ok()
            && let Ok(snapshot) = browser.snapshot().await
        {
            let dialog = browser.cdp.take_last_dialog().await;
            out.push('\n');
            out.push_str(&snapshot.render_for_model(dialog.as_deref()));
        }
        Ok(out)
    }

    pub async fn navigate(&self, url: &str, wait_ms: Option<u64>) -> Result<String, String> {
        self.navigate_with(url, wait_ms, None, None).await
    }

    pub async fn navigate_with(
        &self,
        url: &str,
        wait_ms: Option<u64>,
        headed: Option<bool>,
        cdp_url: Option<&str>,
    ) -> Result<String, String> {
        let validated = validate_navigation_url_resolved(url).await?;
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live_with(&mut guard, headed, cdp_url).await?;

        let mut events = browser.cdp.subscribe();
        let nav = browser
            .cdp
            .send(
                "Page.navigate",
                json!({ "url": validated.as_str() }),
                Some(&browser.active_session_id),
            )
            .await?;
        if let Some(error_text) = nav.get("errorText").and_then(Value::as_str)
            && !error_text.is_empty()
        {
            return Err(format!("Navigation to `{validated}` failed: {error_text}"));
        }

        let session_id = browser.active_session_id.clone();
        let _ = tokio::time::timeout(NAVIGATE_LOAD_TIMEOUT, async {
            while let Ok(event) = events.recv().await {
                if event.session_id.as_deref() == Some(session_id.as_str())
                    && (event.method == "Page.loadEventFired"
                        || event.method == "Page.frameStoppedLoading")
                {
                    break;
                }
            }
        })
        .await;

        let settle = wait_ms.unwrap_or(300).min(10_000);
        if settle > 0 {
            tokio::time::sleep(Duration::from_millis(settle)).await;
        }

        browser.enforce_post_navigation_policy().await?;
        let snapshot = browser.snapshot().await?;
        let dialog = browser.cdp.take_last_dialog().await;
        Ok(snapshot.render_for_model(dialog.as_deref()))
    }

    pub async fn snapshot(&self) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;
        browser.enforce_post_navigation_policy().await?;
        let snapshot = browser.snapshot().await?;
        let dialog = browser.cdp.take_last_dialog().await;
        Ok(snapshot.render_for_model(dialog.as_deref()))
    }

    pub async fn click(
        &self,
        ref_id: Option<&str>,
        selector: Option<&str>,
    ) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;

        let located = browser
            .eval_value(&locate_target_script(ref_id, selector))
            .await?;
        if let Some(err) = located.get("error").and_then(Value::as_str) {
            return Err(err.to_string());
        }
        let x = located.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let y = located.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let tag = located.get("tag").and_then(Value::as_str).unwrap_or("element");
        let label = located.get("text").and_then(Value::as_str).unwrap_or("");

        dispatch_click(&browser.cdp, &browser.active_session_id, x, y).await?;
        tokio::time::sleep(Duration::from_millis(SETTLE_AFTER_ACTION_MS)).await;

        browser.enforce_post_navigation_policy().await?;
        let (url, title) = browser.current_url_and_title().await;
        let dialog = browser.cdp.take_last_dialog().await;
        let mut out = format!("Clicked <{tag}> {label:?} at ({x:.0}, {y:.0}).\nURL: {url}");
        if !title.is_empty() {
            out.push_str(&format!("\nTitle: {title}"));
        }
        if let Some(dialog) = dialog {
            out.push_str(&format!("\nAuto-dismissed JS dialog: {dialog}"));
        }
        Ok(out)
    }

    pub async fn type_text(
        &self,
        ref_id: Option<&str>,
        selector: Option<&str>,
        text: &str,
        clear: bool,
        submit: bool,
    ) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;

        if ref_id.is_some() || selector.is_some() {
            let located = browser
                .eval_value(&locate_target_script(ref_id, selector))
                .await?;
            if let Some(err) = located.get("error").and_then(Value::as_str) {
                return Err(err.to_string());
            }
            let x = located.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let y = located.get("y").and_then(Value::as_f64).unwrap_or(0.0);
            dispatch_click(&browser.cdp, &browser.active_session_id, x, y).await?;
        }

        if clear {
            let modifiers = if cfg!(target_os = "macos") { 4 } else { 2 }; // Meta on macOS, Ctrl elsewhere
            let _ = browser
                .cdp
                .send(
                    "Input.dispatchKeyEvent",
                    json!({
                        "type": "rawKeyDown",
                        "key": "a",
                        "code": "KeyA",
                        "windowsVirtualKeyCode": 65,
                        "modifiers": modifiers
                    }),
                    Some(&browser.active_session_id),
                )
                .await;
            let _ = browser
                .cdp
                .send(
                    "Input.dispatchKeyEvent",
                    json!({
                        "type": "keyUp",
                        "key": "a",
                        "code": "KeyA",
                        "windowsVirtualKeyCode": 65,
                        "modifiers": modifiers
                    }),
                    Some(&browser.active_session_id),
                )
                .await;
            dispatch_named_key(&browser.cdp, &browser.active_session_id, "Backspace").await?;
        }

        if !text.is_empty() {
            browser
                .cdp
                .send(
                    "Input.insertText",
                    json!({ "text": text }),
                    Some(&browser.active_session_id),
                )
                .await?;
        }

        if submit {
            dispatch_named_key(&browser.cdp, &browser.active_session_id, "Enter").await?;
        }

        tokio::time::sleep(Duration::from_millis(SETTLE_AFTER_ACTION_MS)).await;
        browser.enforce_post_navigation_policy().await?;
        let (url, title) = browser.current_url_and_title().await;
        let dialog = browser.cdp.take_last_dialog().await;
        let mut out = format!(
            "Typed {} chars{}.\nURL: {url}",
            text.chars().count(),
            if submit { " and pressed Enter" } else { "" }
        );
        if !title.is_empty() {
            out.push_str(&format!("\nTitle: {title}"));
        }
        if let Some(dialog) = dialog {
            out.push_str(&format!("\nAuto-dismissed JS dialog: {dialog}"));
        }
        Ok(out)
    }

    pub async fn press_key(&self, key: &str) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;
        dispatch_named_key(&browser.cdp, &browser.active_session_id, key).await?;
        tokio::time::sleep(Duration::from_millis(SETTLE_AFTER_ACTION_MS)).await;
        browser.enforce_post_navigation_policy().await?;
        let (url, _) = browser.current_url_and_title().await;
        Ok(format!("Pressed key `{key}`.\nURL: {url}"))
    }

    pub async fn scroll(&self, direction: &str, amount: Option<i64>) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;
        let px = amount.unwrap_or(600).clamp(50, 5000);
        let script = match direction.to_ascii_lowercase().as_str() {
            "down" => format!(
                "(() => {{ window.scrollBy(0, {px}); return {{ y: Math.round(window.scrollY), max: Math.round(document.documentElement.scrollHeight) }}; }})()"
            ),
            "up" => format!(
                "(() => {{ window.scrollBy(0, -{px}); return {{ y: Math.round(window.scrollY), max: Math.round(document.documentElement.scrollHeight) }}; }})()"
            ),
            "top" => "(() => { window.scrollTo(0, 0); return { y: Math.round(window.scrollY), max: Math.round(document.documentElement.scrollHeight) }; })()".to_string(),
            "bottom" => "(() => { window.scrollTo(0, document.documentElement.scrollHeight); return { y: Math.round(window.scrollY), max: Math.round(document.documentElement.scrollHeight) }; })()".to_string(),
            other => {
                return Err(format!(
                    "Unsupported scroll direction `{other}` (use down, up, top, or bottom)"
                ));
            }
        };
        let value = browser.eval_value(&script).await?;
        let y = value.get("y").and_then(Value::as_i64).unwrap_or(0);
        let max = value.get("max").and_then(Value::as_i64).unwrap_or(0);
        Ok(format!("Scrolled {direction}. Scroll position: y={y} / {max}"))
    }

    pub async fn history_nav(&self, action: &str) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;
        match action {
            "back" => {
                let _ = browser.eval_value("window.history.back()").await;
            }
            "forward" => {
                let _ = browser.eval_value("window.history.forward()").await;
            }
            "reload" => {
                browser
                    .cdp
                    .send("Page.reload", json!({}), Some(&browser.active_session_id))
                    .await?;
            }
            other => return Err(format!("Unsupported history action `{other}`")),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        browser.enforce_post_navigation_policy().await?;
        let snapshot = browser.snapshot().await?;
        let dialog = browser.cdp.take_last_dialog().await;
        Ok(snapshot.render_for_model(dialog.as_deref()))
    }

    pub async fn screenshot(&self, full_page: bool) -> Result<ScreenshotResult, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;
        browser.enforce_post_navigation_policy().await?;
        let result = browser
            .cdp
            .send(
                "Page.captureScreenshot",
                json!({
                    "format": "png",
                    "captureBeyondViewport": full_page,
                }),
                Some(&browser.active_session_id),
            )
            .await?;
        let data = result
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| "CDP Page.captureScreenshot returned no image data".to_string())?;
        let png_bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|error| format!("Failed to decode screenshot PNG: {error}"))?;
        let (url, title) = browser.current_url_and_title().await;
        Ok(ScreenshotResult {
            png_bytes,
            url,
            title,
        })
    }

    pub async fn evaluate(&self, script: &str) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;
        let value = browser.eval_value(script).await?;
        let serialized = match value {
            Value::String(text) => text,
            other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| other.to_string()),
        };
        if serialized.chars().count() > MAX_EVAL_OUTPUT_CHARS {
            let taken: String = serialized.chars().take(MAX_EVAL_OUTPUT_CHARS).collect();
            Ok(format!("{taken}\n[...evaluate output truncated]"))
        } else {
            Ok(serialized)
        }
    }

    pub async fn tabs(&self) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;
        let tabs = browser.list_tabs().await?;
        if tabs.is_empty() {
            return Ok("No open tabs.".to_string());
        }
        let mut out = String::new();
        for tab in tabs {
            let marker = if tab.active { "*" } else { " " };
            out.push_str(&format!(
                "{marker} [{}] {} — {}\n",
                tab.index, tab.title, tab.url
            ));
        }
        Ok(out.trim_end().to_string())
    }

    pub async fn switch_tab(&self, index: usize) -> Result<String, String> {
        let mut guard = self.live.lock().await;
        let browser = self.ensure_live(&mut guard).await?;
        let tabs = browser.list_tabs().await?;
        let tab = tabs.get(index).ok_or_else(|| {
            format!(
                "Tab index {index} out of range (there are {} open tabs)",
                tabs.len()
            )
        })?;
        let session_id =
            attach_page_target(&browser.cdp, &tab.target_id, browser.override_viewport()).await?;
        let _ = browser
            .cdp
            .send(
                "Target.activateTarget",
                json!({ "targetId": tab.target_id }),
                None,
            )
            .await;
        browser.active_target_id = tab.target_id.clone();
        browser.active_session_id = session_id;
        browser.enforce_post_navigation_policy().await?;
        let snapshot = browser.snapshot().await?;
        let dialog = browser.cdp.take_last_dialog().await;
        Ok(snapshot.render_for_model(dialog.as_deref()))
    }

    pub async fn close(&self) -> String {
        let mut guard = self.live.lock().await;
        if let Some(mut browser) = guard.take() {
            if let Some(mut process) = browser.process.take() {
                let profile = process.profile_dir().to_path_buf();
                process.shutdown().await;
                tracing::debug!(profile = %profile.display(), "closed managed browser session");
                "Browser session closed.".to_string()
            } else {
                tracing::debug!("detached from external CDP browser session");
                "Detached from external browser (your browser window was left open).".to_string()
            }
        } else {
            "No active browser session.".to_string()
        }
    }
}

async fn dispatch_click(
    cdp: &CdpClient,
    session_id: &str,
    x: f64,
    y: f64,
) -> Result<(), String> {
    cdp.send(
        "Input.dispatchMouseEvent",
        json!({ "type": "mouseMoved", "x": x, "y": y }),
        Some(session_id),
    )
    .await?;
    cdp.send(
        "Input.dispatchMouseEvent",
        json!({
            "type": "mousePressed",
            "x": x,
            "y": y,
            "button": "left",
            "clickCount": 1
        }),
        Some(session_id),
    )
    .await?;
    cdp.send(
        "Input.dispatchMouseEvent",
        json!({
            "type": "mouseReleased",
            "x": x,
            "y": y,
            "button": "left",
            "clickCount": 1
        }),
        Some(session_id),
    )
    .await?;
    Ok(())
}

async fn dispatch_named_key(cdp: &CdpClient, session_id: &str, key: &str) -> Result<(), String> {
    let (normalized_key, code, vk, text) = match key {
        "Enter" | "Return" => ("Enter", "Enter", 13, Some("\r")),
        "Escape" | "Esc" => ("Escape", "Escape", 27, None),
        "Tab" => ("Tab", "Tab", 9, None),
        "Backspace" => ("Backspace", "Backspace", 8, None),
        "Delete" => ("Delete", "Delete", 46, None),
        "ArrowUp" => ("ArrowUp", "ArrowUp", 38, None),
        "ArrowDown" => ("ArrowDown", "ArrowDown", 40, None),
        "ArrowLeft" => ("ArrowLeft", "ArrowLeft", 37, None),
        "ArrowRight" => ("ArrowRight", "ArrowRight", 39, None),
        "PageUp" => ("PageUp", "PageUp", 33, None),
        "PageDown" => ("PageDown", "PageDown", 34, None),
        "Home" => ("Home", "Home", 36, None),
        "End" => ("End", "End", 35, None),
        "Space" | " " => (" ", "Space", 32, Some(" ")),
        other => (other, other, 0, None),
    };
    let mut down = json!({
        "type": "rawKeyDown",
        "key": normalized_key,
        "code": code,
        "windowsVirtualKeyCode": vk,
    });
    if let Some(t) = text {
        down["text"] = Value::String(t.to_string());
    }
    cdp.send("Input.dispatchKeyEvent", down, Some(session_id))
        .await?;
    cdp.send(
        "Input.dispatchKeyEvent",
        json!({
            "type": "keyUp",
            "key": normalized_key,
            "code": code,
            "windowsVirtualKeyCode": vk,
        }),
        Some(session_id),
    )
    .await?;
    Ok(())
}

fn ephemeral_profile_dir() -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "pig-browser-profile-{}-{nanos}-{seq}",
        std::process::id()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn real_browser_navigate_snapshot_type_click_and_screenshot_against_local_http() {
        if find_browser_executable().is_err() {
            eprintln!("skipping real browser test: no Chromium/Chrome/Edge installed");
            return;
        }

        // Spin up a tiny local HTTP server with an interactive form.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            let html = r#"<!doctype html>
<html>
<head><title>Pig Browser Test</title></head>
<body>
  <main>
    <h1>Interactive Demo</h1>
    <input id="name" type="text" placeholder="Your name" />
    <button id="go" onclick="document.getElementById('out').textContent = 'Hello, ' + document.getElementById('name').value + '!'">Greet</button>
    <p id="out">Waiting...</p>
  </main>
</body>
</html>"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            for _ in 0..8 {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let resp = response.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = socket.read(&mut buf).await;
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        let session = Arc::new(BrowserSession::new());
        let url = format!("http://127.0.0.1:{port}/");

        let snap = session
            .navigate(&url, Some(150))
            .await
            .expect("navigate");
        assert!(snap.contains("Pig Browser Test"), "snapshot: {snap}");
        assert!(snap.contains("@e1"), "expected @e1 ref in snapshot: {snap}");
        assert!(snap.contains("@e2"), "expected @e2 ref in snapshot: {snap}");

        session
            .type_text(Some("@e1"), None, "PigCode", false, false)
            .await
            .expect("type");
        session
            .click(Some("@e2"), None)
            .await
            .expect("click");

        let after = session.snapshot().await.expect("snapshot after click");
        assert!(
            after.contains("Hello, PigCode!"),
            "expected JS click output in snapshot: {after}"
        );

        let shot = session.screenshot(false).await.expect("screenshot");
        assert!(
            shot.png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "screenshot must be valid PNG"
        );

        let closed = session.close().await;
        assert!(closed.contains("closed"));
        server.abort();
    }

    #[tokio::test]
    async fn attaches_to_existing_browser_via_http_cdp_and_detaches_without_killing_it() {
        let Ok(executable) = find_browser_executable() else {
            eprintln!("skipping attach test: no Chromium/Chrome/Edge installed");
            return;
        };

        let mut external = BrowserProcess::launch(
            LaunchOptions {
                executable,
                profile_dir: ephemeral_profile_dir(),
                headless: true,
                viewport_width: 1280,
                viewport_height: 800,
            },
            true,
        )
        .await
        .expect("launch external browser");

        let ws_parsed = url::Url::parse(external.ws_url()).expect("parse ws url");
        let cdp_port = ws_parsed.port().expect("cdp port");
        let http_cdp = format!("http://127.0.0.1:{cdp_port}");

        let attached = BrowserSession::new();
        let connected = attached
            .connect_existing(&http_cdp)
            .await
            .expect("attach to running browser");
        assert!(connected.contains("Connected to local browser via CDP"), "got: {connected}");

        let detached = attached.close().await;
        assert!(detached.contains("left open"), "got: {detached}");

        // Verify the external browser is still alive after detach.
        let still_alive = resolve_cdp_ws_url(&http_cdp).await;
        assert!(still_alive.is_ok(), "external browser must stay running after detach");

        external.shutdown().await;
    }
}
