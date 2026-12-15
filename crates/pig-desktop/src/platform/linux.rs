use std::path::Path;
use std::process::{Command, Stdio};

use zbus::blocking::{Connection, Proxy, connection::Builder};
use zbus::zvariant::OwnedObjectPath;

use super::parse::{
    normalize_atspi_role, parse_hyprctl_clients, parse_hyprctl_monitors, parse_sway_outputs,
    parse_sway_tree_windows, parse_wmctrl_windows, parse_xrandr_monitors,
};
use super::{A11yNode, MonitorInfo, PermissionDiagnostics, PlatformAdapter, Rect, WindowAction, WindowInfo};

pub(super) struct LinuxAdapter;

// AT-SPI2 StateType bit indices (freedesktop.org at-spi2-core).
const ATSPI_STATE_ACTIVE: u32 = 1;
const ATSPI_STATE_CHECKED: u32 = 4;
const ATSPI_STATE_ENABLED: u32 = 10;
const ATSPI_STATE_EXPANDED: u32 = 11;
const ATSPI_STATE_EXPANDABLE: u32 = 12;
const ATSPI_STATE_SELECTED: u32 = 24;
const ATSPI_STATE_SENSITIVE: u32 = 26;
const ATSPI_STATE_SHOWING: u32 = 28;
const ATSPI_STATE_VISIBLE: u32 = 31;

pub(crate) fn is_wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE")
        .map(|v| v.eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

pub(crate) fn cmd_exists(bin: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {bin} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn proc_comm(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub(crate) fn list_monitors_linux() -> Vec<MonitorInfo> {
    if is_wayland() {
        if let Some(json) = run_stdout("hyprctl", &["monitors", "-j"]) {
            let mons = parse_hyprctl_monitors(&json);
            if !mons.is_empty() {
                return mons;
            }
        }
        if let Some(json) = run_stdout("swaymsg", &["-t", "get_outputs"]) {
            let mons = parse_sway_outputs(&json);
            if !mons.is_empty() {
                return mons;
            }
        }
    }
    if let Some(out) = run_stdout("xrandr", &["--query"]) {
        let mons = parse_xrandr_monitors(&out);
        if !mons.is_empty() {
            return mons;
        }
    }
    Vec::new()
}

// ---------------------------------------------------------------------------
// Native AT-SPI2 D-Bus helpers (pure Rust via `zbus::blocking`)
// ---------------------------------------------------------------------------

fn connect_atspi() -> Result<Connection, String> {
    if let Ok(addr) = std::env::var("AT_SPI_BUS_ADDRESS") {
        let trimmed = addr.trim();
        if !trimmed.is_empty() {
            if let Ok(builder) = Builder::address(trimmed) {
                if let Ok(conn) = builder.build() {
                    return Ok(conn);
                }
            }
        }
    }
    let session = Connection::session()
        .map_err(|e| format!("Failed to connect to D-Bus session bus: {e}"))?;
    let bus = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
        .map_err(|e| format!("Failed to open org.a11y.Bus proxy: {e}"))?;
    let address: String = bus
        .call("GetAddress", &())
        .map_err(|e| format!("AT-SPI2 org.a11y.Bus.GetAddress failed (is at-spi2-core running?): {e}"))?;
    let trimmed = address.trim();
    if trimmed.is_empty() {
        return Err("AT-SPI2 returned an empty accessibility bus address".to_string());
    }
    Builder::address(trimmed)
        .map_err(|e| format!("Invalid AT-SPI2 bus address `{trimmed}`: {e}"))?
        .build()
        .map_err(|e| format!("Failed to connect to AT-SPI2 bus: {e}"))
}

fn atspi_state_has(bits: &[u32], state: u32) -> bool {
    let word = (state / 32) as usize;
    let bit = state % 32;
    bits.get(word).is_some_and(|w| (w & (1u32 << bit)) != 0)
}

fn atspi_proxy<'a>(
    conn: &'a Connection,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
) -> Option<Proxy<'a>> {
    Proxy::new(conn, dest, path, iface).ok()
}

fn atspi_children(conn: &Connection, dest: &str, path: &str) -> Vec<(String, String)> {
    let Some(acc) = atspi_proxy(conn, dest, path, "org.a11y.atspi.Accessible") else {
        return Vec::new();
    };
    let count: i32 = acc.get_property("ChildCount").unwrap_or(0).clamp(0, 256);
    let mut out = Vec::with_capacity(count as usize);
    for idx in 0..count {
        if let Ok((child_dest, child_path)) =
            acc.call::<_, _, (String, OwnedObjectPath)>("GetChildAtIndex", &(idx,))
        {
            let resolved_dest = if child_dest.is_empty() {
                dest.to_string()
            } else {
                child_dest
            };
            let p = child_path.as_str().to_string();
            if !p.is_empty() && p != "/org/a11y/atspi/null" {
                out.push((resolved_dest, p));
            }
        }
    }
    out
}

fn atspi_extents(conn: &Connection, dest: &str, path: &str) -> Rect {
    let Some(comp) = atspi_proxy(conn, dest, path, "org.a11y.atspi.Component") else {
        return Rect::default();
    };
    // coord_type 0 = ATSPI_COORD_TYPE_SCREEN
    match comp.call::<_, _, (i32, i32, i32, i32)>("GetExtents", &(0u32,)) {
        Ok((x, y, w, h)) => Rect {
            x,
            y,
            width: w.max(0),
            height: h.max(0),
        },
        Err(_) => Rect::default(),
    }
}

fn atspi_states(conn: &Connection, dest: &str, path: &str) -> Vec<u32> {
    let Some(acc) = atspi_proxy(conn, dest, path, "org.a11y.atspi.Accessible") else {
        return Vec::new();
    };
    acc.call::<_, _, Vec<u32>>("GetState", &())
        .unwrap_or_default()
}

fn atspi_name(conn: &Connection, dest: &str, path: &str) -> String {
    let Some(acc) = atspi_proxy(conn, dest, path, "org.a11y.atspi.Accessible") else {
        return String::new();
    };
    acc.get_property::<String>("Name").unwrap_or_default()
}

fn atspi_role_name(conn: &Connection, dest: &str, path: &str) -> String {
    let Some(acc) = atspi_proxy(conn, dest, path, "org.a11y.atspi.Accessible") else {
        return String::new();
    };
    acc.call::<_, _, String>("GetRoleName", &())
        .unwrap_or_default()
}

fn atspi_text_value(conn: &Connection, dest: &str, path: &str) -> Option<String> {
    let txt = atspi_proxy(conn, dest, path, "org.a11y.atspi.Text")?;
    let count: i32 = txt.get_property("CharacterCount").ok()?;
    if count <= 0 {
        return None;
    }
    let end = count.min(256);
    txt.call::<_, _, String>("GetText", &(0i32, end))
        .ok()
        .filter(|s| !s.is_empty())
}

fn atspi_app_pid(conn: &Connection, dest: &str) -> u32 {
    let Some(dbus) = atspi_proxy(
        conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    ) else {
        return 0;
    };
    dbus.call::<_, _, u32>("GetConnectionUnixProcessID", &(dest,))
        .unwrap_or(0)
}

#[derive(Clone, Debug)]
struct AtspiWindowTarget {
    info: WindowInfo,
    dest: String,
    path: String,
}

fn list_atspi_windows(conn: &Connection) -> Vec<AtspiWindowTarget> {
    let mut out = Vec::new();
    let apps = atspi_children(
        conn,
        "org.a11y.atspi.Registry",
        "/org/a11y/atspi/accessible/root",
    );
    for (app_idx, (app_dest, app_path)) in apps.into_iter().enumerate() {
        let app_name = atspi_name(conn, &app_dest, &app_path);
        let pid = atspi_app_pid(conn, &app_dest);
        let effective_app = if !app_name.is_empty() {
            app_name
        } else {
            proc_comm(pid)
        };
        let frames = atspi_children(conn, &app_dest, &app_path);
        for (win_idx, (win_dest, win_path)) in frames.into_iter().enumerate() {
            let states = atspi_states(conn, &win_dest, &win_path);
            let visible = atspi_state_has(&states, ATSPI_STATE_SHOWING)
                || atspi_state_has(&states, ATSPI_STATE_VISIBLE);
            let bounds = atspi_extents(conn, &win_dest, &win_path);
            if !visible || bounds.width < 32 || bounds.height < 24 {
                continue;
            }
            let title = atspi_name(conn, &win_dest, &win_path);
            let focused = atspi_state_has(&states, ATSPI_STATE_ACTIVE);
            let id = format!("atspi:{app_idx}:{win_idx}");
            out.push(AtspiWindowTarget {
                info: WindowInfo {
                    id,
                    title,
                    app: effective_app.clone(),
                    pid,
                    bounds,
                    focused,
                },
                dest: win_dest,
                path: win_path,
            });
        }
    }
    out
}

fn resolve_atspi_window(
    conn: &Connection,
    requested: Option<&WindowInfo>,
    raw_window_id: Option<&str>,
) -> Result<AtspiWindowTarget, String> {
    let candidates = list_atspi_windows(conn);
    if candidates.is_empty() {
        return Err(
            "No accessible windows found on AT-SPI2 bus (enable desktop accessibility / `GTK_MODULES=gail:atk-bridge`)."
                .to_string(),
        );
    }
    if let Some(wid) = raw_window_id {
        if let Some(exact) = candidates.iter().find(|c| c.info.id == wid) {
            return Ok(exact.clone());
        }
    }
    if let Some(req) = requested {
        let mut best: Option<(i64, AtspiWindowTarget)> = None;
        for cand in &candidates {
            let mut score = 0i64;
            if req.pid != 0 && cand.info.pid == req.pid {
                score += 8_000;
            }
            if !req.title.is_empty() && cand.info.title == req.title {
                score += 10_000;
            } else if !req.title.is_empty()
                && cand
                    .info
                    .title
                    .to_ascii_lowercase()
                    .contains(&req.title.to_ascii_lowercase())
            {
                score += 3_000;
            }
            if !req.app.is_empty()
                && cand
                    .info
                    .app
                    .to_ascii_lowercase()
                    .contains(&req.app.to_ascii_lowercase())
            {
                score += 2_000;
            }
            if cand.info.focused && req.focused {
                score += 500;
            }
            if best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, cand.clone()));
            }
        }
        if let Some((score, win)) = best {
            if score > 0 {
                return Ok(win);
            }
        }
    }
    if let Some(active) = candidates.iter().find(|c| c.info.focused) {
        return Ok(active.clone());
    }
    Ok(candidates.into_iter().next().unwrap())
}

fn descend_atspi_path(
    conn: &Connection,
    root_dest: &str,
    root_path: &str,
    runtime_id: &[i32],
) -> Option<(String, String)> {
    let mut cur_dest = root_dest.to_string();
    let mut cur_path = root_path.to_string();
    for &idx in runtime_id {
        if idx < 0 {
            return None;
        }
        let (next_dest, next_path) = {
            let acc = atspi_proxy(conn, &cur_dest, &cur_path, "org.a11y.atspi.Accessible")?;
            acc.call::<_, _, (String, OwnedObjectPath)>("GetChildAtIndex", &(idx,))
                .ok()?
        };
        if !next_dest.is_empty() {
            cur_dest = next_dest;
        }
        let np = next_path.as_str().to_string();
        if np.is_empty() || np == "/org/a11y/atspi/null" {
            return None;
        }
        cur_path = np;
    }
    Some((cur_dest, cur_path))
}

fn read_atspi_node(
    conn: &Connection,
    dest: &str,
    path: &str,
    index_path: &mut Vec<i32>,
    depth: usize,
    max_depth: usize,
    remaining: &mut usize,
) -> Option<A11yNode> {
    if *remaining == 0 {
        return None;
    }
    *remaining -= 1;

    let raw_role = atspi_role_name(conn, dest, path);
    let (role, interactive) = normalize_atspi_role(&raw_role);
    let name = atspi_name(conn, dest, path);
    let states = atspi_states(conn, dest, path);
    let enabled = atspi_state_has(&states, ATSPI_STATE_ENABLED)
        || atspi_state_has(&states, ATSPI_STATE_SENSITIVE);
    let showing = atspi_state_has(&states, ATSPI_STATE_SHOWING)
        || atspi_state_has(&states, ATSPI_STATE_VISIBLE);
    let bounds = atspi_extents(conn, dest, path);

    let toggle_state = if matches!(role, "checkbox" | "toggle_button" | "radio_button") {
        Some(
            if atspi_state_has(&states, ATSPI_STATE_CHECKED) {
                "checked"
            } else {
                "unchecked"
            }
            .to_string(),
        )
    } else {
        None
    };
    let expanded = if atspi_state_has(&states, ATSPI_STATE_EXPANDABLE)
        || atspi_state_has(&states, ATSPI_STATE_EXPANDED)
    {
        Some(atspi_state_has(&states, ATSPI_STATE_EXPANDED))
    } else {
        None
    };
    let selected = if matches!(role, "tab_item" | "list_item" | "tree_item" | "radio_button") {
        Some(atspi_state_has(&states, ATSPI_STATE_SELECTED))
    } else {
        None
    };
    let value = if matches!(role, "edit" | "combobox" | "spinner" | "document") {
        atspi_text_value(conn, dest, path)
    } else {
        None
    };

    let runtime_id = index_path.clone();
    let mut children = Vec::new();
    if depth < max_depth && *remaining > 0 {
        let kids = atspi_children(conn, dest, path);
        for (idx, (cd, cp)) in kids.into_iter().enumerate() {
            if *remaining == 0 {
                break;
            }
            index_path.push(idx as i32);
            if let Some(child_node) =
                read_atspi_node(conn, &cd, &cp, index_path, depth + 1, max_depth, remaining)
            {
                children.push(child_node);
            }
            index_path.pop();
        }
    }

    Some(A11yNode {
        role: role.to_string(),
        name,
        automation_id: None,
        value,
        toggle_state,
        expanded,
        selected,
        bounds,
        enabled,
        offscreen: !showing || bounds.width == 0 || bounds.height == 0,
        interactive,
        runtime_id,
        children,
    })
}

fn atspi_do_action(conn: &Connection, dest: &str, path: &str, preferred: &[&str]) -> bool {
    let Some(act) = atspi_proxy(conn, dest, path, "org.a11y.atspi.Action") else {
        return false;
    };
    let count: i32 = act.get_property("NActions").unwrap_or(0).clamp(0, 16);
    if count == 0 {
        return false;
    }
    for want in preferred {
        for i in 0..count {
            if let Ok(name) = act.call::<_, _, String>("GetName", &(i,)) {
                if name.eq_ignore_ascii_case(want) {
                    if act.call::<_, _, bool>("DoAction", &(i,)).unwrap_or(false) {
                        return true;
                    }
                }
            }
        }
    }
    act.call::<_, _, bool>("DoAction", &(0i32)).unwrap_or(false)
}

fn atspi_find_and_select_option(
    conn: &Connection,
    dest: &str,
    path: &str,
    needle: &str,
    depth: usize,
    budget: &mut usize,
) -> bool {
    if *budget == 0 || depth > 8 {
        return false;
    }
    *budget -= 1;

    let name = atspi_name(conn, dest, path).trim().to_ascii_lowercase();
    let raw_role = atspi_role_name(conn, dest, path);
    let (role, _) = normalize_atspi_role(&raw_role);
    if !name.is_empty()
        && (name == needle || name.contains(needle))
        && matches!(role, "menu_item" | "list_item" | "tree_item" | "tab_item" | "radio_button")
    {
        if atspi_do_action(conn, dest, path, &["click", "select", "activate", "press"]) {
            return true;
        }
    }
    for (cd, cp) in atspi_children(conn, dest, path) {
        if atspi_find_and_select_option(conn, &cd, &cp, needle, depth + 1, budget) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// LinuxAdapter implementation
// ---------------------------------------------------------------------------

impl LinuxAdapter {
    fn list_windows_raw(&self) -> Result<Vec<WindowInfo>, String> {
        if is_wayland() {
            if let Some(json) = run_stdout("hyprctl", &["clients", "-j"]) {
                let wins = parse_hyprctl_clients(&json);
                if !wins.is_empty() {
                    return Ok(wins);
                }
            }
            if let Some(json) = run_stdout("swaymsg", &["-t", "get_tree"]) {
                let wins = parse_sway_tree_windows(&json);
                if !wins.is_empty() {
                    return Ok(wins);
                }
            }
        }
        if let Some(wmctrl) = run_stdout("wmctrl", &["-lpG"]) {
            let active_wid = run_stdout("xdotool", &["getactivewindow"])
                .and_then(|s| s.trim().parse::<u64>().ok());
            return Ok(parse_wmctrl_windows(&wmctrl, active_wid, proc_comm));
        }
        // Fallback: AT-SPI2 top-level windows (works on GNOME/KDE Wayland too!).
        if let Ok(conn) = connect_atspi() {
            let wins: Vec<WindowInfo> = list_atspi_windows(&conn)
                .into_iter()
                .map(|t| t.info)
                .collect();
            if !wins.is_empty() {
                return Ok(wins);
            }
        }
        Err(
            "Unable to list Linux windows. Install `wmctrl` + `xdotool` (X11), run under Hyprland/Sway, or enable AT-SPI2."
                .to_string(),
        )
    }

    fn resolve_window_info(&self, window_id: &str) -> Option<WindowInfo> {
        self.list_windows_raw()
            .ok()?
            .into_iter()
            .find(|w| w.id == window_id)
    }
}

impl PlatformAdapter for LinuxAdapter {
    fn check_permissions(&self) -> PermissionDiagnostics {
        let session = if is_wayland() { "wayland" } else { "x11" };
        let atspi_ok = connect_atspi().is_ok();
        let visual_ok = if is_wayland() {
            cmd_exists("grim") || cmd_exists("gnome-screenshot") || cmd_exists("spectacle")
        } else {
            cmd_exists("scrot") || cmd_exists("import") || cmd_exists("maim") || cmd_exists("gnome-screenshot")
        };
        let input_ok = if is_wayland() {
            cmd_exists("ydotool") || cmd_exists("wtype") || cmd_exists("xdotool")
        } else {
            cmd_exists("xdotool")
        };
        let mut notes = Vec::new();
        if !atspi_ok {
            notes.push(
                "AT-SPI2 accessibility bus unavailable; install/enable `at-spi2-core` for semantic snapshots."
                    .to_string(),
            );
        }
        if !visual_ok {
            notes.push(if is_wayland() {
                "Install `grim` (wlroots/Sway/Hyprland), `gnome-screenshot` (GNOME), or `spectacle` (KDE) for desktop screenshots."
            } else {
                "Install `scrot`, `maim`, or ImageMagick (`import`) for X11 desktop screenshots."
            }
            .to_string());
        }
        if !input_ok {
            notes.push(if is_wayland() {
                "Install `ydotool` (with `ydotoold`) or `wtype` for Wayland mouse/keyboard input."
            } else {
                "Install `xdotool` and `wmctrl` for X11 window management and mouse/keyboard input."
            }
            .to_string());
        }
        if notes.is_empty() {
            notes.push(format!(
                "Linux ({session}) AT-SPI2 accessibility, visual capture, and input backends are ready."
            ));
        }
        PermissionDiagnostics {
            os: format!("linux ({session})"),
            visual_capture: visual_ok,
            input_injection: input_ok,
            accessibility_tree: atspi_ok,
            notes,
        }
    }

    fn list_windows(
        &self,
        app_filter: Option<&str>,
        title_filter: Option<&str>,
    ) -> Result<Vec<WindowInfo>, String> {
        let mut wins = self.list_windows_raw()?;
        let app_q = app_filter.map(|s| s.trim().to_ascii_lowercase());
        let title_q = title_filter.map(|s| s.trim().to_ascii_lowercase());
        wins.retain(|w| {
            let app_ok = app_q
                .as_deref()
                .filter(|q| !q.is_empty())
                .is_none_or(|q| w.app.to_ascii_lowercase().contains(q));
            let title_ok = title_q
                .as_deref()
                .filter(|q| !q.is_empty())
                .is_none_or(|q| w.title.to_ascii_lowercase().contains(q));
            app_ok && title_ok
        });
        Ok(wins)
    }

    fn foreground_window(&self) -> Result<Option<WindowInfo>, String> {
        Ok(self.list_windows_raw()?.into_iter().find(|w| w.focused))
    }

    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<WindowInfo>, String> {
        Ok(self.list_windows_raw()?.into_iter().find(|w| {
            x >= w.bounds.x
                && y >= w.bounds.y
                && x < w.bounds.x + w.bounds.width
                && y < w.bounds.y + w.bounds.height
        }))
    }

    fn focus_window(&self, window_id: &str) -> Result<WindowInfo, String> {
        let target = self
            .resolve_window_info(window_id)
            .ok_or_else(|| format!("Window `{window_id}` not found"))?;
        if let Some(sway_id) = window_id.strip_prefix("sway:") {
            let _ = Command::new("swaymsg")
                .arg(format!("[con_id={sway_id}] focus"))
                .status();
        } else if is_wayland() && cmd_exists("hyprctl") && window_id.starts_with("0x") {
            let _ = Command::new("hyprctl")
                .args(["dispatch", "focuswindow", &format!("address:{window_id}")])
                .status();
        } else if cmd_exists("wmctrl") && window_id.starts_with("0x") {
            let _ = Command::new("wmctrl").args(["-i", "-a", window_id]).status();
        } else if cmd_exists("xdotool") && window_id.starts_with("0x") {
            let _ = Command::new("xdotool")
                .args(["windowactivate", "--sync", window_id])
                .status();
        } else if let Ok(conn) = connect_atspi() {
            if let Ok(atspi_win) = resolve_atspi_window(&conn, Some(&target), Some(window_id)) {
                if let Some(comp) =
                    atspi_proxy(&conn, &atspi_win.dest, &atspi_win.path, "org.a11y.atspi.Component")
                {
                    let _ = comp.call::<_, _, bool>("GrabFocus", &());
                }
            }
        }
        Ok(target)
    }

    fn launch_app(&self, app: &str, args: &[String]) -> Result<Option<u32>, String> {
        let trimmed = app.trim();
        if trimmed.is_empty() {
            return Err("`app` cannot be empty".to_string());
        }
        if Path::new(trimmed).is_file() || cmd_exists(trimmed) {
            let child = Command::new(trimmed)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Failed to launch `{trimmed}`: {e}"))?;
            return Ok(Some(child.id()));
        }
        if cmd_exists("gtk-launch") {
            let mut cmd = Command::new("gtk-launch");
            cmd.arg(trimmed).args(args);
            if cmd.spawn().is_ok() {
                return Ok(None);
            }
        }
        if cmd_exists("xdg-open") {
            let mut cmd = Command::new("xdg-open");
            cmd.arg(trimmed);
            if cmd.spawn().is_ok() {
                return Ok(None);
            }
        }
        Err(format!(
            "Could not launch Linux app `{trimmed}` (not found on PATH and `gtk-launch`/`xdg-open` failed)"
        ))
    }

    fn window_action(&self, window_id: &str, action: WindowAction) -> Result<String, String> {
        if let Some(sway_id) = window_id.strip_prefix("sway:") {
            let cmd = match action {
                WindowAction::Minimize => format!("[con_id={sway_id}] move scratchpad"),
                WindowAction::Maximize => format!("[con_id={sway_id}] fullscreen enable"),
                WindowAction::Restore => format!("[con_id={sway_id}] fullscreen disable"),
                WindowAction::Close => format!("[con_id={sway_id}] kill"),
                WindowAction::Move { x, y } => format!("[con_id={sway_id}] move position {x} {y}"),
                WindowAction::Resize { width, height } => {
                    format!("[con_id={sway_id}] resize set {width} {height}")
                }
            };
            Command::new("swaymsg")
                .arg(&cmd)
                .status()
                .map_err(|e| format!("swaymsg failed: {e}"))?;
            return Ok(format!("Applied {action:?} to window {window_id}"));
        }
        if is_wayland() && cmd_exists("hyprctl") && window_id.starts_with("0x") {
            let _ = self.focus_window(window_id);
            match action {
                WindowAction::Close => {
                    let _ = Command::new("hyprctl")
                        .args(["dispatch", "closewindow", &format!("address:{window_id}")])
                        .status();
                }
                WindowAction::Maximize => {
                    let _ = Command::new("hyprctl")
                        .args(["dispatch", "fullscreen", "1"])
                        .status();
                }
                WindowAction::Restore => {
                    let _ = Command::new("hyprctl")
                        .args(["dispatch", "fullscreen", "0"])
                        .status();
                }
                WindowAction::Minimize => {
                    let _ = Command::new("hyprctl")
                        .args(["dispatch", "movetoworkspacesilent", "special"])
                        .status();
                }
                WindowAction::Move { x, y } => {
                    let _ = Command::new("hyprctl")
                        .args([
                            "dispatch",
                            "movewindowpixel",
                            &format!("exact {x} {y},address:{window_id}"),
                        ])
                        .status();
                }
                WindowAction::Resize { width, height } => {
                    let _ = Command::new("hyprctl")
                        .args([
                            "dispatch",
                            "resizewindowpixel",
                            &format!("exact {width} {height},address:{window_id}"),
                        ])
                        .status();
                }
            }
            return Ok(format!("Applied {action:?} to window {window_id}"));
        }
        // X11 via xdotool / wmctrl
        match action {
            WindowAction::Minimize => {
                Command::new("xdotool")
                    .args(["windowminimize", window_id])
                    .status()
                    .map_err(|e| format!("xdotool windowminimize failed: {e}"))?;
                Ok(format!("Minimized window {window_id}"))
            }
            WindowAction::Maximize => {
                Command::new("wmctrl")
                    .args(["-i", "-r", window_id, "-b", "add,maximized_vert,maximized_horz"])
                    .status()
                    .map_err(|e| format!("wmctrl maximize failed: {e}"))?;
                Ok(format!("Maximized window {window_id}"))
            }
            WindowAction::Restore => {
                let _ = Command::new("wmctrl")
                    .args(["-i", "-r", window_id, "-b", "remove,maximized_vert,maximized_horz"])
                    .status();
                let _ = Command::new("xdotool")
                    .args(["windowactivate", window_id])
                    .status();
                Ok(format!("Restored window {window_id}"))
            }
            WindowAction::Close => {
                if cmd_exists("wmctrl") {
                    Command::new("wmctrl")
                        .args(["-i", "-c", window_id])
                        .status()
                        .map_err(|e| format!("wmctrl close failed: {e}"))?;
                } else {
                    Command::new("xdotool")
                        .args(["windowclose", window_id])
                        .status()
                        .map_err(|e| format!("xdotool windowclose failed: {e}"))?;
                }
                Ok(format!("Requested close on window {window_id}"))
            }
            WindowAction::Move { x, y } => {
                Command::new("xdotool")
                    .args(["windowmove", window_id, &x.to_string(), &y.to_string()])
                    .status()
                    .map_err(|e| format!("xdotool windowmove failed: {e}"))?;
                Ok(format!("Moved window {window_id} to ({x}, {y})"))
            }
            WindowAction::Resize { width, height } => {
                if width <= 0 || height <= 0 {
                    return Err("Window width and height must be positive".to_string());
                }
                Command::new("xdotool")
                    .args(["windowsize", window_id, &width.to_string(), &height.to_string()])
                    .status()
                    .map_err(|e| format!("xdotool windowsize failed: {e}"))?;
                Ok(format!("Resized window {window_id} to {width}x{height}"))
            }
        }
    }

    fn snapshot_window(
        &self,
        window_id: Option<&str>,
        root_runtime_id: Option<&[i32]>,
        max_depth: usize,
        max_nodes: usize,
    ) -> Result<(WindowInfo, A11yNode), String> {
        let conn = connect_atspi()?;
        let requested_info = window_id
            .and_then(|wid| self.resolve_window_info(wid))
            .or_else(|| self.foreground_window().ok().flatten());
        let target = resolve_atspi_window(&conn, requested_info.as_ref(), window_id)?;
        let (root_dest, root_path, mut start_path) =
            if let Some(rid) = root_runtime_id.filter(|r| !r.is_empty()) {
                let (d, p) = descend_atspi_path(&conn, &target.dest, &target.path, rid)
                    .ok_or_else(|| "Requested subtree root_ref no longer exists in window".to_string())?;
                (d, p, rid.to_vec())
            } else {
                (target.dest.clone(), target.path.clone(), Vec::new())
            };
        let mut remaining = max_nodes.max(1);
        let node = read_atspi_node(
            &conn,
            &root_dest,
            &root_path,
            &mut start_path,
            0,
            max_depth,
            &mut remaining,
        )
        .ok_or_else(|| "Failed to read AT-SPI2 accessibility root".to_string())?;
        let out_info = requested_info.unwrap_or(target.info);
        Ok((out_info, node))
    }

    fn invoke_element(&self, window_id: &str, runtime_id: &[i32]) -> Result<bool, String> {
        let conn = connect_atspi()?;
        let req = self.resolve_window_info(window_id);
        let target = resolve_atspi_window(&conn, req.as_ref(), Some(window_id))?;
        let Some((dest, path)) = descend_atspi_path(&conn, &target.dest, &target.path, runtime_id)
        else {
            return Ok(false);
        };
        Ok(atspi_do_action(
            &conn,
            &dest,
            &path,
            &["click", "press", "activate", "toggle", "jump"],
        ))
    }

    fn set_element_value(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        text: &str,
    ) -> Result<bool, String> {
        let conn = connect_atspi()?;
        let req = self.resolve_window_info(window_id);
        let target = resolve_atspi_window(&conn, req.as_ref(), Some(window_id))?;
        let Some((dest, path)) = descend_atspi_path(&conn, &target.dest, &target.path, runtime_id)
        else {
            return Ok(false);
        };
        if let Some(ed) = atspi_proxy(&conn, &dest, &path, "org.a11y.atspi.EditableText") {
            if ed
                .call::<_, _, bool>("SetTextContents", &(text,))
                .unwrap_or(false)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn set_element_checked(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        checked: bool,
    ) -> Result<bool, String> {
        let conn = connect_atspi()?;
        let req = self.resolve_window_info(window_id);
        let target = resolve_atspi_window(&conn, req.as_ref(), Some(window_id))?;
        let Some((dest, path)) = descend_atspi_path(&conn, &target.dest, &target.path, runtime_id)
        else {
            return Ok(false);
        };
        let states = atspi_states(&conn, &dest, &path);
        let is_checked = atspi_state_has(&states, ATSPI_STATE_CHECKED);
        if is_checked == checked {
            return Ok(true);
        }
        Ok(atspi_do_action(&conn, &dest, &path, &["toggle", "click", "press"]))
    }

    fn set_element_expanded(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        expanded: bool,
    ) -> Result<bool, String> {
        let conn = connect_atspi()?;
        let req = self.resolve_window_info(window_id);
        let target = resolve_atspi_window(&conn, req.as_ref(), Some(window_id))?;
        let Some((dest, path)) = descend_atspi_path(&conn, &target.dest, &target.path, runtime_id)
        else {
            return Ok(false);
        };
        let states = atspi_states(&conn, &dest, &path);
        let is_expanded = atspi_state_has(&states, ATSPI_STATE_EXPANDED);
        if is_expanded == expanded {
            return Ok(true);
        }
        let pref = if expanded {
            &["expand or contract", "expand", "open", "press", "click"][..]
        } else {
            &["expand or contract", "collapse", "close", "press", "click"][..]
        };
        Ok(atspi_do_action(&conn, &dest, &path, pref))
    }

    fn select_element_option(
        &self,
        window_id: &str,
        runtime_id: &[i32],
        option: Option<&str>,
    ) -> Result<bool, String> {
        let conn = connect_atspi()?;
        let req = self.resolve_window_info(window_id);
        let target = resolve_atspi_window(&conn, req.as_ref(), Some(window_id))?;
        let Some((dest, path)) = descend_atspi_path(&conn, &target.dest, &target.path, runtime_id)
        else {
            return Ok(false);
        };
        let Some(opt_label) = option.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(atspi_do_action(&conn, &dest, &path, &["select", "click", "press"]));
        };
        let _ = atspi_do_action(&conn, &dest, &path, &["press", "click", "expand"]);
        std::thread::sleep(std::time::Duration::from_millis(80));
        let needle = opt_label.to_ascii_lowercase();
        let mut budget = 600;
        if atspi_find_and_select_option(&conn, &dest, &path, &needle, 0, &mut budget) {
            return Ok(true);
        }
        let mut win_budget = 800;
        Ok(atspi_find_and_select_option(
            &conn,
            &target.dest,
            &target.path,
            &needle,
            0,
            &mut win_budget,
        ))
    }

    fn scroll_element_into_view(
        &self,
        window_id: &str,
        runtime_id: &[i32],
    ) -> Result<bool, String> {
        let conn = connect_atspi()?;
        let req = self.resolve_window_info(window_id);
        let target = resolve_atspi_window(&conn, req.as_ref(), Some(window_id))?;
        let Some((dest, path)) = descend_atspi_path(&conn, &target.dest, &target.path, runtime_id)
        else {
            return Ok(false);
        };
        if let Some(comp) = atspi_proxy(&conn, &dest, &path, "org.a11y.atspi.Component") {
            // ATSPI_SCROLL_ANYWHERE = 6
            if comp.call::<_, _, bool>("ScrollTo", &(6u32,)).unwrap_or(false) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn background_click(
        &self,
        window_id: &str,
        screen_x: i32,
        screen_y: i32,
        button: crate::input::MouseButton,
        count: u8,
    ) -> Result<bool, String> {
        // 1. Try AT-SPI2 Component.GetAccessibleAtPoint -> DoAction (works on both Wayland & X11).
        if let Ok(conn) = connect_atspi() {
            let req = self.resolve_window_info(window_id);
            if let Ok(target) = resolve_atspi_window(&conn, req.as_ref(), Some(window_id)) {
                let hit = {
                    atspi_proxy(
                        &conn,
                        &target.dest,
                        &target.path,
                        "org.a11y.atspi.Component",
                    )
                    .and_then(|comp| {
                        comp.call::<_, _, (String, OwnedObjectPath)>(
                            "GetAccessibleAtPoint",
                            &(screen_x, screen_y, 0u32),
                        )
                        .ok()
                    })
                };
                if let Some((hit_dest, hit_path)) = hit {
                    let dest = if hit_dest.is_empty() {
                        target.dest.clone()
                    } else {
                        hit_dest
                    };
                    let path = hit_path.as_str();
                    if !path.is_empty() && path != "/org/a11y/atspi/null" {
                        let preferred: &[&str] = match button {
                            crate::input::MouseButton::Right => &["menu", "show menu", "click"],
                            _ => &["click", "press", "activate", "toggle"],
                        };
                        if atspi_do_action(&conn, &dest, path, preferred) {
                            return Ok(true);
                        }
                    }
                }
            }
        }
        // 2. X11 fallback: xdotool XSendEvent click targeted directly to window_id without raising it.
        if !is_wayland() && window_id.starts_with("0x") && cmd_exists("xdotool") {
            let btn = match button {
                crate::input::MouseButton::Left => "1",
                crate::input::MouseButton::Middle => "2",
                crate::input::MouseButton::Right => "3",
            };
            let repeat = count.clamp(1, 3).to_string();
            let status = Command::new("xdotool")
                .args(["click", "--window", window_id, "--repeat", &repeat, btn])
                .stderr(Stdio::null())
                .status();
            if status.is_ok_and(|s| s.success()) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
