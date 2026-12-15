use super::*;
use pig_utils::image::{base64_encode, encode_image_for_model};

pub const DESKTOP_TOOL: &str = "Desktop";

pub(crate) fn desktop_config_from_protocol(
    config: &pig_protocol::DesktopConfig,
) -> pig_desktop::DesktopRuntimeConfig {
    pig_desktop::DesktopRuntimeConfig {
        enabled: config.enabled,
        denied_apps: config.denied_apps.clone(),
        allowed_apps: config.allowed_apps.clone(),
        max_screenshot_edge: config.max_screenshot_edge.clamp(256, 4096),
    }
}

/// Returns `true` for read-only observation `Desktop` actions that never mutate
/// desktop state or read clipboard contents (`status`, `list_windows`, `snapshot`,
/// `find`, `get_element`, `screenshot`, `wait`, `wait_for`).
pub(crate) fn is_desktop_readonly_call(call: &ToolCall) -> bool {
    if call.name != DESKTOP_TOOL {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(&call.arguments)
        .ok()
        .and_then(|v| v["action"].as_str().map(str::to_string))
        .is_some_and(|action| {
            matches!(
                action.as_str(),
                "status"
                    | "list_windows"
                    | "snapshot"
                    | "find"
                    | "get_element"
                    | "screenshot"
                    | "wait"
                    | "wait_for"
            )
        })
}

pub(crate) struct DesktopTool;

impl Tool for DesktopTool {
    fn name(&self) -> &str {
        DESKTOP_TOOL
    }

    fn read_only(&self) -> bool {
        false
    }

    fn schema(&self) -> serde_json::Value {
        let mut props = serde_json::Map::new();
        let part1 = serde_json::json!({
            "action": {
                "type": "string",
                "enum": [
                    "status",
                    "list_windows",
                    "launch_app",
                    "focus_window",
                    "window_action",
                    "snapshot",
                    "find",
                    "get_element",
                    "screenshot",
                    "click",
                    "select",
                    "check",
                    "uncheck",
                    "expand",
                    "collapse",
                    "scroll_to",
                    "hover",
                    "drag",
                    "type",
                    "press",
                    "scroll",
                    "clipboard_read",
                    "clipboard_write",
                    "wait",
                    "wait_for"
                ],
                "description": "Desktop action to perform."
            },
            "window_id": {
                "type": "string",
                "description": "Window id from `list_windows` (for `focus_window`, `window_action`, `snapshot`, `find`, `wait_for`, or window `screenshot`)."
            },
            "app": {
                "type": "string",
                "description": "Application name or executable path (for `launch_app`), or process/app filter (for `list_windows` and `wait_for`)."
            },
            "args": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Optional command-line arguments for `launch_app`."
            },
            "op": {
                "type": "string",
                "enum": ["minimize", "maximize", "restore", "close", "move", "resize"],
                "description": "Window operation for `window_action`."
            },
            "title": {
                "type": "string",
                "description": "Window title substring filter for `list_windows` or `wait_for`."
            },
            "root_ref": {
                "type": "string",
                "description": "Optional `@dN` container ref from a prior snapshot to capture only that subtree in `snapshot`."
            },
            "role": {
                "type": "string",
                "description": "Canonical role filter for `find` or `wait_for` (e.g. `button`, `edit`, `checkbox`, `combobox`, `tab_item`, `menu_item`, `list_item`, `tree_item`, `text`)."
            },
            "name": {
                "type": "string",
                "description": "Case-insensitive element name/label substring filter for `find` or `wait_for`."
            },
            "value": {
                "type": "string",
                "description": "Element value substring filter for `find`/`wait_for`, or option label alias for `select`."
            },
            "automation_id": {
                "type": "string",
                "description": "Automation/accessibility identifier substring filter for `find` or `wait_for`."
            },
            "option": {
                "type": "string",
                "description": "Option text to choose inside a combobox/dropdown/menu for `select` (omit to select the target `@dN` item directly)."
            },
            "refresh": {
                "type": "boolean",
                "description": "When true for `find`, force a fresh accessibility snapshot before searching."
            },
            "limit": {
                "type": "integer",
                "description": "Maximum matching elements returned by `find` (default 20, max 100)."
            },
            "gone": {
                "type": "boolean",
                "description": "When true for `wait_for`, wait until the matching window or element disappears."
            },
            "timeout_ms": {
                "type": "integer",
                "description": "Timeout in milliseconds for `wait_for` (default 5000, max 30000) or `wait`."
            },
            "interval_ms": {
                "type": "integer",
                "description": "Polling interval in milliseconds for `wait_for` (default 250, min 100)."
            },
            "wait_ms": {
                "type": "integer",
                "description": "Milliseconds to wait for a launched app's window to appear in `launch_app` (default 2000, 0 = do not wait)."
            },
            "interactive_only": {
                "type": "boolean",
                "description": "When true for `snapshot` or `find`, include only interactive elements."
            },
            "max_depth": {
                "type": "integer",
                "description": "Maximum accessibility tree traversal depth for `snapshot` (default 10)."
            },
            "max_nodes": {
                "type": "integer",
                "description": "Maximum accessibility nodes visited for `snapshot` (default 500)."
            }
        });
        let part2 = serde_json::json!({
            "monitor": {
                "type": "integer",
                "description": "0-based monitor index from `status` for `screenshot` (defaults to primary monitor)."
            },
            "region": {
                "type": "object",
                "description": "Optional screen-coordinate crop `{ x, y, width, height }` for `screenshot`.",
                "properties": {
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "width": { "type": "integer" },
                    "height": { "type": "integer" }
                },
                "required": ["x", "y", "width", "height"]
            },
            "annotate": {
                "type": "boolean",
                "description": "When true for `screenshot`, overlay Set-of-Mark numbered boxes (`1` = `@d1`, ...) from the latest `snapshot`."
            },
            "ref": {
                "type": "string",
                "description": "Short element reference from `snapshot`/`find` (e.g. \"@d3\") for `get_element`, `click`, `select`, `check`, `uncheck`, `expand`, `collapse`, `scroll_to`, `type`, or `scroll`."
            },
            "x": {
                "type": "number",
                "description": "Target X coordinate (image pixels from latest `screenshot` by default, screen pixels when `coord_mode: \"screen\"`, or target window X for `window_action(op=\"move\")`)."
            },
            "y": {
                "type": "number",
                "description": "Target Y coordinate (image pixels from latest `screenshot` by default, screen pixels when `coord_mode: \"screen\"`, or target window Y for `window_action(op=\"move\")`)."
            },
            "width": {
                "type": "integer",
                "description": "Target window width for `window_action(op=\"resize\")`."
            },
            "height": {
                "type": "integer",
                "description": "Target window height for `window_action(op=\"resize\")`."
            },
            "x1": { "type": "number", "description": "Drag start X coordinate (for `drag`)." },
            "y1": { "type": "number", "description": "Drag start Y coordinate (for `drag`)." },
            "x2": { "type": "number", "description": "Drag end X coordinate (for `drag`)." },
            "y2": { "type": "number", "description": "Drag end Y coordinate (for `drag`)." },
            "coord_mode": {
                "type": "string",
                "enum": ["image", "screen"],
                "description": "Coordinate space for numeric coordinates (`image` = latest screenshot pixels [default], `screen` = OS screen pixels)."
            },
            "button": {
                "type": "string",
                "enum": ["left", "right", "middle"],
                "description": "Mouse button for `click` or `drag` (default `left`)."
            },
            "count": {
                "type": "integer",
                "description": "Click count for `click` (1 = single click [default], 2 = double click, 3 = triple click)."
            },
            "background": {
                "type": "boolean",
                "description": "When true for `click`, attempt a best-effort background click delivered directly to the target window (via accessibility or OS window messages) without moving the cursor or bringing the window to the front. Some custom-drawn/Electron/Qt apps may ignore background clicks and still require normal foreground `click`."
            },
            "duration_ms": {
                "type": "integer",
                "description": "Drag duration in milliseconds (default 300)."
            },
            "text": {
                "type": "string",
                "description": "Text to type (`type`), write to clipboard (`clipboard_write`), or element text substring to wait for (`wait_for`)."
            },
            "clear": {
                "type": "boolean",
                "description": "When true for `type`, select all and delete existing input text first."
            },
            "submit": {
                "type": "boolean",
                "description": "When true for `type`, press Enter after typing."
            },
            "paste": {
                "type": "boolean",
                "description": "Force clipboard-based paste for `type` (automatically enabled for non-ASCII/CJK/multiline text)."
            },
            "key": {
                "type": "string",
                "description": "Key or chord to press for `press` (e.g. \"Enter\", \"Ctrl+S\", \"Alt+F4\", \"Ctrl+Shift+P\")."
            },
            "keys": {
                "type": "array",
                "items": { "type": "string" },
                "description": "Ordered sequence of keys/chords to press for `press`."
            },
            "direction": {
                "type": "string",
                "enum": ["up", "down", "left", "right"],
                "description": "Scroll direction for `scroll` (default `down`)."
            },
            "amount": {
                "type": "integer",
                "description": "Scroll ticks for `scroll` (default 3)."
            },
            "ms": {
                "type": "integer",
                "description": "Wait duration in milliseconds for `wait` (default 500, max 30000)."
            }
        });
        if let Some(m) = part1.as_object() {
            props.extend(m.clone());
        }
        if let Some(m) = part2.as_object() {
            props.extend(m.clone());
        }
        serde_json::json!({
            "type": "function",
            "function": {
                "name": DESKTOP_TOOL,
                "description": "Inspect and control local native desktop applications across Windows (UIA), macOS (AXUIElement), and Linux (AT-SPI2/X11/Wayland). Use `Browser` or `FetchURL` for web pages; use `Desktop` only for local OS windows and native apps. Prefer the semantic workflow first: `launch_app` or `list_windows` -> `snapshot` (or `find` / subtree `snapshot(root_ref=...)`) -> semantic actions (`click`, `type`, `select`, `check`, `uncheck`, `expand`, `collapse`, `scroll_to`) by `@dN` ref (native accessibility actions run in the background without stealing focus). For custom-drawn or canvas UIs, use `screenshot` (optionally `annotate: true`) and coordinate `click`/`hover`/`drag`/`scroll` (pass `background: true` on `click` to attempt non-intrusive background clicking without raising the window, or normal `click`/`focus_window` when the target app requires foreground focus).",
                "parameters": {
                    "type": "object",
                    "properties": props,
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
                .ok_or_else(|| "Desktop requires `action`".to_string())?;
            let desktop = &ctx.state.desktop;

            match action {
                "status" => {
                    let st = desktop.status().await?;
                    let mut lines = vec![format!(
                        "Desktop Control: {} (OS: {}, visual: {}, input: {}, a11y: {})",
                        if st.enabled { "enabled" } else { "disabled" },
                        st.permissions.os,
                        st.permissions.visual_capture,
                        st.permissions.input_injection,
                        st.permissions.accessibility_tree
                    )];
                    if !st.monitors.is_empty() {
                        lines.push("Monitors:".to_string());
                        for m in &st.monitors {
                            lines.push(format!(
                                "  [{}] {} — {}x{} at ({},{}) scale={:.2}{}",
                                m.index,
                                m.name,
                                m.width,
                                m.height,
                                m.x,
                                m.y,
                                m.scale_factor,
                                if m.primary { " (primary)" } else { "" }
                            ));
                        }
                    }
                    if let Some(fg) = &st.foreground_window {
                        lines.push(format!(
                            "Foreground: \"{}\" (id: {}, app: {}, pid: {})",
                            fg.title, fg.id, fg.app, fg.pid
                        ));
                    }
                    if let Some(active) = &st.active_window_id {
                        lines.push(format!("Session active window_id: {active}"));
                    }
                    for note in &st.permissions.notes {
                        lines.push(format!("Note: {note}"));
                    }
                    Ok(ToolEffect::plain(lines.join("\n")))
                }
                "list_windows" => {
                    let app = args["app"].as_str().map(str::to_string);
                    let title = args["title"].as_str().map(str::to_string);
                    let windows = desktop.list_windows(app, title).await?;
                    if windows.is_empty() {
                        return Ok(ToolEffect::plain(
                            "No matching visible windows found.".to_string(),
                        ));
                    }
                    let mut lines = vec![format!("Visible windows ({}):", windows.len())];
                    for w in windows.iter().take(60) {
                        lines.push(format!(
                            "- {} | {} | \"{}\" | pid={} | {},{} {}x{}{}",
                            w.id,
                            if w.app.is_empty() { "?" } else { &w.app },
                            w.title,
                            w.pid,
                            w.bounds.x,
                            w.bounds.y,
                            w.bounds.width,
                            w.bounds.height,
                            if w.focused { " [focused]" } else { "" }
                        ));
                    }
                    if windows.len() > 60 {
                        lines.push(format!("... (+{} more windows)", windows.len() - 60));
                    }
                    Ok(ToolEffect::plain(lines.join("\n")))
                }
                "launch_app" => {
                    let app = args["app"]
                        .as_str()
                        .ok_or_else(|| "Desktop `launch_app` requires `app`".to_string())?
                        .to_string();
                    let launch_args = args["args"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    let wait_ms = args["wait_ms"].as_u64().unwrap_or(2000);
                    let out = desktop
                        .launch_app(pig_desktop::LaunchAppArgs {
                            app,
                            args: launch_args,
                            wait_ms,
                        })
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "focus_window" => {
                    let window_id = args["window_id"]
                        .as_str()
                        .ok_or_else(|| "Desktop `focus_window` requires `window_id`".to_string())?;
                    let w = desktop.focus_window(window_id).await?;
                    Ok(ToolEffect::plain(format!(
                        "Focused window \"{}\" (id: {}, app: {}, bounds: {},{} {}x{})",
                        w.title, w.id, w.app, w.bounds.x, w.bounds.y, w.bounds.width, w.bounds.height
                    )))
                }
                "window_action" => {
                    let op = args["op"]
                        .as_str()
                        .ok_or_else(|| "Desktop `window_action` requires `op`".to_string())?;
                    let win_action = match op {
                        "minimize" => pig_desktop::WindowAction::Minimize,
                        "maximize" => pig_desktop::WindowAction::Maximize,
                        "restore" => pig_desktop::WindowAction::Restore,
                        "close" => pig_desktop::WindowAction::Close,
                        "move" => {
                            let x = args["x"]
                                .as_i64()
                                .or_else(|| args["x"].as_f64().map(|f| f.round() as i64))
                                .ok_or_else(|| "window_action `move` requires `x`".to_string())?
                                as i32;
                            let y = args["y"]
                                .as_i64()
                                .or_else(|| args["y"].as_f64().map(|f| f.round() as i64))
                                .ok_or_else(|| "window_action `move` requires `y`".to_string())?
                                as i32;
                            pig_desktop::WindowAction::Move { x, y }
                        }
                        "resize" => {
                            let width = args["width"]
                                .as_i64()
                                .ok_or_else(|| {
                                    "window_action `resize` requires `width`".to_string()
                                })? as i32;
                            let height = args["height"]
                                .as_i64()
                                .ok_or_else(|| {
                                    "window_action `resize` requires `height`".to_string()
                                })? as i32;
                            pig_desktop::WindowAction::Resize { width, height }
                        }
                        other => return Err(format!("Unsupported window_action op `{other}`")),
                    };
                    let window_id = args["window_id"].as_str().map(str::to_string);
                    let out = desktop.window_action(window_id, win_action).await?;
                    Ok(ToolEffect::plain(out))
                }
                "snapshot" => {
                    let opts = pig_desktop::SnapshotOptions {
                        window_id: args["window_id"].as_str().map(str::to_string),
                        root_ref: args["root_ref"].as_str().map(str::to_string),
                        interactive_only: args["interactive_only"].as_bool().unwrap_or(false),
                        max_depth: args["max_depth"].as_u64().unwrap_or(10) as usize,
                        max_nodes: args["max_nodes"].as_u64().unwrap_or(500) as usize,
                    };
                    let snap = desktop.snapshot(opts).await?;
                    Ok(ToolEffect::plain(snap.text))
                }
                "find" => {
                    let query = pig_desktop::ElementQuery {
                        role: args["role"].as_str().map(str::to_string),
                        name: args["name"]
                            .as_str()
                            .or_else(|| args["text"].as_str())
                            .map(str::to_string),
                        value: args["value"].as_str().map(str::to_string),
                        automation_id: args["automation_id"].as_str().map(str::to_string),
                        interactive_only: args["interactive_only"].as_bool().unwrap_or(false),
                    };
                    let matches = desktop
                        .find(pig_desktop::FindArgs {
                            window_id: args["window_id"].as_str().map(str::to_string),
                            query,
                            refresh: args["refresh"].as_bool().unwrap_or(false),
                            limit: args["limit"].as_u64().unwrap_or(20) as usize,
                        })
                        .await?;
                    if matches.is_empty() {
                        return Ok(ToolEffect::plain(
                            "No matching accessibility elements found.".to_string(),
                        ));
                    }
                    let mut lines = vec![format!("Matched elements ({}):", matches.len())];
                    for el in matches {
                        lines.push(format_element_line(&el));
                    }
                    Ok(ToolEffect::plain(lines.join("\n")))
                }
                "get_element" => {
                    let ref_id = args["ref"]
                        .as_str()
                        .ok_or_else(|| "Desktop `get_element` requires `ref`".to_string())?;
                    let el = desktop.get_element(ref_id).await?;
                    let json = serde_json::to_string_pretty(&el)
                        .unwrap_or_else(|_| format_element_line(&el));
                    Ok(ToolEffect::plain(json))
                }
                "screenshot" => {
                    let target = if let Some(wid) = args["window_id"].as_str() {
                        pig_desktop::CaptureTarget::Window(wid.to_string())
                    } else if let Some(region) = args.get("region").and_then(|v| v.as_object()) {
                        let x = region
                            .get("x")
                            .and_then(|v| v.as_i64())
                            .ok_or_else(|| "region.x must be an integer".to_string())?
                            as i32;
                        let y = region
                            .get("y")
                            .and_then(|v| v.as_i64())
                            .ok_or_else(|| "region.y must be an integer".to_string())?
                            as i32;
                        let width = region
                            .get("width")
                            .and_then(|v| v.as_i64())
                            .ok_or_else(|| "region.width must be an integer".to_string())?
                            as i32;
                        let height = region
                            .get("height")
                            .and_then(|v| v.as_i64())
                            .ok_or_else(|| "region.height must be an integer".to_string())?
                            as i32;
                        pig_desktop::CaptureTarget::Region(pig_desktop::Rect {
                            x,
                            y,
                            width,
                            height,
                        })
                    } else if let Some(mon) = args["monitor"].as_u64() {
                        pig_desktop::CaptureTarget::Monitor(mon as usize)
                    } else {
                        pig_desktop::CaptureTarget::PrimaryMonitor
                    };
                    let annotate = args["annotate"].as_bool().unwrap_or(false);
                    let shot = desktop.screenshot(target, annotate).await?;
                    let decoded = image::load_from_memory(&shot.png_bytes)
                        .map_err(|e| format!("Failed to decode desktop screenshot: {e}"))?;
                    let compressed = encode_image_for_model(decoded, "image/png")
                        .map_err(|e| format!("Failed to encode desktop screenshot: {e}"))?;
                    let width = compressed.width;
                    let height = compressed.height;
                    let media_type = compressed.media_type.clone();
                    let data_base64 = base64_encode(&compressed.bytes);
                    let mut output = format!(
                        "Captured desktop screenshot ({width}x{height} {media_type}) of {}.\nCoordinate space: image pixels 0..{width} x 0..{height} (mapped to screen origin ({:.0},{:.0}) size {:.0}x{:.0}).",
                        shot.description,
                        shot.transform.origin_x,
                        shot.transform.origin_y,
                        shot.transform.screen_width,
                        shot.transform.screen_height
                    );
                    if shot.annotated_refs > 0 {
                        output.push_str(&format!(
                            "\nSet-of-Mark overlay drawn for {} refs (badge N = @dN).",
                            shot.annotated_refs
                        ));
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
                "click" => {
                    let click_args = pig_desktop::ClickArgs {
                        ref_id: args["ref"].as_str().map(str::to_string),
                        window_id: args["window_id"].as_str().map(str::to_string),
                        x: args["x"].as_f64(),
                        y: args["y"].as_f64(),
                        coord_mode: parse_coord_mode(args["coord_mode"].as_str()),
                        button: parse_mouse_button(args["button"].as_str()),
                        count: args["count"].as_u64().unwrap_or(1).clamp(1, 3) as u8,
                        background: args["background"].as_bool().unwrap_or(false),
                    };
                    let out = desktop.click(click_args).await?;
                    Ok(ToolEffect::plain(out))
                }
                "select" => {
                    let ref_id = args["ref"]
                        .as_str()
                        .ok_or_else(|| "Desktop `select` requires `ref`".to_string())?;
                    let option = args["option"]
                        .as_str()
                        .or_else(|| args["value"].as_str())
                        .map(str::to_string);
                    let out = desktop.select_option(ref_id, option).await?;
                    Ok(ToolEffect::plain(out))
                }
                "check" | "uncheck" => {
                    let ref_id = args["ref"]
                        .as_str()
                        .ok_or_else(|| format!("Desktop `{action}` requires `ref`"))?;
                    let out = desktop.set_checked(ref_id, action == "check").await?;
                    Ok(ToolEffect::plain(out))
                }
                "expand" | "collapse" => {
                    let ref_id = args["ref"]
                        .as_str()
                        .ok_or_else(|| format!("Desktop `{action}` requires `ref`"))?;
                    let out = desktop.set_expanded(ref_id, action == "expand").await?;
                    Ok(ToolEffect::plain(out))
                }
                "scroll_to" => {
                    let ref_id = args["ref"]
                        .as_str()
                        .ok_or_else(|| "Desktop `scroll_to` requires `ref`".to_string())?;
                    let out = desktop.scroll_to(ref_id).await?;
                    Ok(ToolEffect::plain(out))
                }
                "hover" => {
                    let x = args["x"]
                        .as_f64()
                        .ok_or_else(|| "Desktop `hover` requires numeric `x`".to_string())?;
                    let y = args["y"]
                        .as_f64()
                        .ok_or_else(|| "Desktop `hover` requires numeric `y`".to_string())?;
                    let out = desktop
                        .hover(x, y, parse_coord_mode(args["coord_mode"].as_str()))
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "drag" => {
                    let x1 = args["x1"]
                        .as_f64()
                        .ok_or_else(|| "Desktop `drag` requires numeric `x1`".to_string())?;
                    let y1 = args["y1"]
                        .as_f64()
                        .ok_or_else(|| "Desktop `drag` requires numeric `y1`".to_string())?;
                    let x2 = args["x2"]
                        .as_f64()
                        .ok_or_else(|| "Desktop `drag` requires numeric `x2`".to_string())?;
                    let y2 = args["y2"]
                        .as_f64()
                        .ok_or_else(|| "Desktop `drag` requires numeric `y2`".to_string())?;
                    let out = desktop
                        .drag(pig_desktop::DragArgs {
                            x1,
                            y1,
                            x2,
                            y2,
                            coord_mode: parse_coord_mode(args["coord_mode"].as_str()),
                            button: parse_mouse_button(args["button"].as_str()),
                            duration_ms: args["duration_ms"].as_u64().unwrap_or(300),
                        })
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "type" => {
                    let text = args["text"]
                        .as_str()
                        .ok_or_else(|| "Desktop `type` requires `text`".to_string())?
                        .to_string();
                    let out = desktop
                        .type_text(pig_desktop::TypeArgs {
                            ref_id: args["ref"].as_str().map(str::to_string),
                            x: args["x"].as_f64(),
                            y: args["y"].as_f64(),
                            coord_mode: parse_coord_mode(args["coord_mode"].as_str()),
                            text,
                            clear: args["clear"].as_bool().unwrap_or(false),
                            submit: args["submit"].as_bool().unwrap_or(false),
                            paste: args["paste"].as_bool().unwrap_or(false),
                        })
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "press" => {
                    let mut keys = Vec::new();
                    if let Some(arr) = args["keys"].as_array() {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                keys.push(s.to_string());
                            }
                        }
                    }
                    if keys.is_empty()
                        && let Some(k) = args["key"].as_str()
                    {
                        keys.push(k.to_string());
                    }
                    let out = desktop.press_keys(keys).await?;
                    Ok(ToolEffect::plain(out))
                }
                "scroll" => {
                    let direction = match args["direction"].as_str().unwrap_or("down") {
                        "up" => pig_desktop::ScrollDirection::Up,
                        "left" => pig_desktop::ScrollDirection::Left,
                        "right" => pig_desktop::ScrollDirection::Right,
                        _ => pig_desktop::ScrollDirection::Down,
                    };
                    let out = desktop
                        .scroll(pig_desktop::ScrollArgs {
                            ref_id: args["ref"].as_str().map(str::to_string),
                            x: args["x"].as_f64(),
                            y: args["y"].as_f64(),
                            coord_mode: parse_coord_mode(args["coord_mode"].as_str()),
                            direction,
                            amount: args["amount"].as_i64().unwrap_or(3) as i32,
                        })
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                "clipboard_read" => {
                    let text = desktop.clipboard_read().await?;
                    Ok(ToolEffect::plain(if text.is_empty() {
                        "(clipboard is empty)".to_string()
                    } else {
                        text
                    }))
                }
                "clipboard_write" => {
                    let text = args["text"]
                        .as_str()
                        .ok_or_else(|| "Desktop `clipboard_write` requires `text`".to_string())?
                        .to_string();
                    let out = desktop.clipboard_write(text).await?;
                    Ok(ToolEffect::plain(out))
                }
                "wait" => {
                    let ms = args["ms"]
                        .as_u64()
                        .or_else(|| args["timeout_ms"].as_u64())
                        .unwrap_or(500);
                    let out = desktop.wait(ms).await?;
                    Ok(ToolEffect::plain(out))
                }
                "wait_for" => {
                    let query = pig_desktop::ElementQuery {
                        role: args["role"].as_str().map(str::to_string),
                        name: args["name"]
                            .as_str()
                            .or_else(|| args["text"].as_str())
                            .map(str::to_string),
                        value: args["value"].as_str().map(str::to_string),
                        automation_id: args["automation_id"].as_str().map(str::to_string),
                        interactive_only: args["interactive_only"].as_bool().unwrap_or(false),
                    };
                    let out = desktop
                        .wait_for(pig_desktop::WaitForArgs {
                            window_id: args["window_id"].as_str().map(str::to_string),
                            window_app: args["app"].as_str().map(str::to_string),
                            window_title: args["title"].as_str().map(str::to_string),
                            query,
                            gone: args["gone"].as_bool().unwrap_or(false),
                            timeout_ms: args["timeout_ms"].as_u64().unwrap_or(5000),
                            interval_ms: args["interval_ms"].as_u64().unwrap_or(250),
                        })
                        .await?;
                    Ok(ToolEffect::plain(out))
                }
                other => Err(format!("Unsupported Desktop action `{other}`")),
            }
        })
    }
}

fn format_element_line(el: &pig_desktop::ElementInfo) -> String {
    let mut line = format!(
        "- {} {} \"{}\" [{},{} {}x{}]",
        el.ref_id, el.role, el.name, el.bounds.x, el.bounds.y, el.bounds.width, el.bounds.height
    );
    if let Some(val) = &el.value {
        line.push_str(&format!(" value=\"{val}\""));
    }
    if let Some(state) = &el.toggle_state {
        line.push_str(&format!(" ({state})"));
    }
    if let Some(exp) = el.expanded {
        line.push_str(if exp { " (expanded)" } else { " (collapsed)" });
    }
    if el.selected == Some(true) {
        line.push_str(" (selected)");
    }
    if !el.enabled {
        line.push_str(" (disabled)");
    }
    line
}

fn parse_coord_mode(raw: Option<&str>) -> pig_desktop::CoordMode {
    match raw {
        Some("screen") => pig_desktop::CoordMode::Screen,
        _ => pig_desktop::CoordMode::Image,
    }
}

fn parse_mouse_button(raw: Option<&str>) -> pig_desktop::MouseButton {
    match raw {
        Some("right") => pig_desktop::MouseButton::Right,
        Some("middle") => pig_desktop::MouseButton::Middle,
        _ => pig_desktop::MouseButton::Left,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_readonly_call_classification() {
        let mk = |action: &str| ToolCall {
            id: "c1".into(),
            name: DESKTOP_TOOL.into(),
            arguments: serde_json::json!({ "action": action }).to_string(),
        };
        assert!(is_desktop_readonly_call(&mk("status")));
        assert!(is_desktop_readonly_call(&mk("list_windows")));
        assert!(is_desktop_readonly_call(&mk("snapshot")));
        assert!(is_desktop_readonly_call(&mk("find")));
        assert!(is_desktop_readonly_call(&mk("get_element")));
        assert!(is_desktop_readonly_call(&mk("screenshot")));
        assert!(is_desktop_readonly_call(&mk("wait")));
        assert!(is_desktop_readonly_call(&mk("wait_for")));
        assert!(!is_desktop_readonly_call(&mk("launch_app")));
        assert!(!is_desktop_readonly_call(&mk("window_action")));
        assert!(!is_desktop_readonly_call(&mk("click")));
        assert!(!is_desktop_readonly_call(&mk("select")));
        assert!(!is_desktop_readonly_call(&mk("check")));
        assert!(!is_desktop_readonly_call(&mk("uncheck")));
        assert!(!is_desktop_readonly_call(&mk("expand")));
        assert!(!is_desktop_readonly_call(&mk("collapse")));
        assert!(!is_desktop_readonly_call(&mk("scroll_to")));
        assert!(!is_desktop_readonly_call(&mk("type")));
        assert!(!is_desktop_readonly_call(&mk("press")));
        assert!(!is_desktop_readonly_call(&mk("focus_window")));
        assert!(!is_desktop_readonly_call(&mk("clipboard_write")));
        assert!(!is_desktop_readonly_call(&mk("clipboard_read")));
    }

    #[test]
    fn desktop_tool_schema_and_config_conversion() {
        let tool = DesktopTool;
        assert_eq!(tool.name(), "Desktop");
        assert!(!tool.read_only());
        let schema = tool.schema();
        assert_eq!(schema["function"]["name"], "Desktop");

        let cfg = desktop_config_from_protocol(&pig_protocol::DesktopConfig {
            enabled: true,
            denied_apps: vec!["slack".into()],
            allowed_apps: vec!["notepad".into()],
            max_screenshot_edge: 100,
        });
        assert!(cfg.enabled);
        assert_eq!(cfg.denied_apps, vec!["slack"]);
        assert_eq!(cfg.allowed_apps, vec!["notepad"]);
        assert_eq!(cfg.max_screenshot_edge, 256);
    }
}
