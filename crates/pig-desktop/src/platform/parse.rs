#![allow(dead_code)]

use crate::platform::{MonitorInfo, Rect, WindowInfo};

/// Normalize macOS Accessibility (`AX*`) role/subrole names into Pig Desktop's canonical role vocabulary.
pub(crate) fn normalize_macos_role(role: &str, subrole: Option<&str>) -> (&'static str, bool) {
    if let Some(sr) = subrole {
        match sr {
            "AXSearchField" | "AXSecureTextField" => return ("edit", true),
            "AXCloseButton" | "AXMinimizeButton" | "AXFullScreenButton" | "AXZoomButton" => {
                return ("button", true);
            }
            "AXTabButton" => return ("tab_item", true),
            "AXSwitch" => return ("checkbox", true),
            "AXDialog" | "AXSystemDialog" | "AXSheet" => return ("dialog", false),
            _ => {}
        }
    }
    match role {
        "AXButton" | "AXPopUpButton" | "AXMenuButton" => ("button", true),
        "AXTextField" | "AXTextArea" => ("edit", true),
        "AXComboBox" => ("combobox", true),
        "AXCheckBox" => ("checkbox", true),
        "AXRadioButton" => ("radio_button", true),
        "AXLink" => ("hyperlink", true),
        "AXMenuItem" | "AXMenuBarItem" => ("menu_item", true),
        "AXTab" | "AXTabButton" => ("tab_item", true),
        "AXRow" | "AXOutlineRow" | "AXCell" => ("list_item", true),
        "AXSlider" => ("slider", true),
        "AXIncrementor" => ("spinner", true),
        "AXDisclosureTriangle" => ("toggle_button", true),
        "AXWindow" => ("window", false),
        "AXSheet" | "AXDrawer" => ("dialog", false),
        "AXWebArea" | "AXScrollArea" => ("document", false),
        "AXMenu" => ("menu", false),
        "AXMenuBar" => ("menu_bar", false),
        "AXToolbar" => ("toolbar", false),
        "AXTabGroup" => ("tab", false),
        "AXList" => ("list", false),
        "AXOutline" => ("tree", false),
        "AXTable" => ("table", false),
        "AXStaticText" => ("text", false),
        "AXHeading" => ("heading", false),
        _ => ("group", false),
    }
}

/// Normalize Linux AT-SPI2 role names (`GetRoleName`) into Pig Desktop's canonical role vocabulary.
pub(crate) fn normalize_atspi_role(role_name: &str) -> (&'static str, bool) {
    match role_name.trim().to_ascii_lowercase().as_str() {
        "push button" | "button" | "menu button" | "split button" => ("button", true),
        "toggle button" | "switch" => ("toggle_button", true),
        "text" | "entry" | "password text" | "editbar" | "document text" => ("edit", true),
        "combo box" | "combobox" => ("combobox", true),
        "check box" | "check menu item" => ("checkbox", true),
        "radio button" | "radio menu item" => ("radio_button", true),
        "link" | "hyperlink" => ("hyperlink", true),
        "menu item" => ("menu_item", true),
        "page tab" => ("tab_item", true),
        "list item" => ("list_item", true),
        "tree item" | "table cell" | "table row" => ("tree_item", true),
        "slider" => ("slider", true),
        "spin button" => ("spinner", true),
        "frame" | "window" | "application" => ("window", false),
        "dialog" | "alert" | "file chooser" | "color chooser" => ("dialog", false),
        "document web" | "document frame" | "scroll pane" => ("document", false),
        "menu" | "popup menu" => ("menu", false),
        "menu bar" => ("menu_bar", false),
        "tool bar" => ("toolbar", false),
        "page tab list" => ("tab", false),
        "list" | "list box" => ("list", false),
        "tree" | "tree table" => ("tree", false),
        "table" => ("table", false),
        "label" | "static" | "paragraph" => ("text", false),
        "heading" => ("heading", false),
        "status bar" => ("status_bar", false),
        _ => ("group", false),
    }
}

/// Parse `xrandr --query` stdout into [`MonitorInfo`] list.
pub(crate) fn parse_xrandr_monitors(output: &str) -> Vec<MonitorInfo> {
    let mut monitors = Vec::new();
    for line in output.lines() {
        if !line.contains(" connected") {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(name) = tokens.first() else {
            continue;
        };
        let primary = tokens.iter().any(|&t| t == "primary");
        let geom = tokens.iter().find(|t| {
            let Some((wh, xy)) = t.split_once('+') else {
                return false;
            };
            wh.contains('x') && xy.contains('+')
        });
        let Some(geom) = geom else {
            continue;
        };
        let Some((wh, xy)) = geom.split_once('+') else {
            continue;
        };
        let Some((w_s, h_s)) = wh.split_once('x') else {
            continue;
        };
        let Some((x_s, y_s)) = xy.split_once('+') else {
            continue;
        };
        let (Ok(width), Ok(height), Ok(x), Ok(y)) = (
            w_s.parse::<u32>(),
            h_s.parse::<u32>(),
            x_s.parse::<i32>(),
            y_s.parse::<i32>(),
        ) else {
            continue;
        };
        monitors.push(MonitorInfo {
            index: monitors.len(),
            name: (*name).to_string(),
            x,
            y,
            width,
            height,
            scale_factor: 1.0,
            primary,
        });
    }
    if !monitors.is_empty() && !monitors.iter().any(|m| m.primary) {
        monitors[0].primary = true;
    }
    monitors
}

/// Parse `wmctrl -lpG` stdout into [`WindowInfo`] list.
/// Format: `<wid> <desktop> <pid> <x> <y> <w> <h> <host> <title...>`
pub(crate) fn parse_wmctrl_windows<F>(
    output: &str,
    active_wid: Option<u64>,
    mut resolve_app: F,
) -> Vec<WindowInfo>
where
    F: FnMut(u32) -> String,
{
    let mut out = Vec::new();
    for line in output.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 8 {
            continue;
        }
        let raw_wid = parts[0];
        let parsed_wid = raw_wid
            .strip_prefix("0x")
            .or_else(|| raw_wid.strip_prefix("0X"))
            .and_then(|hex| u64::from_str_radix(hex, 16).ok())
            .or_else(|| raw_wid.parse::<u64>().ok());
        let desktop = parts[1].parse::<i32>().unwrap_or(0);
        if desktop < -1 {
            continue;
        }
        let pid = parts[2].parse::<u32>().unwrap_or(0);
        let x = parts[3].parse::<i32>().unwrap_or(0);
        let y = parts[4].parse::<i32>().unwrap_or(0);
        let width = parts[5].parse::<i32>().unwrap_or(0);
        let height = parts[6].parse::<i32>().unwrap_or(0);
        if width < 32 || height < 24 {
            continue;
        }
        let title = if parts.len() > 8 {
            parts[8..].join(" ")
        } else {
            String::new()
        };
        let app = resolve_app(pid);
        let focused = active_wid.is_some() && parsed_wid == active_wid;
        let id = parsed_wid
            .map(|v| format!("0x{v:08x}"))
            .unwrap_or_else(|| raw_wid.to_string());
        out.push(WindowInfo {
            id,
            title,
            app,
            pid,
            bounds: Rect {
                x,
                y,
                width,
                height,
            },
            focused,
        });
    }
    out
}

/// Parse `hyprctl monitors -j` JSON into [`MonitorInfo`] list.
pub(crate) fn parse_hyprctl_monitors(json_str: &str) -> Vec<MonitorInfo> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, item) in arr.iter().enumerate() {
        let name = item["name"]
            .as_str()
            .unwrap_or("Monitor")
            .to_string();
        let x = item["x"].as_i64().unwrap_or(0) as i32;
        let y = item["y"].as_i64().unwrap_or(0) as i32;
        let width = item["width"].as_u64().unwrap_or(0) as u32;
        let height = item["height"].as_u64().unwrap_or(0) as u32;
        let scale_factor = item["scale"].as_f64().unwrap_or(1.0);
        let primary = item["focused"].as_bool().unwrap_or(idx == 0);
        if width > 0 && height > 0 {
            out.push(MonitorInfo {
                index: out.len(),
                name,
                x,
                y,
                width,
                height,
                scale_factor,
                primary,
            });
        }
    }
    if !out.is_empty() && !out.iter().any(|m| m.primary) {
        out[0].primary = true;
    }
    out
}

/// Parse `hyprctl clients -j` JSON into [`WindowInfo`] list.
pub(crate) fn parse_hyprctl_clients(json_str: &str) -> Vec<WindowInfo> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if item["hidden"].as_bool().unwrap_or(false) {
            continue;
        }
        let id = item["address"].as_str().unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let title = item["title"].as_str().unwrap_or("").to_string();
        let app = item["class"]
            .as_str()
            .or_else(|| item["initialClass"].as_str())
            .unwrap_or("")
            .to_string();
        let pid = item["pid"].as_u64().unwrap_or(0) as u32;
        let at = item["at"].as_array();
        let size = item["size"].as_array();
        let x = at.and_then(|a| a.first()).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let y = at.and_then(|a| a.get(1)).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let width = size.and_then(|a| a.first()).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let height = size.and_then(|a| a.get(1)).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        if width < 32 || height < 24 {
            continue;
        }
        let focused = item["focusHistoryID"].as_i64() == Some(0);
        out.push(WindowInfo {
            id,
            title,
            app,
            pid,
            bounds: Rect {
                x,
                y,
                width,
                height,
            },
            focused,
        });
    }
    out
}

/// Parse `swaymsg -t get_outputs` JSON into [`MonitorInfo`] list.
pub(crate) fn parse_sway_outputs(json_str: &str) -> Vec<MonitorInfo> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return Vec::new();
    };
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if !item["active"].as_bool().unwrap_or(true) {
            continue;
        }
        let rect = &item["rect"];
        let width = rect["width"].as_u64().unwrap_or(0) as u32;
        let height = rect["height"].as_u64().unwrap_or(0) as u32;
        if width == 0 || height == 0 {
            continue;
        }
        out.push(MonitorInfo {
            index: out.len(),
            name: item["name"].as_str().unwrap_or("Output").to_string(),
            x: rect["x"].as_i64().unwrap_or(0) as i32,
            y: rect["y"].as_i64().unwrap_or(0) as i32,
            width,
            height,
            scale_factor: item["scale"].as_f64().unwrap_or(1.0),
            primary: item["focused"].as_bool().unwrap_or(out.is_empty()),
        });
    }
    if !out.is_empty() && !out.iter().any(|m| m.primary) {
        out[0].primary = true;
    }
    out
}

/// Parse `swaymsg -t get_tree` JSON recursively into [`WindowInfo`] list.
pub(crate) fn parse_sway_tree_windows(json_str: &str) -> Vec<WindowInfo> {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    fn walk(node: &serde_json::Value, out: &mut Vec<WindowInfo>) {
        let node_type = node["type"].as_str().unwrap_or("");
        let pid = node["pid"].as_u64().unwrap_or(0) as u32;
        if matches!(node_type, "con" | "floating_con") && pid > 0 {
            let rect = &node["rect"];
            let width = rect["width"].as_i64().unwrap_or(0) as i32;
            let height = rect["height"].as_i64().unwrap_or(0) as i32;
            if width >= 32 && height >= 24 {
                let id = node["id"].as_i64().map(|v| format!("sway:{v}")).unwrap_or_default();
                let title = node["name"].as_str().unwrap_or("").to_string();
                let app = node["app_id"]
                    .as_str()
                    .or_else(|| node["window_properties"]["class"].as_str())
                    .unwrap_or("")
                    .to_string();
                if !id.is_empty() && (!title.is_empty() || !app.is_empty()) {
                    out.push(WindowInfo {
                        id,
                        title,
                        app,
                        pid,
                        bounds: Rect {
                            x: rect["x"].as_i64().unwrap_or(0) as i32,
                            y: rect["y"].as_i64().unwrap_or(0) as i32,
                            width,
                            height,
                        },
                        focused: node["focused"].as_bool().unwrap_or(false),
                    });
                }
            }
        }
        for key in ["nodes", "floating_nodes"] {
            if let Some(children) = node[key].as_array() {
                for child in children {
                    walk(child, out);
                }
            }
        }
    }
    walk(&root, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_macos_and_linux_roles_consistently() {
        assert_eq!(normalize_macos_role("AXButton", None), ("button", true));
        assert_eq!(
            normalize_macos_role("AXTextField", Some("AXSearchField")),
            ("edit", true)
        );
        assert_eq!(normalize_macos_role("AXCheckBox", None), ("checkbox", true));
        assert_eq!(normalize_atspi_role("push button"), ("button", true));
        assert_eq!(normalize_atspi_role("check box"), ("checkbox", true));
        assert_eq!(normalize_atspi_role("page tab"), ("tab_item", true));
        assert_eq!(normalize_atspi_role("entry"), ("edit", true));
    }

    #[test]
    fn parses_xrandr_and_wmctrl_outputs() {
        let xrandr = "\
Screen 0: minimum 320 x 200, current 3840 x 1080
DP-1 connected primary 1920x1080+0+0 (normal left inverted right) 527mm x 296mm
HDMI-1 connected 1920x1080+1920+0 (normal left inverted right) 527mm x 296mm
DP-2 disconnected
";
        let mons = parse_xrandr_monitors(xrandr);
        assert_eq!(mons.len(), 2);
        assert!(mons[0].primary);
        assert_eq!(mons[0].width, 1920);
        assert_eq!(mons[1].x, 1920);

        let wmctrl = "\
0x03a00007  0 4210   100  120  1280 800  host Visual Studio Code
0x04200003  0 5100   20   40   600  400  host Terminal
";
        let wins = parse_wmctrl_windows(wmctrl, Some(0x03a00007), |pid| format!("proc-{pid}"));
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].id, "0x03a00007");
        assert_eq!(wins[0].title, "Visual Studio Code");
        assert_eq!(wins[0].app, "proc-4210");
        assert!(wins[0].focused);
        assert!(!wins[1].focused);
    }

    #[test]
    fn parses_hyprctl_and_sway_json() {
        let hypr = r#"[{"address":"0x123","title":"Firefox","class":"firefox","pid":888,"at":[10,20],"size":[1200,800],"hidden":false,"focusHistoryID":0}]"#;
        let wins = parse_hyprctl_clients(hypr);
        assert_eq!(wins.len(), 1);
        assert_eq!(wins[0].app, "firefox");
        assert!(wins[0].focused);

        let sway = r#"{"type":"root","nodes":[{"type":"con","id":42,"name":"Alacritty","app_id":"Alacritty","pid":777,"focused":true,"rect":{"x":0,"y":0,"width":800,"height":600}}]}"#;
        let swins = parse_sway_tree_windows(sway);
        assert_eq!(swins.len(), 1);
        assert_eq!(swins[0].id, "sway:42");
        assert_eq!(swins[0].app, "Alacritty");
    }
}
