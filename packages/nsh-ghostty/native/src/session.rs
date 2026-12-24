//! Headless native JS/TS session bridge (`GhosttySession`), utility module (`Ghostty`),
//! and optional desktop PTY handle (`GhosttyPty`).
//!
//! These types are exported from `"nsh-ghostty/native"` so TypeScript/JS applications,
//! Mini-Programs, WebGL 2 renderers, HarmonyOS hosts, and headless test suites can drive
//! `libghostty-vt` directly without mounting a UI component.

use nsh_core::JsonValue;
use nsh_core::element::PropEnum;
use nsh_core::keymap::Modifiers;
use nsh_core::prelude::{class, module};
use serde_json::json;

use crate::engine::{GhosttyEngine, GhosttyEvent};
use crate::theme::{Rgb, TerminalTheme, TerminalThemeName};

/// Parse a JS/TS theme preset string into [`TerminalThemeName`], defaulting to [`TerminalThemeName::Auto`].
fn parse_theme_name(name: &str) -> TerminalThemeName {
    match name.trim().to_ascii_lowercase().as_str() {
        "auto" => TerminalThemeName::Auto,
        "ghostty-dark" | "ghosttydark" => TerminalThemeName::GhosttyDark,
        "ghostty-light" | "ghosttylight" => TerminalThemeName::GhosttyLight,
        "tokyo-night" | "tokyonight" => TerminalThemeName::TokyoNight,
        "catppuccin-mocha" | "catppuccinmocha" => TerminalThemeName::CatppuccinMocha,
        "solarized-dark" | "solarizeddark" => TerminalThemeName::SolarizedDark,
        "solarized-light" | "solarizedlight" => TerminalThemeName::SolarizedLight,
        "gruvbox-dark" | "gruvboxdark" => TerminalThemeName::GruvboxDark,
        _ => TerminalThemeName::Auto,
    }
}

/// Convert a [`GhosttyEvent`] into its JSON wire representation returned by [`GhosttySession::drain_events`].
fn event_to_json(event: GhosttyEvent) -> JsonValue {
    match event {
        GhosttyEvent::TitleChanged(title) => json!({
            "type": "title",
            "title": title,
        }),
        GhosttyEvent::PwdChanged(pwd) => json!({
            "type": "pwd",
            "pwd": pwd,
        }),
        GhosttyEvent::Bell => json!({
            "type": "bell",
        }),
        GhosttyEvent::PtyWrite(bytes) => {
            let data = String::from_utf8_lossy(&bytes).into_owned();
            json!({
                "type": "ptyWrite",
                "data": data,
                "bytes": bytes,
            })
        }
        GhosttyEvent::ClipboardWrite { text } => json!({
            "type": "clipboardWrite",
            "text": text,
        }),
        GhosttyEvent::ClipboardRead { location } => json!({
            "type": "clipboardRead",
            "location": location,
        }),
        GhosttyEvent::DesktopNotification { title, body } => json!({
            "type": "notification",
            "title": title,
            "body": body,
        }),
        GhosttyEvent::ProgressReport { state, progress } => json!({
            "type": "progress",
            "state": state,
            "progress": progress,
        }),
        GhosttyEvent::RenderHold(held) => json!({
            "type": "renderHold",
            "held": held,
        }),
    }
}

/// Headless Ghostty (`libghostty-vt`) terminal session for direct VT processing, input encoding,
/// scrollback search, binary snapshots, and `GHFR` GPU frame packet generation.
#[class]
pub struct GhosttySession {
    engine: GhosttyEngine,
    theme: TerminalTheme,
    pending_events: Vec<GhosttyEvent>,
}

#[class]
impl GhosttySession {
    /// Create a new headless Ghostty terminal session with `cols` columns, `rows` rows,
    /// and a maximum of `scrollback` retained scrollback lines.
    pub fn new(cols: u32, rows: u32, scrollback: u32) -> Self {
        let cols = cols.clamp(1, u16::MAX as u32) as u16;
        let rows = rows.clamp(1, u16::MAX as u32) as u16;
        let theme = TerminalTheme::default();
        let engine = GhosttyEngine::new(cols, rows, scrollback as usize, theme.clone());
        Self {
            engine,
            theme,
            pending_events: Vec::new(),
        }
    }

    /// Feed a UTF-8 string containing text and/or VT escape sequences into the terminal.
    pub fn write(&mut self, data: String) {
        if data.is_empty() {
            return;
        }
        let events = self.engine.feed(data.as_bytes());
        self.pending_events.extend(events);
    }

    /// Feed raw bytes (which may split multi-byte UTF-8 or VT sequences across chunks) into the terminal.
    pub fn write_bytes(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let events = self.engine.feed(&bytes);
        self.pending_events.extend(events);
    }

    /// Resize the terminal grid to `cols` x `rows` cells with the given cell pixel dimensions.
    pub fn resize(&mut self, cols: u32, rows: u32, cell_width_px: u32, cell_height_px: u32) {
        let cols = cols.clamp(1, u16::MAX as u32) as u16;
        let rows = rows.clamp(1, u16::MAX as u32) as u16;
        self.engine
            .resize(cols, rows, cell_width_px, cell_height_px);
    }

    /// Perform a full terminal reset (RIS), clearing the screen, scrollback, modes, and queued events.
    pub fn reset(&mut self) {
        self.engine.reset();
        self.pending_events.clear();
    }

    /// Clear retained scrollback history while keeping the active viewport intact.
    pub fn clear_scrollback(&mut self) {
        self.engine.clear_scrollback();
    }

    /// Switch the session's active color theme preset (`"auto"`, `"ghostty-dark"`, `"tokyo-night"`, etc.).
    pub fn set_theme(&mut self, name: String, dark: bool) {
        let preset = parse_theme_name(&name);
        self.theme = TerminalTheme::from_name(preset, dark);
        self.engine.set_theme(self.theme.clone());
    }

    /// Drain all queued terminal events emitted since the last call as a JSON array of event objects.
    pub fn drain_events(&mut self) -> JsonValue {
        let drained: Vec<JsonValue> = self.pending_events.drain(..).map(event_to_json).collect();
        JsonValue::Array(drained)
    }

    /// Return the plain text currently visible on the active screen.
    pub fn screen_text(&self) -> String {
        self.engine.screen_text()
    }

    /// Return the full plain text across scrollback history and the active screen.
    pub fn full_text(&self) -> String {
        self.engine.full_text()
    }

    /// Return a single 0-based line from the full terminal buffer, or an empty string if out of range.
    pub fn line(&self, index: u32) -> String {
        self.engine.line(index as usize)
    }

    /// Return the total number of lines across scrollback and the active screen.
    pub fn line_count(&self) -> u32 {
        self.engine.line_count().min(u32::MAX as usize) as u32
    }

    /// Return the current cursor position, visibility, blink state, and shape as a JSON object.
    pub fn cursor(&mut self) -> JsonValue {
        let frame = self.engine.frame();
        let c = &frame.cursor;
        json!({
            "col": c.col,
            "row": c.row,
            "visible": c.visible,
            "inViewport": c.in_viewport,
            "blinking": c.blinking,
            "style": c.style.js_name(),
            "atWideTail": c.at_wide_tail,
        })
    }

    /// Return active terminal protocol modes (alt-screen, mouse tracking, focus reporting, paste, Kitty keys).
    pub fn modes(&self) -> JsonValue {
        json!({
            "alternateScreen": self.engine.is_alternate_screen(),
            "mouseTracking": self.engine.is_mouse_tracking(),
            "altScroll": self.engine.is_alt_scroll(),
            "focusReporting": self.engine.is_focus_reporting(),
            "bracketedPaste": self.engine.is_bracketed_paste(),
            "kittyReportAllKeys": self.engine.is_kitty_report_all_keys(),
        })
    }

    /// Return the current viewport scrollbar geometry (`total`, `offset`, `len`, `atBottom`).
    pub fn scrollbar(&self) -> JsonValue {
        let sb = self.engine.scrollbar();
        json!({
            "total": sb.total,
            "offset": sb.offset,
            "len": sb.len,
            "atBottom": sb.at_bottom(),
        })
    }

    /// Scroll the viewport by `delta` lines (negative scrolls up into scrollback, positive scrolls down).
    pub fn scroll(&mut self, delta: i32) {
        self.engine.scroll_lines(delta);
    }

    /// Scroll the viewport to the oldest line in scrollback history.
    pub fn scroll_to_top(&mut self) {
        self.engine.scroll_to_top();
    }

    /// Scroll the viewport back to the live bottom row.
    pub fn scroll_to_bottom(&mut self) {
        self.engine.scroll_to_bottom();
    }

    /// Search scrollback and active screen for `query`, returning matched spans as a JSON array.
    pub fn search(&mut self, query: String) -> JsonValue {
        let (total, active_idx) = self.engine.search(&query);
        let frame = self.engine.frame();
        if !frame.search_highlights.is_empty() {
            let items: Vec<JsonValue> = frame
                .search_highlights
                .iter()
                .map(|h| {
                    json!({
                        "row": h.row,
                        "startCol": h.start_col,
                        "endCol": h.end_col,
                        "active": h.active,
                    })
                })
                .collect();
            return JsonValue::Array(items);
        }
        // If all matches lie outside the current viewport, still report each match index so callers
        // receive an array whose length reflects the total match count.
        let items: Vec<JsonValue> = (0..total)
            .map(|idx| {
                json!({
                    "index": idx,
                    "active": active_idx == Some(idx),
                })
            })
            .collect();
        JsonValue::Array(items)
    }

    /// Clear the active search query and remove all search highlights.
    pub fn clear_search(&mut self) {
        self.engine.clear_search();
    }

    /// Encode a DOM-style keyboard event into terminal VT / Kitty keyboard protocol bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_key(
        &mut self,
        key: String,
        code: String,
        shift: bool,
        ctrl: bool,
        alt: bool,
        meta: bool,
        pressed: bool,
        text: Option<String>,
    ) -> Vec<u8> {
        let mods = Modifiers {
            ctrl,
            alt,
            shift,
            cmd: meta,
            ..Default::default()
        };
        self.engine.encode_key(
            &key,
            &code,
            mods,
            pressed,
            false,
            text.as_deref(),
            cfg!(target_os = "macos"),
        )
    }

    /// Encode clipboard paste text into terminal bytes, honoring bracketed paste mode (`?2004h`).
    pub fn encode_paste(&self, text: String) -> Vec<u8> {
        self.engine.encode_paste(&text)
    }

    /// Encode a focus-in (`CSI I`) or focus-out (`CSI O`) report when focus mode (`?1004h`) is active.
    pub fn encode_focus(&self, focused: bool) -> Vec<u8> {
        self.engine.encode_focus(focused)
    }

    /// Encode the current terminal frame into a compact binary `GHFR` GPU frame packet (`Uint8Array`)
    /// for WebGL 2, Mini-Program, HarmonyOS, or custom GPU surface renderers.
    pub fn gpu_packet(&mut self) -> Vec<u8> {
        let frame = self.engine.frame();
        let scene = crate::gpu::scene::build_default_gpu_scene(&frame, &self.theme);
        crate::gpu::packet::encode_packet(&scene)
    }

    /// Capture a serialized binary VT state snapshot of this terminal session.
    pub fn snapshot(&self) -> Vec<u8> {
        self.engine.snapshot()
    }

    /// Restore a previously captured binary VT state snapshot, returning `true` on success.
    pub fn restore_snapshot(&mut self, bytes: Vec<u8>) -> bool {
        self.engine.restore_snapshot(&bytes)
    }

    /// Return the current terminal window title set via OSC 0 / OSC 2.
    pub fn title(&self) -> String {
        self.engine.title()
    }

    /// Return the current working directory reported via OSC 7.
    pub fn pwd(&self) -> String {
        self.engine.pwd()
    }

    /// Apply a custom JSON color theme override on top of the active theme, returning `true` on success.
    pub fn set_custom_theme(&mut self, json: String) -> bool {
        match self.engine.set_custom_theme_json(&json) {
            Ok(()) => {
                self.theme = self.engine.theme().clone();
                true
            }
            Err(_) => false,
        }
    }

    /// Jump the viewport to the previous OSC 133 semantic shell prompt, returning `true` if moved.
    pub fn jump_to_prev_prompt(&mut self) -> bool {
        self.engine.jump_to_prev_prompt()
    }

    /// Jump the viewport to the next OSC 133 semantic shell prompt, returning `true` if moved.
    pub fn jump_to_next_prompt(&mut self) -> bool {
        self.engine.jump_to_next_prompt()
    }

    /// Select the OSC 133 command output block containing viewport cell `(col, row)` and return its text.
    pub fn select_command_output(&mut self, col: u32, row: u32) -> String {
        let col = col.min(u16::MAX as u32) as u16;
        let row = row.min(u16::MAX as u32) as u16;
        self.engine.select_command_output(col, row)
    }

    /// Detect an OSC 8 hyperlink, URL, or `path:line[:col]` file reference at viewport cell `(col, row)`.
    pub fn link_at(&self, col: u32, row: u32) -> Option<String> {
        let col = col.min(u16::MAX as u32) as u16;
        let row = row.min(u16::MAX as u32) as u16;
        self.engine.detect_link_at(col, row).map(|link| link.url)
    }

    /// Return the number of currently active Kitty Graphics and injected inline images.
    pub fn kitty_image_count(&self) -> u32 {
        self.engine.kitty_image_count().min(u32::MAX as usize) as u32
    }

    /// Inject a raw RGBA8 inline image at viewport cell `(col, row)` spanning `cols` x `rows` cells,
    /// returning its assigned image ID (or `0` if dimensions or buffer length are invalid).
    #[allow(clippy::too_many_arguments)]
    pub fn inject_inline_image_rgba(
        &mut self,
        col: u32,
        row: u32,
        cols: u32,
        rows: u32,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> u32 {
        let col = col.min(u16::MAX as u32) as u16;
        let row = row.min(u16::MAX as u32) as u16;
        let cols = cols.clamp(1, u16::MAX as u32) as u16;
        let rows = rows.clamp(1, u16::MAX as u32) as u16;
        self.engine
            .inject_inline_image_rgba(col, row, cols, rows, width, height, rgba)
    }

    /// Encode an OSC 52 clipboard read reply (`ESC ] 52 ; c ; <base64> ESC \`) for the given clipboard text.
    pub fn reply_clipboard_read(&self, text: String) -> Vec<u8> {
        self.engine.encode_clipboard_read_reply(&text)
    }
}

/// Static utility module exposing `libghostty-vt` runtime diagnostics, GPU backend info,
/// capability flags, paste safety validation, color parsing, and bundled terminfo/shell-integration paths.
#[module]
pub struct Ghostty;

#[module]
impl Ghostty {
    /// Return the active VT emulation backend identifier (`"libghostty-vt"` on all native targets, `"vte-fallback"` on `wasm32`).
    pub fn backend() -> String {
        #[cfg(not(target_arch = "wasm32"))]
        {
            "libghostty-vt".to_owned()
        }
        #[cfg(target_arch = "wasm32")]
        {
            "vte-fallback".to_owned()
        }
    }

    /// Return the active GPU rendering backend identifier (registered native surface, hardware `wgpu` adapter, or `"canvas-fallback"`).
    pub fn gpu_backend() -> String {
        crate::gpu::registry::active_surface_backend()
            .or_else(crate::gpu::probe_gpu_backend)
            .unwrap_or_else(|| "canvas-fallback".to_owned())
    }

    /// Return the linked `libghostty-vt` version string on all native targets, or `"vte-fallback"` on `wasm32`.
    pub fn version() -> String {
        #[cfg(not(target_arch = "wasm32"))]
        {
            ghostty_vt::build_info::version_string()
                .unwrap_or_else(|_| ghostty_vt::build_info::pinned_version())
                .to_owned()
        }
        #[cfg(target_arch = "wasm32")]
        {
            "vte-fallback".to_owned()
        }
    }

    /// Return a JSON object describing all terminal, GPU, graphics, shaping, and platform capabilities enabled in this build.
    pub fn capabilities() -> JsonValue {
        json!({
            "vtBackend": Self::backend(),
            "vtVersion": Self::version(),
            "gpuBackend": Self::gpu_backend(),
            "kittyGraphics": true,
            "colorEmoji": true,
            "ligatures": true,
            "osc133Prompts": true,
            "autoLinks": true,
            "postProcessShader": cfg!(all(feature = "gpu", not(target_arch = "wasm32"))),
            "clipboardRead": true,
            "pty": cfg!(all(feature = "pty", not(target_arch = "wasm32"))),
        })
    }

    /// Check whether `text` is safe to paste without injecting newlines or breaking out of bracketed paste mode.
    pub fn is_paste_safe(text: String) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            ghostty_vt::paste::is_safe(&text)
        }
        #[cfg(target_arch = "wasm32")]
        {
            !text.contains('\n') && !text.contains("\x1b[201~")
        }
    }

    /// Parse a `#rgb`, `#rrggbb`, X11 `rgb:r/g/b`, X11 named, or CSS color string into lowercase `#rrggbb` hex.
    pub fn parse_color(input: String) -> Option<String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(c) = ghostty_vt::style::RgbColor::parse(trimmed) {
            return Some(Rgb(c.r, c.g, c.b).to_hex());
        }
        Rgb::parse(trimmed).map(Rgb::to_hex)
    }

    /// Return the filesystem directory containing Ghostty's bundled `xterm-ghostty` terminfo database, if available.
    pub fn terminfo_dir() -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            ghostty_vt::terminfo::dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }

    /// Return the filesystem directory containing Ghostty's bundled shell integration scripts, if available.
    pub fn shell_integration_dir() -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            ghostty_vt::shell_integration::resources_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }
}

/// Non-blocking desktop pseudo-terminal (`portable-pty`) session handle for spawning local shells
/// and command-line programs with Ghostty terminfo and TrueColor environment defaults.
#[cfg(all(feature = "pty", not(target_arch = "wasm32")))]
#[class]
pub struct GhosttyPty {
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Option<Box<dyn std::io::Write + Send>>,
    child: std::sync::Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    alive: std::sync::atomic::AtomicBool,
}

#[cfg(all(feature = "pty", not(target_arch = "wasm32")))]
#[class]
impl GhosttyPty {
    /// Spawn `program` with `args` inside a new pseudo-terminal sized to `cols` x `rows` cells
    /// in optional working directory `cwd`.
    pub fn spawn(
        program: String,
        args: Vec<String>,
        cols: u32,
        rows: u32,
        cwd: Option<String>,
    ) -> Result<Self, String> {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        use std::io::Read;
        use std::sync::atomic::AtomicBool;
        use std::sync::{Mutex, mpsc};

        if program.trim().is_empty() {
            return Err("PTY program path must not be empty".to_owned());
        }

        let cols = cols.clamp(1, u16::MAX as u32) as u16;
        let rows = rows.clamp(1, u16::MAX as u32) as u16;

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("failed to open PTY: {e}"))?;

        let mut cmd = CommandBuilder::new(&program);
        for arg in &args {
            cmd.arg(arg);
        }
        if let Some(dir) = cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            cmd.cwd(dir);
        }
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "nsh-ghostty");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        if std::env::var_os("LANG").is_none()
            && std::env::var_os("LC_ALL").is_none()
            && std::env::var_os("LC_CTYPE").is_none()
        {
            cmd.env("LANG", "en_US.UTF-8");
        }
        if let Ok(terminfo) = ghostty_vt::terminfo::dir() {
            cmd.env("TERM", ghostty_vt::terminfo::TERM);
            cmd.env("TERMINFO", terminfo);
        } else {
            cmd.env("TERM", "xterm-256color");
        }

        // Acquire master reader/writer and start the background reader thread BEFORE spawning the
        // child process so short-lived children on macOS/BSD PTYs never close the slave before
        // `reader.read()` is active in the kernel.
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("failed to clone PTY reader: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("failed to take PTY writer: {e}"))?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(0);
        std::thread::Builder::new()
            .name("ghostty-pty-reader".to_owned())
            .spawn(move || {
                let _ = ready_tx.send(());
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| format!("failed to spawn PTY reader thread: {e}"))?;
        let _ = ready_rx.recv();

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("failed to spawn `{program}`: {e}"))?;
        // Drop the slave handle immediately in the parent so the master reader receives EOF
        // as soon as the child process exits.
        drop(pair.slave);

        Ok(Self {
            master: pair.master,
            writer: Some(writer),
            child: Mutex::new(child),
            rx,
            alive: AtomicBool::new(true),
        })
    }

    /// Write raw input bytes to the PTY child process stdin.
    pub fn write(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        if let Some(writer) = self.writer.as_mut() {
            let _ = writer.write_all(&bytes);
            let _ = writer.flush();
        }
    }

    /// Drain all currently buffered output bytes from the PTY without blocking the caller thread.
    pub fn read(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        while let Ok(chunk) = self.rx.try_recv() {
            out.extend_from_slice(&chunk);
        }
        out
    }

    /// Notify the kernel PTY and child process of a new grid size (`cols` x `rows`).
    pub fn resize(&mut self, cols: u32, rows: u32) {
        let cols = cols.clamp(1, u16::MAX as u32) as u16;
        let rows = rows.clamp(1, u16::MAX as u32) as u16;
        let _ = self.master.resize(portable_pty::PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// Return `true` if the child process is still running, or `false` once it has exited.
    pub fn is_alive(&self) -> bool {
        use std::sync::atomic::Ordering;
        if !self.alive.load(Ordering::Acquire) {
            return false;
        }
        let Ok(mut child) = self.child.lock() else {
            return false;
        };
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => {
                self.alive.store(false, Ordering::Release);
                false
            }
            Ok(None) => true,
        }
    }

    /// Terminate the child process and close the PTY input writer.
    pub fn kill(&mut self) {
        use std::sync::atomic::Ordering;
        self.writer = None;
        self.alive.store(false, Ordering::Release);
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.try_wait();
        }
    }
}

#[cfg(all(feature = "pty", not(target_arch = "wasm32")))]
impl Drop for GhosttyPty {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghostty_module_diagnostics_and_utilities() {
        let backend = Ghostty::backend();
        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(backend, "libghostty-vt");
        #[cfg(target_arch = "wasm32")]
        assert_eq!(backend, "vte-fallback");

        assert!(!Ghostty::version().is_empty());
        assert!(!Ghostty::gpu_backend().is_empty());

        let caps = Ghostty::capabilities();
        assert_eq!(caps["vtBackend"], backend);
        assert_eq!(caps["vtVersion"], Ghostty::version());
        assert_eq!(caps["kittyGraphics"], true);
        assert_eq!(caps["colorEmoji"], true);
        assert_eq!(caps["ligatures"], true);
        assert_eq!(caps["osc133Prompts"], true);
        assert_eq!(caps["autoLinks"], true);
        assert_eq!(caps["clipboardRead"], true);
        assert_eq!(
            caps["postProcessShader"],
            cfg!(all(feature = "gpu", not(target_arch = "wasm32")))
        );
        assert_eq!(
            caps["pty"],
            cfg!(all(feature = "pty", not(target_arch = "wasm32")))
        );

        assert!(Ghostty::is_paste_safe("git status --short".to_owned()));
        assert!(!Ghostty::is_paste_safe("echo a\nrm -rf /".to_owned()));
        assert!(!Ghostty::is_paste_safe("evil\x1b[201~cmd".to_owned()));

        assert_eq!(
            Ghostty::parse_color("#ff8800".to_owned()),
            Some("#ff8800".to_owned())
        );
        assert_eq!(
            Ghostty::parse_color("rgb:1a/1b/26".to_owned()),
            Some("#1a1b26".to_owned())
        );
        assert_eq!(Ghostty::parse_color("   ".to_owned()), None);

        #[cfg(not(target_arch = "wasm32"))]
        {
            assert!(Ghostty::terminfo_dir().is_some());
            assert!(Ghostty::shell_integration_dir().is_some());
        }
    }

    #[test]
    fn session_custom_theme_osc133_links_kitty_images_and_clipboard_reply() {
        let mut session = GhosttySession::new(80, 10, 200);

        // Custom theme JSON validation
        assert!(
            session.set_custom_theme(
                r##"{"background":"#101218","foreground":"#f0f4ff","palette":{"1":"#ff3366"}}"##
                    .to_owned()
            )
        );
        assert!(!session.set_custom_theme("not valid json".to_owned()));

        // OSC 133 semantic prompts & command output selection + auto URL/file-path detection
        session.write("\x1b]133;A\x07$ \x1b]133;B\x07echo first\r\n\x1b]133;C\x07first-output\r\n\x1b]133;D;0\x07".to_owned());
        for i in 0..12 {
            session.write(format!("filler line {i}\r\n"));
        }
        session.write("\x1b]133;A\x07$ \x1b]133;B\x07check https://example.com/docs and native/src/session.rs:42:5\r\n\x1b]133;C\x07second-output\r\n\x1b]133;D;0\x07".to_owned());

        // Find the line containing the URL in the current viewport and test link_at
        let screen = session.screen_text();
        let url_row = screen
            .lines()
            .position(|l| l.contains("https://example.com/docs"))
            .expect("url row visible");
        let url_line = screen.lines().nth(url_row).unwrap();
        let url_col = url_line.find("https://").unwrap() as u32;
        assert_eq!(
            session.link_at(url_col + 4, url_row as u32).as_deref(),
            Some("https://example.com/docs")
        );
        let file_col = url_line.find("native/src/session.rs").unwrap() as u32;
        assert_eq!(
            session.link_at(file_col + 2, url_row as u32).as_deref(),
            Some("native/src/session.rs:42:5")
        );

        let out_row = screen
            .lines()
            .position(|l| l.contains("second-output"))
            .expect("output row visible") as u32;
        let selected_output = session.select_command_output(2, out_row);
        assert!(
            selected_output.contains("second-output"),
            "unexpected command output selection: {selected_output:?}"
        );

        // Prompt jump up into scrollback and back down
        assert!(session.jump_to_prev_prompt());
        let _ = session.jump_to_next_prompt();

        // Inject RGBA inline image and verify count + invalid input safety
        assert_eq!(session.kitty_image_count(), 0);
        assert_eq!(
            session.inject_inline_image_rgba(0, 0, 4, 2, 2, 2, vec![0; 3]),
            0
        );
        let rgba = [0xff, 0x20, 0x80, 0xff].repeat(4);
        let image_id = session.inject_inline_image_rgba(2, 1, 6, 3, 2, 2, rgba);
        assert!(image_id > 0);
        assert_eq!(session.kitty_image_count(), 1);

        // Verify GHFR v2 gpu_packet carries the injected inline image placement & texture
        let pkt = session.gpu_packet();
        let decoded = crate::gpu::packet::decode_packet(&pkt).expect("valid GHFR v2 packet");
        assert_eq!(decoded.images.len(), 1);
        assert_eq!(decoded.image_textures.len(), 1);
        assert_eq!(decoded.images[0].image_id, image_id);

        // OSC 52 clipboard read reply encoding
        let reply = session.reply_clipboard_read("hello clipboard".to_owned());
        assert_eq!(reply, b"\x1b]52;c;aGVsbG8gY2xpcGJvYXJk\x1b\\");
    }

    #[test]
    fn session_vt_events_search_gpu_packet_and_snapshot() {
        let mut session = GhosttySession::new(80, 24, 500);
        session.set_theme("tokyo-night".to_owned(), true);
        session.write("\x1b]2;Session Title\x07".to_owned());
        session.write("\x1b]7;file://localhost/tmp/work\x07".to_owned());
        session.write("\x07".to_owned());
        session.write("\x1b[32mHello Ghostty\x1b[0m\r\n".to_owned());
        session.write_bytes(b"Second line with needle here\r\n".to_vec());

        assert_eq!(session.title(), "Session Title");
        assert!(session.pwd().contains("/tmp/work"));
        assert!(session.screen_text().contains("Hello Ghostty"));
        assert!(session.full_text().contains("needle here"));
        assert!(session.line_count() >= 24);
        assert!(session.line(0).contains("Hello Ghostty"));
        assert_eq!(session.line(999_999), "");

        let events = session.drain_events();
        let arr = events.as_array().expect("events array");
        assert!(arr.iter().any(|e| e["type"] == "title"));
        assert!(arr.iter().any(|e| e["type"] == "bell"));
        assert!(session.drain_events().as_array().unwrap().is_empty());

        let cursor = session.cursor();
        assert!(cursor.get("col").is_some());
        assert!(cursor.get("style").is_some());

        let modes = session.modes();
        assert_eq!(modes["alternateScreen"], false);

        let sb = session.scrollbar();
        assert_eq!(sb["atBottom"], true);

        let matches = session.search("needle".to_owned());
        assert!(!matches.as_array().unwrap().is_empty());
        session.clear_search();

        let packet = session.gpu_packet();
        let decoded = crate::gpu::packet::decode_packet(&packet).expect("valid GHFR packet");
        assert_eq!(decoded.cols, 80);
        assert_eq!(decoded.rows, 24);
        assert!(
            decoded
                .glyph_runs
                .iter()
                .any(|r| r.text.contains("Hello Ghostty"))
        );

        let encoded_key = session.encode_key(
            "Enter".to_owned(),
            "Enter".to_owned(),
            false,
            false,
            false,
            false,
            true,
            None,
        );
        assert!(!encoded_key.is_empty());

        let pasted = session.encode_paste("hello".to_owned());
        assert_eq!(pasted, b"hello");

        let snap = session.snapshot();
        assert!(!snap.is_empty());
        session.reset();
        assert!(!session.screen_text().contains("Hello Ghostty"));
        assert!(session.restore_snapshot(snap));
        assert!(session.screen_text().contains("Hello Ghostty"));
    }

    #[test]
    fn session_handles_degenerate_dimensions_safely() {
        let mut session = GhosttySession::new(0, 0, 0);
        session.resize(0, 0, 0, 0);
        // Clamped to 1x1 with zero scrollback, so the last character occupies the single cell.
        session.write("safe".to_owned());
        assert!(session.screen_text().contains('e'));
        session.resize(16, 4, 8, 16);
        session.write("\r\nsafe".to_owned());
        assert!(session.screen_text().contains("safe"));
        session.scroll(-100);
        session.scroll_to_top();
        session.scroll_to_bottom();
        session.clear_scrollback();
    }

    #[cfg(all(feature = "pty", unix))]
    #[test]
    fn ghostty_pty_roundtrip_nonblocking() {
        // `portable-pty 0.9.0` invokes `close_random_fds()` (which allocates via
        // `read_dir("/dev/fd")`) inside `pre_exec` after `fork()`, which can occasionally
        // deadlock the forked child on macOS while parallel `wgpu`/Metal unit tests hold
        // libmalloc locks. Retry once if the child produces zero output within 1.5s.
        let mut last_output = String::new();
        for attempt in 0..2 {
            // Keep the slave side open on `read` until after the master drains output so
            // macOS XNU BSD PTYs never flush unread buffered output on immediate slave close.
            let mut pty = GhosttyPty::spawn(
                "/bin/sh".to_owned(),
                vec![
                    "-c".to_owned(),
                    "printf 'pty-hello-world\\n'; read line; printf 'echo:%s\\n' \"$line\""
                        .to_owned(),
                ],
                80,
                24,
                None,
            )
            .expect("spawn /bin/sh");

            pty.resize(100, 30);

            let timeout_ms = if attempt == 0 { 1500 } else { 5000 };
            let mut collected = Vec::new();
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
            let mut sent_reply = false;
            while std::time::Instant::now() < deadline {
                let chunk = pty.read();
                if !chunk.is_empty() {
                    collected.extend_from_slice(&chunk);
                    let text = String::from_utf8_lossy(&collected);
                    if !sent_reply && text.contains("pty-hello-world") {
                        sent_reply = true;
                        pty.write(b"ping\n".to_vec());
                    }
                    if text.contains("echo:ping") {
                        break;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            let output = String::from_utf8_lossy(&collected).into_owned();
            pty.kill();
            assert!(!pty.is_alive());

            if output.contains("pty-hello-world") && output.contains("echo:ping") {
                return;
            }
            last_output = output;
        }

        panic!("unexpected PTY output after retry: {last_output:?}");
    }
}
