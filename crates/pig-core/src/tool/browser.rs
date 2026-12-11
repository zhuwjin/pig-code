use super::*;
use pig_utils::image::{base64_encode, encode_image_for_model};

pub const BROWSER_TOOL: &str = "Browser";

pub(crate) fn browser_defaults_from_config(
    config: &pig_protocol::BrowserConfig,
) -> pig_browser::BrowserSessionDefaults {
    let mode = match config.mode {
        pig_protocol::BrowserMode::Headless => pig_browser::BrowserLaunchMode::Headless,
        pig_protocol::BrowserMode::Headed => pig_browser::BrowserLaunchMode::Headed,
        pig_protocol::BrowserMode::Attach => pig_browser::BrowserLaunchMode::Attach,
    };
    let cdp_url = config
        .cdp_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let executable = config
        .executable
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    pig_browser::BrowserSessionDefaults {
        mode,
        cdp_url,
        executable,
    }
}

pub(crate) struct BrowserTool;

impl Tool for BrowserTool {
    fn name(&self) -> &str {
        BROWSER_TOOL
    }

    fn read_only(&self) -> bool {
        false
    }

    fn schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "function",
            "function": {
                "name": BROWSER_TOOL,
                "description": "Control a Chromium/Edge browser over Chrome DevTools Protocol (CDP) to inspect JS-rendered pages, interact with web UIs, fill forms, click buttons, and take screenshots. By default launches an isolated headless browser (set `headed: true` on `navigate` to open a visible window so the user can sign in, or call `connect` with `cdp_url` like `http://127.0.0.1:9222` to attach to an already-open local browser started with `--remote-debugging-port`). Prefer FetchURL for simple static docs. Workflow: call `connect` or `navigate` first (returns a compact snapshot with interactive element refs like `@e1`, `@e2`), interact via `click`/`type`/`press`/`scroll`, call `snapshot` to refresh refs, `screenshot` to inspect visuals, and `close` to shut down (or detach without closing an attached user browser).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": [
                                "connect",
                                "navigate",
                                "snapshot",
                                "click",
                                "hover",
                                "select",
                                "type",
                                "press",
                                "scroll",
                                "wait_for",
                                "back",
                                "forward",
                                "reload",
                                "screenshot",
                                "evaluate",
                                "console",
                                "network",
                                "tabs",
                                "new_tab",
                                "switch_tab",
                                "close_tab",
                                "close"
                            ],
                            "description": "Browser action to perform."
                        },
                        "url": {
                            "type": "string",
                            "description": "Target http:// or https:// URL (required for `navigate`, optional for `new_tab`)."
                        },
                        "cdp_url": {
                            "type": "string",
                            "description": "Loopback CDP endpoint of an already-open browser: omit or pass \"auto\" to auto-discover Chrome/Edge via DevToolsActivePort (Chrome 136+ chrome://inspect/#remote-debugging), or pass \"http://127.0.0.1:9222\" / \"9222\" / \"ws://127.0.0.1:9222/...\"."
                        },
                        "headed": {
                            "type": "boolean",
                            "description": "When true on `navigate`, launch/relaunch the managed browser as a visible window (e.g. so the user can log in manually)."
                        },
                        "ref": {
                            "type": "string",
                            "description": "Short element reference from the latest `snapshot` (e.g. \"@e1\") for `click`, `hover`, `select`, `type`, or `wait_for`."
                        },
                        "selector": {
                            "type": "string",
                            "description": "Optional CSS selector fallback for `click`, `hover`, `select`, `type`, or `wait_for`."
                        },
                        "value": {
                            "type": "string",
                            "description": "Option value or visible label to pick in a <select> dropdown (for `select`)."
                        },
                        "text": {
                            "type": "string",
                            "description": "Text to type (for `type`) or visible text substring to wait for (for `wait_for`)."
                        },
                        "clear": {
                            "type": "boolean",
                            "description": "Clear existing input text before typing (for `type`), or clear captured diagnostic logs after reading (`console`/`network`)."
                        },
                        "only_errors": {
                            "type": "boolean",
                            "description": "When true for `console` or `network`, return only errors / failed or 4xx/5xx requests."
                        },
                        "timeout_ms": {
                            "type": "integer",
                            "description": "Maximum wait time in milliseconds for `wait_for` (default 5000, max 30000)."
                        },
                        "submit": {
                            "type": "boolean",
                            "description": "Press Enter after typing (for `type`, default false)."
                        },
                        "key": {
                            "type": "string",
                            "description": "Key name for `press` (e.g. Enter, Escape, Tab, ArrowDown, PageDown)."
                        },
                        "direction": {
                            "type": "string",
                            "enum": ["down", "up", "top", "bottom"],
                            "description": "Scroll direction for `scroll` (default \"down\")."
                        },
                        "amount": {
                            "type": "integer",
                            "description": "Scroll distance in pixels for `scroll` (default 600)."
                        },
                        "full_page": {
                            "type": "boolean",
                            "description": "Capture beyond the current viewport for `screenshot` (default false)."
                        },
                        "script": {
                            "type": "string",
                            "description": "JavaScript expression to evaluate in the page context (for `evaluate`)."
                        },
                        "tab_index": {
                            "type": "integer",
                            "description": "Zero-based tab index from `tabs` (required for `switch_tab`)."
                        },
                        "wait_ms": {
                            "type": "integer",
                            "description": "Optional extra settle wait in milliseconds after `navigate` (default 300, max 10000)."
                        }
                    },
                    "required": ["action"]
                }
            }
        })
    }

    fn execute<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<ToolEffect, String>> + Send + 'a>> {
        Box::pin(async move {
            let action = args["action"]
                .as_str()
                .ok_or_else(|| "Missing required parameter: action".to_string())?;

            if action == "close" {
                return Ok(ToolEffect::plain(ctx.state.browser.close().await));
            }

            if crate::job::network_blocked_for(ctx.state) {
                return Err(
                    "Network access is blocked by the sandbox policy; Browser cannot make outbound requests."
                        .to_string(),
                );
            }

            match action {
                "connect" => {
                    let cdp_url = args["cdp_url"]
                        .as_str()
                        .or_else(|| args["url"].as_str())
                        .unwrap_or("auto");
                    let out = ctx.state.browser.connect_existing(cdp_url).await?;
                    Ok(ToolEffect::plain(out))
                }
                "navigate" => {
                    let url = args["url"]
                        .as_str()
                        .ok_or_else(|| "Browser `navigate` requires `url`".to_string())?;
                    if !url.trim().eq_ignore_ascii_case("about:blank") {
                        crate::job::check_outbound_url_policy(
                            ctx.state,
                            ctx.sandbox_profile,
                            url,
                            "NAVIGATE",
                        )
                        .await?;
                    }
                    let wait_ms = args["wait_ms"].as_u64();
                    let headed = args["headed"].as_bool();
                    let cdp_url = args["cdp_url"].as_str();
                    let out = ctx
                        .state
                        .browser
                        .navigate_with(url, wait_ms, headed, cdp_url)
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "snapshot" => {
                    let out = ctx.state.browser.snapshot().await?;
                    Ok(ToolEffect::plain(out))
                }
                "click" => {
                    let ref_id = args["ref"].as_str();
                    let selector = args["selector"].as_str();
                    let out = ctx.state.browser.click(ref_id, selector).await?;
                    Ok(ToolEffect::plain(out))
                }
                "hover" => {
                    let ref_id = args["ref"].as_str();
                    let selector = args["selector"].as_str();
                    let out = ctx.state.browser.hover(ref_id, selector).await?;
                    Ok(ToolEffect::plain(out))
                }
                "select" => {
                    let ref_id = args["ref"].as_str();
                    let selector = args["selector"].as_str();
                    let value = args["value"]
                        .as_str()
                        .or_else(|| args["text"].as_str())
                        .ok_or_else(|| "Browser `select` requires `value`".to_string())?;
                    let out = ctx
                        .state
                        .browser
                        .select_option(ref_id, selector, value)
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "wait_for" => {
                    let text = args["text"].as_str();
                    let selector = args["selector"].as_str();
                    let ref_id = args["ref"].as_str();
                    let timeout_ms = args["timeout_ms"].as_u64();
                    let out = ctx
                        .state
                        .browser
                        .wait_for(text, selector, ref_id, timeout_ms)
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "type" => {
                    let ref_id = args["ref"].as_str();
                    let selector = args["selector"].as_str();
                    let text = args["text"]
                        .as_str()
                        .ok_or_else(|| "Browser `type` requires `text`".to_string())?;
                    let clear = args["clear"].as_bool().unwrap_or(false);
                    let submit = args["submit"].as_bool().unwrap_or(false);
                    let out = ctx
                        .state
                        .browser
                        .type_text(ref_id, selector, text, clear, submit)
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "press" => {
                    let key = args["key"]
                        .as_str()
                        .ok_or_else(|| "Browser `press` requires `key`".to_string())?;
                    let out = ctx.state.browser.press_key(key).await?;
                    Ok(ToolEffect::plain(out))
                }
                "scroll" => {
                    let direction = args["direction"].as_str().unwrap_or("down");
                    let amount = args["amount"].as_i64();
                    let out = ctx.state.browser.scroll(direction, amount).await?;
                    Ok(ToolEffect::plain(out))
                }
                "back" | "forward" | "reload" => {
                    let out = ctx.state.browser.history_nav(action).await?;
                    Ok(ToolEffect::plain(out))
                }
                "screenshot" => {
                    let full_page = args["full_page"].as_bool().unwrap_or(false);
                    let shot = ctx.state.browser.screenshot(full_page).await?;
                    let decoded = image::load_from_memory(&shot.png_bytes)
                        .map_err(|error| format!("Failed to decode browser screenshot: {error}"))?;
                    let compressed = encode_image_for_model(decoded, "image/png")
                        .map_err(|error| format!("Failed to encode browser screenshot: {error}"))?;
                    let width = compressed.width;
                    let height = compressed.height;
                    let media_type = compressed.media_type.clone();
                    let data_base64 = base64_encode(&compressed.bytes);
                    let mut output = format!(
                        "Captured browser screenshot ({width}x{height} {media_type}).\nURL: {}",
                        shot.url
                    );
                    if !shot.title.is_empty() {
                        output.push_str(&format!("\nTitle: {}", shot.title));
                    }
                    Ok(ToolEffect {
                        output,
                        file_changes: vec![],
                        edit_diff: None,
                        images: vec![ToolImage {
                            media_type,
                            data_base64,
                            width,
                            height,
                        }],
                        documents: vec![],
                        delivered_notification_ids: vec![],
                    })
                }
                "evaluate" => {
                    let script = args["script"]
                        .as_str()
                        .ok_or_else(|| "Browser `evaluate` requires `script`".to_string())?;
                    let out = ctx.state.browser.evaluate(script).await?;
                    Ok(ToolEffect::plain(out))
                }
                "console" => {
                    let only_errors = args["only_errors"].as_bool().unwrap_or(false);
                    let clear = args["clear"].as_bool().unwrap_or(false);
                    let out = ctx.state.browser.console(only_errors, clear).await?;
                    Ok(ToolEffect::plain(out))
                }
                "network" => {
                    let only_errors = args["only_errors"].as_bool().unwrap_or(false);
                    let clear = args["clear"].as_bool().unwrap_or(false);
                    let out = ctx.state.browser.network(only_errors, clear).await?;
                    Ok(ToolEffect::plain(out))
                }
                "tabs" => {
                    let out = ctx.state.browser.tabs().await?;
                    Ok(ToolEffect::plain(out))
                }
                "new_tab" => {
                    let url = args["url"].as_str();
                    if let Some(target) = url
                        && !target.trim().is_empty()
                        && !target.trim().eq_ignore_ascii_case("about:blank")
                    {
                        crate::job::check_outbound_url_policy(
                            ctx.state,
                            ctx.sandbox_profile,
                            target,
                            "NAVIGATE",
                        )
                        .await?;
                    }
                    let wait_ms = args["wait_ms"].as_u64();
                    let out = ctx.state.browser.new_tab(url, wait_ms).await?;
                    Ok(ToolEffect::plain(out))
                }
                "switch_tab" => {
                    let index = args["tab_index"]
                        .as_u64()
                        .ok_or_else(|| "Browser `switch_tab` requires `tab_index`".to_string())?
                        as usize;
                    let out = ctx.state.browser.switch_tab(index).await?;
                    Ok(ToolEffect::plain(out))
                }
                "close_tab" => {
                    let index = args["tab_index"].as_u64().map(|n| n as usize);
                    let out = ctx.state.browser.close_tab(index).await?;
                    Ok(ToolEffect::plain(out))
                }
                other => Err(format!("Unsupported Browser action: `{other}`")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn browser_tool_respects_sandbox_network_block() {
        let mut state = crate::job::SessionToolState::for_test();
        state.sandbox_project = std::sync::Arc::new(std::sync::RwLock::new(
            crate::config::ProjectSandboxLayer {
                network_block: Some(true),
                ..Default::default()
            },
        ));
        let mut tracker = ChangeTracker::default();
        let ctx = ToolContext {
            cwd: Path::new("."),
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: Default::default(),
            additional_permissions: Default::default(),
        };
        let err = BrowserTool
            .execute(
                serde_json::json!({ "action": "navigate", "url": "https://example.com" }),
                ctx,
            )
            .await
            .err()
            .expect("Browser must fail when sandbox network is blocked");
        assert!(err.contains("Network access is blocked"), "got: {err}");
    }

    #[tokio::test]
    async fn browser_tool_blocks_ssrf_and_file_urls_before_launching_browser() {
        let state = crate::job::SessionToolState::for_test();
        let mut tracker = ChangeTracker::default();
        let ctx = ToolContext {
            cwd: Path::new("."),
            tracker: &mut tracker,
            state: &state,
            fs_grant: None,
            sandbox_override: Default::default(),
            sandbox_profile: Default::default(),
            additional_permissions: Default::default(),
        };
        let err = BrowserTool
            .execute(
                serde_json::json!({ "action": "navigate", "url": "http://169.254.169.254/latest/meta-data/" }),
                ctx,
            )
            .await
            .err()
            .expect("metadata URL must be blocked");
        assert!(err.contains("Blocked SSRF target"), "got: {err}");
    }
}
