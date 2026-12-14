use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Platform-agnostic parsed key token used for both tests and `enigo` dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum KeySpec {
    Control,
    Alt,
    Shift,
    Meta,
    Return,
    Tab,
    Escape,
    Backspace,
    Delete,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u8),
    Unicode(char),
}

impl KeySpec {
    pub(crate) fn is_modifier(&self) -> bool {
        matches!(
            self,
            KeySpec::Control | KeySpec::Alt | KeySpec::Shift | KeySpec::Meta
        )
    }
}

/// Parse a chord string like `"Ctrl+Shift+P"`, `"Alt+F4"`, `"Enter"`, `"Meta+c"` into key specs.
pub(crate) fn parse_key_chord(raw: &str) -> Result<Vec<KeySpec>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty key specification".to_string());
    }
    // Special case: literal `+` key.
    if trimmed == "+" {
        return Ok(vec![KeySpec::Unicode('+')]);
    }
    let mut specs = Vec::new();
    for part in trimmed.split('+') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        specs.push(parse_single_key(token)?);
    }
    if specs.is_empty() {
        return Err(format!("invalid key specification `{raw}`"));
    }
    Ok(specs)
}

fn parse_single_key(token: &str) -> Result<KeySpec, String> {
    let lower = token.to_ascii_lowercase();
    let spec = match lower.as_str() {
        "ctrl" | "control" => KeySpec::Control,
        "alt" | "option" | "opt" => KeySpec::Alt,
        "shift" => KeySpec::Shift,
        "meta" | "cmd" | "command" | "super" | "win" | "windows" => KeySpec::Meta,
        "enter" | "return" | "ret" => KeySpec::Return,
        "tab" => KeySpec::Tab,
        "esc" | "escape" => KeySpec::Escape,
        "backspace" | "bksp" => KeySpec::Backspace,
        "delete" | "del" => KeySpec::Delete,
        "space" | "spacebar" => KeySpec::Space,
        "up" | "arrowup" => KeySpec::Up,
        "down" | "arrowdown" => KeySpec::Down,
        "left" | "arrowleft" => KeySpec::Left,
        "right" | "arrowright" => KeySpec::Right,
        "home" => KeySpec::Home,
        "end" => KeySpec::End,
        "pageup" | "pgup" => KeySpec::PageUp,
        "pagedown" | "pgdn" => KeySpec::PageDown,
        _ => {
            if let Some(num) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                if (1..=12).contains(&num) {
                    return Ok(KeySpec::Function(num));
                }
            }
            let mut chars = token.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                return Ok(KeySpec::Unicode(ch));
            }
            return Err(format!("unsupported key name `{token}`"));
        }
    };
    Ok(spec)
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod native {
    use std::thread;
    use std::time::Duration;

    use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};

    use super::{KeySpec, MouseButton, ScrollDirection, parse_key_chord};

    fn new_enigo() -> Result<Enigo, String> {
        Enigo::new(&Settings::default())
            .map_err(|e| format!("failed to initialize desktop input synthesizer: {e}"))
    }

    fn to_enigo_button(button: MouseButton) -> Button {
        match button {
            MouseButton::Left => Button::Left,
            MouseButton::Right => Button::Right,
            MouseButton::Middle => Button::Middle,
        }
    }

    fn to_enigo_key(spec: &KeySpec) -> Key {
        match spec {
            KeySpec::Control => Key::Control,
            KeySpec::Alt => Key::Alt,
            KeySpec::Shift => Key::Shift,
            KeySpec::Meta => Key::Meta,
            KeySpec::Return => Key::Return,
            KeySpec::Tab => Key::Tab,
            KeySpec::Escape => Key::Escape,
            KeySpec::Backspace => Key::Backspace,
            KeySpec::Delete => Key::Delete,
            KeySpec::Space => Key::Space,
            KeySpec::Up => Key::UpArrow,
            KeySpec::Down => Key::DownArrow,
            KeySpec::Left => Key::LeftArrow,
            KeySpec::Right => Key::RightArrow,
            KeySpec::Home => Key::Home,
            KeySpec::End => Key::End,
            KeySpec::PageUp => Key::PageUp,
            KeySpec::PageDown => Key::PageDown,
            KeySpec::Function(1) => Key::F1,
            KeySpec::Function(2) => Key::F2,
            KeySpec::Function(3) => Key::F3,
            KeySpec::Function(4) => Key::F4,
            KeySpec::Function(5) => Key::F5,
            KeySpec::Function(6) => Key::F6,
            KeySpec::Function(7) => Key::F7,
            KeySpec::Function(8) => Key::F8,
            KeySpec::Function(9) => Key::F9,
            KeySpec::Function(10) => Key::F10,
            KeySpec::Function(11) => Key::F11,
            KeySpec::Function(_) => Key::F12,
            KeySpec::Unicode(c) => Key::Unicode(c.to_ascii_lowercase()),
        }
    }

    /// RAII guard that releases any held keys or mouse buttons if an operation fails midway.
    struct InputGuard<'a> {
        enigo: &'a mut Enigo,
        held_keys: Vec<Key>,
        held_buttons: Vec<Button>,
    }

    impl<'a> InputGuard<'a> {
        fn new(enigo: &'a mut Enigo) -> Self {
            Self {
                enigo,
                held_keys: Vec::new(),
                held_buttons: Vec::new(),
            }
        }

        fn key_down(&mut self, key: Key) -> Result<(), String> {
            self.enigo
                .key(key, Direction::Press)
                .map_err(|e| format!("failed to press key: {e}"))?;
            self.held_keys.push(key);
            Ok(())
        }

        fn button_down(&mut self, button: Button) -> Result<(), String> {
            self.enigo
                .button(button, Direction::Press)
                .map_err(|e| format!("failed to press mouse button: {e}"))?;
            self.held_buttons.push(button);
            Ok(())
        }

        fn release_all(&mut self) {
            for btn in self.held_buttons.drain(..).rev() {
                let _ = self.enigo.button(btn, Direction::Release);
            }
            for key in self.held_keys.drain(..).rev() {
                let _ = self.enigo.key(key, Direction::Release);
            }
        }
    }

    impl Drop for InputGuard<'_> {
        fn drop(&mut self) {
            self.release_all();
        }
    }

    pub(crate) fn hover_at(x: i32, y: i32) -> Result<(), String> {
        let mut enigo = new_enigo()?;
        enigo
            .move_mouse(x, y, Coordinate::Abs)
            .map_err(|e| format!("failed to move mouse to ({x}, {y}): {e}"))
    }

    pub(crate) fn click_at(x: i32, y: i32, button: MouseButton, count: u8) -> Result<(), String> {
        let mut enigo = new_enigo()?;
        enigo
            .move_mouse(x, y, Coordinate::Abs)
            .map_err(|e| format!("failed to move mouse to ({x}, {y}): {e}"))?;
        thread::sleep(Duration::from_millis(15));
        let btn = to_enigo_button(button);
        let clicks = count.clamp(1, 3);
        for i in 0..clicks {
            enigo
                .button(btn, Direction::Click)
                .map_err(|e| format!("failed to click mouse at ({x}, {y}): {e}"))?;
            if i + 1 < clicks {
                thread::sleep(Duration::from_millis(60));
            }
        }
        Ok(())
    }

    pub(crate) fn drag_between(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        button: MouseButton,
        duration_ms: u64,
    ) -> Result<(), String> {
        let mut enigo = new_enigo()?;
        enigo
            .move_mouse(x1, y1, Coordinate::Abs)
            .map_err(|e| format!("failed to move mouse to drag start ({x1}, {y1}): {e}"))?;
        thread::sleep(Duration::from_millis(20));

        let mut guard = InputGuard::new(&mut enigo);
        guard.button_down(to_enigo_button(button))?;
        thread::sleep(Duration::from_millis(25));

        let steps = ((duration_ms.clamp(60, 2000)) / 20).clamp(4, 50);
        let step_delay = Duration::from_millis((duration_ms.clamp(60, 2000)) / steps);
        for step in 1..=steps {
            let t = (step as f64) / (steps as f64);
            let cx = (x1 as f64 + (x2 - x1) as f64 * t).round() as i32;
            let cy = (y1 as f64 + (y2 - y1) as f64 * t).round() as i32;
            guard
                .enigo
                .move_mouse(cx, cy, Coordinate::Abs)
                .map_err(|e| format!("failed during drag step ({cx}, {cy}): {e}"))?;
            thread::sleep(step_delay);
        }
        guard.release_all();
        Ok(())
    }

    pub(crate) fn scroll_at(
        pos: Option<(i32, i32)>,
        direction: ScrollDirection,
        amount: i32,
    ) -> Result<(), String> {
        let mut enigo = new_enigo()?;
        if let Some((x, y)) = pos {
            enigo
                .move_mouse(x, y, Coordinate::Abs)
                .map_err(|e| format!("failed to move mouse before scroll: {e}"))?;
            thread::sleep(Duration::from_millis(15));
        }
        let mag = amount.abs().clamp(1, 30);
        let (delta, axis) = match direction {
            ScrollDirection::Up => (-mag, Axis::Vertical),
            ScrollDirection::Down => (mag, Axis::Vertical),
            ScrollDirection::Left => (-mag, Axis::Horizontal),
            ScrollDirection::Right => (mag, Axis::Horizontal),
        };
        enigo
            .scroll(delta, axis)
            .map_err(|e| format!("failed to scroll: {e}"))
    }

    pub(crate) fn type_text(text: &str, paste_mode: bool) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let needs_paste = paste_mode
            || text.contains('\n')
            || text.contains('\r')
            || text.contains('\t')
            || !text.is_ascii()
            || text.len() > 80;
        if needs_paste {
            return crate::clipboard::paste_via_clipboard(text);
        }
        let mut enigo = new_enigo()?;
        enigo
            .text(text)
            .map_err(|e| format!("failed to type text: {e}"))
    }

    pub(crate) fn press_keys(keys: &[String]) -> Result<(), String> {
        if keys.is_empty() {
            return Err("no keys provided".to_string());
        }
        let mut enigo = new_enigo()?;
        for (idx, raw) in keys.iter().enumerate() {
            let specs = parse_key_chord(raw)?;
            let mut guard = InputGuard::new(&mut enigo);
            let mut modifiers = Vec::new();
            let mut primaries = Vec::new();
            for spec in specs {
                if spec.is_modifier() {
                    modifiers.push(spec);
                } else {
                    primaries.push(spec);
                }
            }
            for m in &modifiers {
                guard.key_down(to_enigo_key(m))?;
            }
            if primaries.is_empty() {
                // Modifier-only press: hold briefly then release via guard.
                thread::sleep(Duration::from_millis(30));
            } else {
                for key in &primaries {
                    guard
                        .enigo
                        .key(to_enigo_key(key), Direction::Click)
                        .map_err(|e| format!("failed to press key `{raw}`: {e}"))?;
                }
            }
            guard.release_all();
            if idx + 1 < keys.len() {
                thread::sleep(Duration::from_millis(35));
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod native {
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::Duration;

    use super::{KeySpec, MouseButton, ScrollDirection, parse_key_chord};

    fn run_ok(bin: &str, args: &[&str]) -> Result<(), String> {
        let out = Command::new(bin)
            .args(args)
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("failed to run `{bin}`: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(format!("`{bin}` failed ({}): {err}", out.status))
        }
    }

    fn xdotool_button(button: MouseButton) -> &'static str {
        match button {
            MouseButton::Left => "1",
            MouseButton::Middle => "2",
            MouseButton::Right => "3",
        }
    }

    fn ydotool_button_code(button: MouseButton) -> &'static str {
        match button {
            MouseButton::Left => "0xC0",
            MouseButton::Right => "0xC1",
            MouseButton::Middle => "0xC2",
        }
    }

    fn xdotool_key_name(spec: &KeySpec) -> String {
        match spec {
            KeySpec::Control => "ctrl".to_string(),
            KeySpec::Alt => "alt".to_string(),
            KeySpec::Shift => "shift".to_string(),
            KeySpec::Meta => "super".to_string(),
            KeySpec::Return => "Return".to_string(),
            KeySpec::Tab => "Tab".to_string(),
            KeySpec::Escape => "Escape".to_string(),
            KeySpec::Backspace => "BackSpace".to_string(),
            KeySpec::Delete => "Delete".to_string(),
            KeySpec::Space => "space".to_string(),
            KeySpec::Up => "Up".to_string(),
            KeySpec::Down => "Down".to_string(),
            KeySpec::Left => "Left".to_string(),
            KeySpec::Right => "Right".to_string(),
            KeySpec::Home => "Home".to_string(),
            KeySpec::End => "End".to_string(),
            KeySpec::PageUp => "Page_Up".to_string(),
            KeySpec::PageDown => "Page_Down".to_string(),
            KeySpec::Function(n) => format!("F{n}"),
            KeySpec::Unicode(c) => match c {
                '+' => "plus".to_string(),
                '-' => "minus".to_string(),
                ' ' => "space".to_string(),
                other => other.to_string(),
            },
        }
    }

    fn linux_evdev_code(spec: &KeySpec) -> Option<u16> {
        // Linux input-event-codes.h keycodes for ydotool.
        Some(match spec {
            KeySpec::Control => 29,
            KeySpec::Alt => 56,
            KeySpec::Shift => 42,
            KeySpec::Meta => 125,
            KeySpec::Return => 28,
            KeySpec::Tab => 15,
            KeySpec::Escape => 1,
            KeySpec::Backspace => 14,
            KeySpec::Delete => 111,
            KeySpec::Space => 57,
            KeySpec::Up => 103,
            KeySpec::Down => 108,
            KeySpec::Left => 105,
            KeySpec::Right => 106,
            KeySpec::Home => 102,
            KeySpec::End => 107,
            KeySpec::PageUp => 104,
            KeySpec::PageDown => 109,
            KeySpec::Function(1) => 59,
            KeySpec::Function(2) => 60,
            KeySpec::Function(3) => 61,
            KeySpec::Function(4) => 62,
            KeySpec::Function(5) => 63,
            KeySpec::Function(6) => 64,
            KeySpec::Function(7) => 65,
            KeySpec::Function(8) => 66,
            KeySpec::Function(9) => 67,
            KeySpec::Function(10) => 68,
            KeySpec::Function(11) => 87,
            KeySpec::Function(12) => 88,
            KeySpec::Unicode(c) => match c.to_ascii_lowercase() {
                'a' => 30, 'b' => 48, 'c' => 46, 'd' => 32, 'e' => 18,
                'f' => 33, 'g' => 34, 'h' => 35, 'i' => 23, 'j' => 36,
                'k' => 37, 'l' => 38, 'm' => 50, 'n' => 49, 'o' => 24,
                'p' => 25, 'q' => 16, 'r' => 19, 's' => 31, 't' => 20,
                'u' => 22, 'v' => 47, 'w' => 17, 'x' => 45, 'y' => 21,
                'z' => 44,
                '1' => 2, '2' => 3, '3' => 4, '4' => 5, '5' => 6,
                '6' => 7, '7' => 8, '8' => 9, '9' => 10, '0' => 11,
                _ => return None,
            },
            _ => return None,
        })
    }

    fn use_ydotool() -> bool {
        crate::platform::linux::is_wayland() && crate::platform::linux::cmd_exists("ydotool")
    }

    pub(crate) fn hover_at(x: i32, y: i32) -> Result<(), String> {
        let xs = x.to_string();
        let ys = y.to_string();
        if use_ydotool() {
            return run_ok("ydotool", &["mousemove", "--absolute", "-x", &xs, "-y", &ys]);
        }
        if crate::platform::linux::cmd_exists("xdotool") {
            return run_ok("xdotool", &["mousemove", "--sync", &xs, &ys]);
        }
        Err("No Linux pointer tool found. Install `xdotool` (X11) or `ydotool` (Wayland).".to_string())
    }

    pub(crate) fn click_at(x: i32, y: i32, button: MouseButton, count: u8) -> Result<(), String> {
        hover_at(x, y)?;
        thread::sleep(Duration::from_millis(15));
        let clicks = count.clamp(1, 3);
        if use_ydotool() {
            let code = ydotool_button_code(button);
            for i in 0..clicks {
                run_ok("ydotool", &["click", code])?;
                if i + 1 < clicks {
                    thread::sleep(Duration::from_millis(60));
                }
            }
            return Ok(());
        }
        if crate::platform::linux::cmd_exists("xdotool") {
            let btn = xdotool_button(button);
            let repeat = clicks.to_string();
            return run_ok("xdotool", &["click", "--repeat", &repeat, "--delay", "60", btn]);
        }
        Err("No Linux pointer tool found. Install `xdotool` (X11) or `ydotool` (Wayland).".to_string())
    }

    pub(crate) fn drag_between(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        button: MouseButton,
        duration_ms: u64,
    ) -> Result<(), String> {
        hover_at(x1, y1)?;
        thread::sleep(Duration::from_millis(20));
        let steps = ((duration_ms.clamp(60, 2000)) / 25).clamp(4, 40);
        let step_delay = Duration::from_millis((duration_ms.clamp(60, 2000)) / steps);

        if use_ydotool() {
            let down = match button {
                MouseButton::Left => "0x40",
                MouseButton::Right => "0x41",
                MouseButton::Middle => "0x42",
            };
            let up = match button {
                MouseButton::Left => "0x80",
                MouseButton::Right => "0x81",
                MouseButton::Middle => "0x82",
            };
            run_ok("ydotool", &["click", down])?;
            for step in 1..=steps {
                let t = (step as f64) / (steps as f64);
                let cx = (x1 as f64 + (x2 - x1) as f64 * t).round() as i32;
                let cy = (y1 as f64 + (y2 - y1) as f64 * t).round() as i32;
                let _ = hover_at(cx, cy);
                thread::sleep(step_delay);
            }
            let _ = run_ok("ydotool", &["click", up]);
            return Ok(());
        }
        if crate::platform::linux::cmd_exists("xdotool") {
            let btn = xdotool_button(button);
            run_ok("xdotool", &["mousedown", btn])?;
            for step in 1..=steps {
                let t = (step as f64) / (steps as f64);
                let cx = (x1 as f64 + (x2 - x1) as f64 * t).round() as i32;
                let cy = (y1 as f64 + (y2 - y1) as f64 * t).round() as i32;
                let _ = hover_at(cx, cy);
                thread::sleep(step_delay);
            }
            let _ = run_ok("xdotool", &["mouseup", btn]);
            return Ok(());
        }
        Err("No Linux pointer tool found. Install `xdotool` (X11) or `ydotool` (Wayland).".to_string())
    }

    pub(crate) fn scroll_at(
        pos: Option<(i32, i32)>,
        direction: ScrollDirection,
        amount: i32,
    ) -> Result<(), String> {
        if let Some((x, y)) = pos {
            hover_at(x, y)?;
            thread::sleep(Duration::from_millis(15));
        }
        let mag = amount.abs().clamp(1, 30);
        if use_ydotool() {
            let (flag, val) = match direction {
                ScrollDirection::Up => ("-y", mag.to_string()),
                ScrollDirection::Down => ("-y", (-mag).to_string()),
                ScrollDirection::Left => ("-x", (-mag).to_string()),
                ScrollDirection::Right => ("-x", mag.to_string()),
            };
            return run_ok("ydotool", &["mousemove", "--wheel", flag, &val]);
        }
        if crate::platform::linux::cmd_exists("xdotool") {
            let btn = match direction {
                ScrollDirection::Up => "4",
                ScrollDirection::Down => "5",
                ScrollDirection::Left => "6",
                ScrollDirection::Right => "7",
            };
            let repeat = mag.to_string();
            return run_ok("xdotool", &["click", "--repeat", &repeat, btn]);
        }
        Err("No Linux pointer tool found. Install `xdotool` (X11) or `ydotool` (Wayland).".to_string())
    }

    pub(crate) fn type_text(text: &str, paste_mode: bool) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let needs_paste = paste_mode
            || text.contains('\n')
            || text.contains('\r')
            || text.contains('\t')
            || !text.is_ascii()
            || text.len() > 80;
        if needs_paste {
            return crate::clipboard::paste_via_clipboard(text);
        }
        if crate::platform::linux::is_wayland() {
            if crate::platform::linux::cmd_exists("wtype") {
                return run_ok("wtype", &[text]);
            }
            if crate::platform::linux::cmd_exists("ydotool") {
                return run_ok("ydotool", &["type", "--", text]);
            }
        }
        if crate::platform::linux::cmd_exists("xdotool") {
            return run_ok("xdotool", &["type", "--clearmodifiers", "--delay", "12", "--", text]);
        }
        Err("No Linux keyboard tool found. Install `xdotool` (X11) or `ydotool`/`wtype` (Wayland).".to_string())
    }

    pub(crate) fn press_keys(keys: &[String]) -> Result<(), String> {
        if keys.is_empty() {
            return Err("no keys provided".to_string());
        }
        for (idx, raw) in keys.iter().enumerate() {
            let specs = parse_key_chord(raw)?;
            if use_ydotool() {
                let mut args = vec!["key".to_string()];
                let mut codes = Vec::new();
                for s in &specs {
                    if let Some(code) = linux_evdev_code(s) {
                        codes.push(code);
                    } else {
                        return Err(format!("Key `{raw}` is not supported by ydotool evdev mapping"));
                    }
                }
                for &c in &codes {
                    args.push(format!("{c}:1"));
                }
                for &c in codes.iter().rev() {
                    args.push(format!("{c}:0"));
                }
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                run_ok("ydotool", &refs)?;
            } else if crate::platform::linux::cmd_exists("xdotool") {
                let combo = specs
                    .iter()
                    .map(xdotool_key_name)
                    .collect::<Vec<_>>()
                    .join("+");
                run_ok("xdotool", &["key", "--clearmodifiers", &combo])?;
            } else {
                return Err(
                    "No Linux keyboard tool found. Install `xdotool` (X11) or `ydotool` (Wayland)."
                        .to_string(),
                );
            }
            if idx + 1 < keys.len() {
                thread::sleep(Duration::from_millis(35));
            }
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod native {
    use super::{MouseButton, ScrollDirection};

    pub(crate) fn hover_at(_x: i32, _y: i32) -> Result<(), String> {
        Err("Desktop input injection is not supported on this platform.".to_string())
    }

    pub(crate) fn click_at(
        _x: i32,
        _y: i32,
        _button: MouseButton,
        _count: u8,
    ) -> Result<(), String> {
        Err("Desktop input injection is not supported on this platform.".to_string())
    }

    pub(crate) fn drag_between(
        _x1: i32,
        _y1: i32,
        _x2: i32,
        _y2: i32,
        _button: MouseButton,
        _duration_ms: u64,
    ) -> Result<(), String> {
        Err("Desktop input injection is not supported on this platform.".to_string())
    }

    pub(crate) fn scroll_at(
        _pos: Option<(i32, i32)>,
        _direction: ScrollDirection,
        _amount: i32,
    ) -> Result<(), String> {
        Err("Desktop input injection is not supported on this platform.".to_string())
    }

    pub(crate) fn type_text(_text: &str, _paste_mode: bool) -> Result<(), String> {
        Err("Desktop input injection is not supported on this platform.".to_string())
    }

    pub(crate) fn press_keys(_keys: &[String]) -> Result<(), String> {
        Err("Desktop input injection is not supported on this platform.".to_string())
    }
}

pub(crate) use native::{click_at, drag_between, hover_at, press_keys, scroll_at, type_text};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_key_chord_handles_shortcuts_and_special_keys() {
        assert_eq!(
            parse_key_chord("Ctrl+Shift+P").unwrap(),
            vec![KeySpec::Control, KeySpec::Shift, KeySpec::Unicode('P')]
        );
        assert_eq!(
            parse_key_chord("Alt+F4").unwrap(),
            vec![KeySpec::Alt, KeySpec::Function(4)]
        );
        assert_eq!(parse_key_chord("Enter").unwrap(), vec![KeySpec::Return]);
        assert_eq!(
            parse_key_chord("Cmd+v").unwrap(),
            vec![KeySpec::Meta, KeySpec::Unicode('v')]
        );
        assert!(parse_key_chord("NotARealKeyName").is_err());
    }
}
