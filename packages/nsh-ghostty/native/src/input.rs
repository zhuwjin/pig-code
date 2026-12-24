//! Keyboard, IME composition, and mouse input translation for Ghostty terminals.
//!
//! Bridges NSH's DOM-style [`nsh_core::KeyEvent`] and hidden IME input sink
//! (`SinkText`) to `ghostty_vt::key::Event` (with full Kitty keyboard protocol
//! and legacy xterm encoding on native targets, plus a pure-Rust xterm fallback
//! on `wasm32`).

use nsh_core::keymap::Modifiers;

/// Mouse button or scroll wheel event understood by the terminal engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TermMouseButton {
    /// Primary (left) mouse button.
    Left,
    /// Middle mouse button.
    Middle,
    /// Secondary (right) mouse button.
    Right,
    /// Mouse scroll wheel up.
    WheelUp,
    /// Mouse scroll wheel down.
    WheelDown,
}

/// Tracks text delivered by NSH's hidden IME `input()` sink so each change
/// emits only newly typed characters and IME compositions commit atomically.
///
/// While an input method is actively composing (`composed(true)`), intermediate
/// text updates are buffered instead of sent to the PTY. When composition ends
/// (`composed(false)`), only the delta beyond previously sent text is emitted
/// (emitting nothing when the composition was cancelled).
#[derive(Debug, Default)]
pub struct SinkText {
    sent: String,
    composing: bool,
    pending: Option<String>,
}

impl SinkText {
    /// Create an empty `SinkText` tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a new text snapshot reported by the hidden input field and
    /// return the incremental UTF-8 text that should be sent to the terminal.
    pub fn changed(&mut self, text: &str) -> String {
        if self.composing {
            self.pending = Some(text.to_owned());
            return String::new();
        }
        self.commit(text)
    }

    /// Update IME composition state (`true` when composition starts or updates,
    /// `false` when it finishes or cancels) and return any newly committed text.
    pub fn composed(&mut self, composing: bool) -> String {
        self.composing = composing;
        if composing {
            return String::new();
        }
        match self.pending.take() {
            Some(text) => self.commit(&text),
            None => String::new(),
        }
    }

    /// Whether an IME composition is currently in progress.
    pub fn is_composing(&self) -> bool {
        self.composing
    }

    /// Clear all tracked sink state.
    pub fn reset(&mut self) {
        self.sent.clear();
        self.composing = false;
        self.pending = None;
    }

    fn commit(&mut self, text: &str) -> String {
        let shared: usize = self
            .sent
            .chars()
            .zip(text.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let typed = text[shared..].to_owned();
        text.clone_into(&mut self.sent);
        typed
    }
}

/// Return macOS Command line-editing escape bytes (`Cmd+Left`, `Cmd+Right`,
/// `Cmd+Backspace`) when `apple` is true, matching Ghostty and Terminal.app.
pub fn apple_line_editing_bytes(
    key: &str,
    code: &str,
    mods: Modifiers,
    apple: bool,
) -> Option<&'static [u8]> {
    if !apple || !mods.cmd || mods.ctrl || mods.alt || mods.shift {
        return None;
    }
    match (key, code) {
        ("ArrowLeft" | "Left", _) | (_, "ArrowLeft") => Some(b"\x01"),
        ("ArrowRight" | "Right", _) | (_, "ArrowRight") => Some(b"\x05"),
        ("Backspace", _) | (_, "Backspace") => Some(b"\x15"),
        _ => None,
    }
}

/// Decide whether a `key_down` event should be encoded directly by the terminal
/// key encoder instead of waiting for text from the hidden IME `input()` sink.
///
/// - Preserves host/app shortcuts (`Cmd+C`, `Cmd+V`, `Cmd+Q`, etc. on Apple;
///   `Ctrl+Shift+C`/`V` elsewhere).
/// - Leaves IME composition sentinels (`"Process"`, `"Dead"`, `"Unidentified"`)
///   and unmodified printable text (when Kitty report-all-keys is off) to the
///   IME sink so dead keys and CJK/emoji input methods work natively.
pub fn should_handle_in_key_down(
    event: &nsh_core::KeyEvent,
    kitty_all_keys: bool,
    apple: bool,
) -> bool {
    let key = event.key.as_str();
    let code = event.code.as_str();
    let mods = event.modifiers;

    // Never hijack active IME sentinel events.
    if matches!(key, "Process" | "Dead" | "Compose" | "Unidentified") && code.is_empty() {
        return false;
    }

    // Command / Super shortcuts.
    if mods.cmd {
        if apple {
            return apple_line_editing_bytes(key, code, mods, true).is_some();
        }
        return false;
    }

    // Preserve Ctrl+Shift+C / Ctrl+Shift+V clipboard shortcuts on non-Apple desktops.
    if !apple && mods.ctrl && mods.shift && !mods.alt && matches!(key, "c" | "C" | "v" | "V") {
        return false;
    }

    // Bare modifier keys are only meaningful when Kitty report-all-keys is active.
    if is_modifier_key(key, code) {
        return kitty_all_keys;
    }

    // Non-printable navigation / editing / function keys always encode on key_down.
    if is_special_key(key, code) {
        return true;
    }

    // Control chords always encode on key_down.
    if mods.ctrl {
        return true;
    }

    // Alt/Option chords: always handle on non-Apple; on Apple let printable
    // Option+key either go through option_as_alt or IME depending on caller,
    // except when Kitty report-all-keys is requested.
    if mods.alt {
        return !apple || kitty_all_keys;
    }

    // Plain printable keys go through the hidden IME sink unless Kitty asks
    // for every key event directly.
    kitty_all_keys
}

fn is_modifier_key(key: &str, code: &str) -> bool {
    matches!(
        key,
        "Shift"
            | "Control"
            | "Alt"
            | "Meta"
            | "CapsLock"
            | "NumLock"
            | "ScrollLock"
            | "AltGraph"
            | "Fn"
            | "Super"
    ) || matches!(
        code,
        "ShiftLeft"
            | "ShiftRight"
            | "ControlLeft"
            | "ControlRight"
            | "AltLeft"
            | "AltRight"
            | "MetaLeft"
            | "MetaRight"
            | "CapsLock"
            | "NumLock"
            | "ScrollLock"
    )
}

fn is_special_key(key: &str, code: &str) -> bool {
    matches!(
        key,
        "Enter"
            | "Escape"
            | "Esc"
            | "Backspace"
            | "Tab"
            | "Delete"
            | "Del"
            | "Insert"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
            | "ArrowUp"
            | "ArrowDown"
            | "ArrowLeft"
            | "ArrowRight"
            | "Up"
            | "Down"
            | "Left"
            | "Right"
            | "Clear"
            | "Help"
            | "F1"
            | "F2"
            | "F3"
            | "F4"
            | "F5"
            | "F6"
            | "F7"
            | "F8"
            | "F9"
            | "F10"
            | "F11"
            | "F12"
            | "F13"
            | "F14"
            | "F15"
            | "F16"
            | "F17"
            | "F18"
            | "F19"
            | "F20"
            | "F21"
            | "F22"
            | "F23"
            | "F24"
    ) || matches!(
        code,
        "Enter"
            | "NumpadEnter"
            | "Escape"
            | "Backspace"
            | "Tab"
            | "Delete"
            | "Insert"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
            | "ArrowUp"
            | "ArrowDown"
            | "ArrowLeft"
            | "ArrowRight"
    )
}

/// Filter text suitable for `ghostty_vt::key::Event::set_utf8`: excludes C0
/// control characters, DEL, and Apple PUA function key codepoints.
pub fn sanitize_key_utf8(text: &str) -> Option<&str> {
    if text.is_empty() {
        return None;
    }
    if text.chars().any(|c| {
        let u = c as u32;
        u < 0x20 || u == 0x7f || (0xf700..=0xf8ff).contains(&u)
    }) {
        return None;
    }
    Some(text)
}

/// Infer the unshifted base codepoint for a DOM `code` / `key` pair.
pub fn infer_unshifted_codepoint(code: &str, key: &str) -> Option<char> {
    if let Some(rest) = code.strip_prefix("Key")
        && rest.len() == 1
        && let Some(c) = rest.chars().next()
        && c.is_ascii_alphabetic()
    {
        return Some(c.to_ascii_lowercase());
    }
    if let Some(rest) = code.strip_prefix("Digit")
        && rest.len() == 1
        && let Some(c) = rest.chars().next()
        && c.is_ascii_digit()
    {
        return Some(c);
    }
    let from_code = match code {
        "Backquote" => Some('`'),
        "Minus" => Some('-'),
        "Equal" => Some('='),
        "BracketLeft" => Some('['),
        "BracketRight" => Some(']'),
        "Backslash" | "IntlBackslash" => Some('\\'),
        "Semicolon" => Some(';'),
        "Quote" => Some('\''),
        "Comma" => Some(','),
        "Period" => Some('.'),
        "Slash" => Some('/'),
        "Space" => Some(' '),
        _ => None,
    };
    if from_code.is_some() {
        return from_code;
    }
    let mut chars = key.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if (ch as u32) < 0x20 || ch == '\x7f' {
        return None;
    }
    Some(match ch {
        'A'..='Z' => ch.to_ascii_lowercase(),
        '!' => '1',
        '@' => '2',
        '#' => '3',
        '$' => '4',
        '%' => '5',
        '^' => '6',
        '&' => '7',
        '*' => '8',
        '(' => '9',
        ')' => '0',
        '_' => '-',
        '+' => '=',
        '{' => '[',
        '}' => ']',
        '|' => '\\',
        ':' => ';',
        '"' => '\'',
        '<' => ',',
        '>' => '.',
        '?' => '/',
        '~' => '`',
        other => other,
    })
}

/// Convert NSH [`Modifiers`] (plus optional DOM `code` side hint) into
/// `ghostty_vt::key::Mods`.
#[cfg(not(target_arch = "wasm32"))]
pub fn to_ghostty_mods(mods: Modifiers, code: &str) -> ghostty_vt::key::Mods {
    use ghostty_vt::key::Mods;
    let mut out = Mods::empty();
    if mods.shift {
        out |= Mods::SHIFT;
        if code == "ShiftRight" {
            out |= Mods::SHIFT_SIDE;
        }
    }
    if mods.ctrl {
        out |= Mods::CTRL;
        if code == "ControlRight" {
            out |= Mods::CTRL_SIDE;
        }
    }
    if mods.alt {
        out |= Mods::ALT;
        if code == "AltRight" {
            out |= Mods::ALT_SIDE;
        }
    }
    if mods.cmd {
        out |= Mods::SUPER;
        if code == "MetaRight" {
            out |= Mods::SUPER_SIDE;
        }
    }
    out
}

/// Map a DOM `KeyboardEvent.code` (falling back to logical `key`) to a
/// `ghostty_vt::key::Key`.
#[cfg(not(target_arch = "wasm32"))]
pub fn dom_to_ghostty_key(code: &str, key: &str) -> ghostty_vt::key::Key {
    use ghostty_vt::key::Key;

    match code {
        "Backquote" => return Key::Backquote,
        "Backslash" => return Key::Backslash,
        "BracketLeft" => return Key::BracketLeft,
        "BracketRight" => return Key::BracketRight,
        "Comma" => return Key::Comma,
        "Digit0" => return Key::Digit0,
        "Digit1" => return Key::Digit1,
        "Digit2" => return Key::Digit2,
        "Digit3" => return Key::Digit3,
        "Digit4" => return Key::Digit4,
        "Digit5" => return Key::Digit5,
        "Digit6" => return Key::Digit6,
        "Digit7" => return Key::Digit7,
        "Digit8" => return Key::Digit8,
        "Digit9" => return Key::Digit9,
        "Equal" => return Key::Equal,
        "IntlBackslash" => return Key::IntlBackslash,
        "IntlRo" => return Key::IntlRo,
        "IntlYen" => return Key::IntlYen,
        "KeyA" => return Key::A,
        "KeyB" => return Key::B,
        "KeyC" => return Key::C,
        "KeyD" => return Key::D,
        "KeyE" => return Key::E,
        "KeyF" => return Key::F,
        "KeyG" => return Key::G,
        "KeyH" => return Key::H,
        "KeyI" => return Key::I,
        "KeyJ" => return Key::J,
        "KeyK" => return Key::K,
        "KeyL" => return Key::L,
        "KeyM" => return Key::M,
        "KeyN" => return Key::N,
        "KeyO" => return Key::O,
        "KeyP" => return Key::P,
        "KeyQ" => return Key::Q,
        "KeyR" => return Key::R,
        "KeyS" => return Key::S,
        "KeyT" => return Key::T,
        "KeyU" => return Key::U,
        "KeyV" => return Key::V,
        "KeyW" => return Key::W,
        "KeyX" => return Key::X,
        "KeyY" => return Key::Y,
        "KeyZ" => return Key::Z,
        "Minus" => return Key::Minus,
        "Period" => return Key::Period,
        "Quote" => return Key::Quote,
        "Semicolon" => return Key::Semicolon,
        "Slash" => return Key::Slash,
        "AltLeft" => return Key::AltLeft,
        "AltRight" => return Key::AltRight,
        "Backspace" => return Key::Backspace,
        "CapsLock" => return Key::CapsLock,
        "ContextMenu" => return Key::ContextMenu,
        "ControlLeft" => return Key::ControlLeft,
        "ControlRight" => return Key::ControlRight,
        "Enter" => return Key::Enter,
        "MetaLeft" => return Key::MetaLeft,
        "MetaRight" => return Key::MetaRight,
        "ShiftLeft" => return Key::ShiftLeft,
        "ShiftRight" => return Key::ShiftRight,
        "Space" => return Key::Space,
        "Tab" => return Key::Tab,
        "Convert" => return Key::Convert,
        "KanaMode" => return Key::KanaMode,
        "NonConvert" => return Key::NonConvert,
        "Delete" => return Key::Delete,
        "End" => return Key::End,
        "Help" => return Key::Help,
        "Home" => return Key::Home,
        "Insert" => return Key::Insert,
        "PageDown" => return Key::PageDown,
        "PageUp" => return Key::PageUp,
        "ArrowDown" => return Key::ArrowDown,
        "ArrowLeft" => return Key::ArrowLeft,
        "ArrowRight" => return Key::ArrowRight,
        "ArrowUp" => return Key::ArrowUp,
        "NumLock" => return Key::NumLock,
        "Numpad0" => return Key::Numpad0,
        "Numpad1" => return Key::Numpad1,
        "Numpad2" => return Key::Numpad2,
        "Numpad3" => return Key::Numpad3,
        "Numpad4" => return Key::Numpad4,
        "Numpad5" => return Key::Numpad5,
        "Numpad6" => return Key::Numpad6,
        "Numpad7" => return Key::Numpad7,
        "Numpad8" => return Key::Numpad8,
        "Numpad9" => return Key::Numpad9,
        "NumpadAdd" => return Key::NumpadAdd,
        "NumpadBackspace" => return Key::NumpadBackspace,
        "NumpadClear" => return Key::NumpadClear,
        "NumpadClearEntry" => return Key::NumpadClearEntry,
        "NumpadComma" => return Key::NumpadComma,
        "NumpadDecimal" => return Key::NumpadDecimal,
        "NumpadDivide" => return Key::NumpadDivide,
        "NumpadEnter" => return Key::NumpadEnter,
        "NumpadEqual" => return Key::NumpadEqual,
        "NumpadMultiply" => return Key::NumpadMultiply,
        "NumpadParenLeft" => return Key::NumpadParenLeft,
        "NumpadParenRight" => return Key::NumpadParenRight,
        "NumpadSubtract" => return Key::NumpadSubtract,
        "Escape" => return Key::Escape,
        "F1" => return Key::F1,
        "F2" => return Key::F2,
        "F3" => return Key::F3,
        "F4" => return Key::F4,
        "F5" => return Key::F5,
        "F6" => return Key::F6,
        "F7" => return Key::F7,
        "F8" => return Key::F8,
        "F9" => return Key::F9,
        "F10" => return Key::F10,
        "F11" => return Key::F11,
        "F12" => return Key::F12,
        "F13" => return Key::F13,
        "F14" => return Key::F14,
        "F15" => return Key::F15,
        "F16" => return Key::F16,
        "F17" => return Key::F17,
        "F18" => return Key::F18,
        "F19" => return Key::F19,
        "F20" => return Key::F20,
        "F21" => return Key::F21,
        "F22" => return Key::F22,
        "F23" => return Key::F23,
        "F24" => return Key::F24,
        "F25" => return Key::F25,
        "PrintScreen" => return Key::PrintScreen,
        "ScrollLock" => return Key::ScrollLock,
        "Pause" => return Key::Pause,
        _ => {}
    }

    match key {
        "Enter" => Key::Enter,
        "Escape" | "Esc" => Key::Escape,
        "Backspace" => Key::Backspace,
        "Tab" => Key::Tab,
        "Delete" | "Del" => Key::Delete,
        "Insert" => Key::Insert,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "ArrowUp" | "Up" => Key::ArrowUp,
        "ArrowDown" | "Down" => Key::ArrowDown,
        "ArrowLeft" | "Left" => Key::ArrowLeft,
        "ArrowRight" | "Right" => Key::ArrowRight,
        " " => Key::Space,
        "Shift" => Key::ShiftLeft,
        "Control" => Key::ControlLeft,
        "Alt" => Key::AltLeft,
        "Meta" | "Super" => Key::MetaLeft,
        "CapsLock" => Key::CapsLock,
        "NumLock" => Key::NumLock,
        "ScrollLock" => Key::ScrollLock,
        "Help" => Key::Help,
        "ContextMenu" => Key::ContextMenu,
        "PrintScreen" => Key::PrintScreen,
        "Pause" => Key::Pause,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        "F13" => Key::F13,
        "F14" => Key::F14,
        "F15" => Key::F15,
        "F16" => Key::F16,
        "F17" => Key::F17,
        "F18" => Key::F18,
        "F19" => Key::F19,
        "F20" => Key::F20,
        "F21" => Key::F21,
        "F22" => Key::F22,
        "F23" => Key::F23,
        "F24" => Key::F24,
        other => match infer_unshifted_codepoint("", other) {
            Some('a') => Key::A,
            Some('b') => Key::B,
            Some('c') => Key::C,
            Some('d') => Key::D,
            Some('e') => Key::E,
            Some('f') => Key::F,
            Some('g') => Key::G,
            Some('h') => Key::H,
            Some('i') => Key::I,
            Some('j') => Key::J,
            Some('k') => Key::K,
            Some('l') => Key::L,
            Some('m') => Key::M,
            Some('n') => Key::N,
            Some('o') => Key::O,
            Some('p') => Key::P,
            Some('q') => Key::Q,
            Some('r') => Key::R,
            Some('s') => Key::S,
            Some('t') => Key::T,
            Some('u') => Key::U,
            Some('v') => Key::V,
            Some('w') => Key::W,
            Some('x') => Key::X,
            Some('y') => Key::Y,
            Some('z') => Key::Z,
            Some('0') => Key::Digit0,
            Some('1') => Key::Digit1,
            Some('2') => Key::Digit2,
            Some('3') => Key::Digit3,
            Some('4') => Key::Digit4,
            Some('5') => Key::Digit5,
            Some('6') => Key::Digit6,
            Some('7') => Key::Digit7,
            Some('8') => Key::Digit8,
            Some('9') => Key::Digit9,
            Some('`') => Key::Backquote,
            Some('-') => Key::Minus,
            Some('=') => Key::Equal,
            Some('[') => Key::BracketLeft,
            Some(']') => Key::BracketRight,
            Some('\\') => Key::Backslash,
            Some(';') => Key::Semicolon,
            Some('\'') => Key::Quote,
            Some(',') => Key::Comma,
            Some('.') => Key::Period,
            Some('/') => Key::Slash,
            Some(' ') => Key::Space,
            _ => Key::Unidentified,
        },
    }
}

/// Build a `ghostty_vt::key::Event` from normalized DOM key parameters.
#[cfg(not(target_arch = "wasm32"))]
pub fn build_ghostty_key_event(
    key: &str,
    code: &str,
    mods: Modifiers,
    pressed: bool,
    repeat: bool,
    text: Option<&str>,
) -> ghostty_vt::error::Result<ghostty_vt::key::Event> {
    use ghostty_vt::key::{Action, Event, Mods};

    let mut ev = Event::new()?;
    let action = if !pressed {
        Action::Release
    } else if repeat {
        Action::Repeat
    } else {
        Action::Press
    };
    ev.set_action(action);
    ev.set_key(dom_to_ghostty_key(code, key));
    ev.set_mods(to_ghostty_mods(mods, code));

    let unshifted = infer_unshifted_codepoint(code, key);
    if let Some(cp) = unshifted {
        ev.set_unshifted_codepoint(cp);
    }

    // Determine printable UTF-8 payload (unmodified text for non-ctrl/cmd keys,
    // or explicit caller-provided text filtered against control characters).
    let raw_utf8 = text.or_else(|| {
        if key.chars().count() == 1 {
            Some(key)
        } else {
            None
        }
    });
    let utf8 = raw_utf8.and_then(sanitize_key_utf8);
    if !mods.ctrl && !mods.cmd {
        ev.set_utf8(utf8);
        if mods.shift && utf8.is_some() {
            ev.set_consumed_mods(Mods::SHIFT);
        }
    } else {
        ev.set_utf8(Option::<&str>::None);
    }

    Ok(ev)
}

/// Pure-Rust xterm legacy key encoder used on `wasm32` targets (and available
/// for cross-platform fallback testing).
pub fn encode_key_legacy(
    key: &str,
    code: &str,
    mods: Modifiers,
    pressed: bool,
    text: Option<&str>,
    application_cursor: bool,
    apple: bool,
) -> Vec<u8> {
    if !pressed {
        return Vec::new();
    }

    if let Some(bytes) = apple_line_editing_bytes(key, code, mods, apple) {
        return bytes.to_vec();
    }

    let csi_mod = xterm_modifier_param(mods);

    let cursor_key = |suffix: char| -> Vec<u8> {
        if let Some(m) = csi_mod {
            format!("\x1b[1;{m}{suffix}").into_bytes()
        } else if application_cursor {
            format!("\x1bO{suffix}").into_bytes()
        } else {
            format!("\x1b[{suffix}").into_bytes()
        }
    };

    let tilde_key = |num: u8| -> Vec<u8> {
        if let Some(m) = csi_mod {
            format!("\x1b[{num};{m}~").into_bytes()
        } else {
            format!("\x1b[{num}~").into_bytes()
        }
    };

    let ss3_fn = |suffix: char| -> Vec<u8> {
        if let Some(m) = csi_mod {
            format!("\x1b[1;{m}{suffix}").into_bytes()
        } else {
            format!("\x1bO{suffix}").into_bytes()
        }
    };

    match key {
        "Enter" => {
            return if mods.alt {
                b"\x1b\r".to_vec()
            } else {
                b"\r".to_vec()
            };
        }
        "Tab" => {
            return if mods.shift {
                b"\x1b[Z".to_vec()
            } else if mods.alt {
                b"\x1b\t".to_vec()
            } else {
                b"\t".to_vec()
            };
        }
        "Backspace" => {
            return if mods.alt {
                b"\x1b\x7f".to_vec()
            } else if mods.ctrl {
                b"\x08".to_vec()
            } else {
                b"\x7f".to_vec()
            };
        }
        "Escape" | "Esc" => return b"\x1b".to_vec(),
        "ArrowUp" | "Up" => return cursor_key('A'),
        "ArrowDown" | "Down" => return cursor_key('B'),
        "ArrowRight" | "Right" => {
            if mods.alt && !mods.ctrl && !mods.shift {
                return b"\x1bf".to_vec();
            }
            return cursor_key('C');
        }
        "ArrowLeft" | "Left" => {
            if mods.alt && !mods.ctrl && !mods.shift {
                return b"\x1bb".to_vec();
            }
            return cursor_key('D');
        }
        "Home" => return cursor_key('H'),
        "End" => return cursor_key('F'),
        "Insert" => return tilde_key(2),
        "Delete" | "Del" => return tilde_key(3),
        "PageUp" => return tilde_key(5),
        "PageDown" => return tilde_key(6),
        "F1" => return ss3_fn('P'),
        "F2" => return ss3_fn('Q'),
        "F3" => return ss3_fn('R'),
        "F4" => return ss3_fn('S'),
        "F5" => return tilde_key(15),
        "F6" => return tilde_key(17),
        "F7" => return tilde_key(18),
        "F8" => return tilde_key(19),
        "F9" => return tilde_key(20),
        "F10" => return tilde_key(21),
        "F11" => return tilde_key(23),
        "F12" => return tilde_key(24),
        _ => {}
    }

    // Ctrl + character mapping (C0 control codes).
    if mods.ctrl && !mods.cmd {
        if let Some(ch) = infer_unshifted_codepoint(code, key) {
            let ctrl_byte = match ch {
                'a'..='z' => Some((ch as u8) - b'a' + 1),
                '@' | ' ' | '2' => Some(0x00),
                '[' | '3' => Some(0x1b),
                '\\' | '4' => Some(0x1c),
                ']' | '5' => Some(0x1d),
                '^' | '6' => Some(0x1e),
                '_' | '/' | '7' => Some(0x1f),
                '?' | '8' => Some(0x7f),
                _ => None,
            };
            if let Some(b) = ctrl_byte {
                return if mods.alt { vec![0x1b, b] } else { vec![b] };
            }
        }
        return Vec::new();
    }

    if mods.cmd {
        return Vec::new();
    }

    let emitted = text.and_then(sanitize_key_utf8).or_else(|| {
        (key.chars().count() == 1)
            .then_some(key)
            .and_then(sanitize_key_utf8)
    });

    if let Some(s) = emitted {
        let mut out = Vec::with_capacity(s.len() + usize::from(mods.alt));
        if mods.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(s.as_bytes());
        return out;
    }

    Vec::new()
}

fn xterm_modifier_param(mods: Modifiers) -> Option<u8> {
    let mut bits = 0u8;
    if mods.shift {
        bits |= 1;
    }
    if mods.alt {
        bits |= 2;
    }
    if mods.ctrl {
        bits |= 4;
    }
    if mods.cmd {
        bits |= 8;
    }
    (bits > 0).then_some(bits + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sink_text_commits_and_cancels_ime_cleanly() {
        let mut sink = SinkText::new();
        assert_eq!(sink.changed("a"), "a");
        assert_eq!(sink.changed("ab"), "b");

        // Composition starts: intermediate text is held back.
        assert_eq!(sink.composed(true), "");
        assert_eq!(sink.changed("abn"), "");
        assert_eq!(sink.changed("abni"), "");
        assert_eq!(sink.changed("ab\u{4f60}"), "");
        // Composition commits: emits only the committed CJK char.
        assert_eq!(sink.composed(false), "\u{4f60}");

        // Cancelled composition emits nothing.
        assert_eq!(sink.composed(true), "");
        assert_eq!(sink.changed("ab\u{4f60}h"), "");
        assert_eq!(sink.changed("ab\u{4f60}"), "");
        assert_eq!(sink.composed(false), "");
    }

    #[test]
    fn apple_line_editing_shortcuts() {
        let cmd = Modifiers {
            cmd: true,
            ..Default::default()
        };
        assert_eq!(
            apple_line_editing_bytes("ArrowLeft", "ArrowLeft", cmd, true),
            Some(&b"\x01"[..])
        );
        assert_eq!(
            apple_line_editing_bytes("ArrowRight", "ArrowRight", cmd, true),
            Some(&b"\x05"[..])
        );
        assert_eq!(
            apple_line_editing_bytes("Backspace", "Backspace", cmd, true),
            Some(&b"\x15"[..])
        );
        assert_eq!(
            apple_line_editing_bytes("ArrowLeft", "ArrowLeft", cmd, false),
            None
        );
    }

    #[test]
    fn legacy_encoder_arrows_and_ctrl_c() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(
            encode_key_legacy("c", "KeyC", ctrl, true, None, false, true),
            b"\x03"
        );
        assert_eq!(
            encode_key_legacy(
                "ArrowUp",
                "ArrowUp",
                Modifiers::default(),
                true,
                None,
                false,
                true
            ),
            b"\x1b[A"
        );
        assert_eq!(
            encode_key_legacy(
                "ArrowUp",
                "ArrowUp",
                Modifiers::default(),
                true,
                None,
                true,
                true
            ),
            b"\x1bOA"
        );
    }
}
