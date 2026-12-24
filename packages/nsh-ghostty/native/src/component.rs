//! Interactive `<GhosttyTerminal>` NSH component (`ghostty_terminal()` in Rust,
//! `<GhosttyTerminal>` in TSX) supporting both hardware GPU surface rendering
//! (`"nsh-ghostty.surface"` / `GpuScene` / `GHFR` packets) and portable NSH Canvas
//! `Painter` fallback across desktop, mobile, HarmonyOS, and web targets.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use nsh_core::{
    element::{input, measure_text},
    keymap::{Modifiers, When},
    prelude::*,
    time::{Instant, now},
};

use crate::{
    engine::{
        DetectedLink, GhosttyCursorStyle, GhosttyEngine, GhosttyEvent, OptionAsAltMode,
        ScrollbarInfo, TerminalFrame,
    },
    gpu::{
        packet::encode_packet,
        probe_gpu_backend,
        registry::{
            NATIVE_SURFACE_COMPONENT, active_surface_backend, allocate_session, has_native_surface,
            publish_scene, release_session,
        },
        scene::{GpuMetrics, GpuOverlay, GpuScene, TerminalRendererMode, build_gpu_scene},
    },
    input::{SinkText, TermMouseButton, should_handle_in_key_down},
    painter::{PaintMetrics, PaintOverlay, format_font_css, paint_frame, scrollbar_track_rect},
    theme::{TerminalTheme, TerminalThemeName},
};

/// Debounce duration applied to subsequent viewport resizes after initial layout.
const RESIZE_SETTLE: Duration = Duration::from_millis(80);

/// Standard terminal cursor blink half-period when `cursor_blink` is enabled and focused.
const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(530);

/// Configuration properties for [`GhosttyTerminal`].
#[derive(Clone, Copy, PartialEq, Props)]
pub struct GhosttyTerminalProps {
    /// Maximum number of scrollback lines retained above the visible screen (default `10_000`).
    #[prop(default = 10_000)]
    pub scrollback: Prop<u32>,
    /// Monospace font family or CSS fallback list (defaults to the app theme's `font-mono` or `"monospace"`).
    pub font_family: Prop<Option<SharedString>>,
    /// Font size in logical points (default `13`).
    #[prop(default = Points(13.0))]
    pub font_size: Prop<Points>,
    /// Height of each terminal row in logical points (default `18`).
    #[prop(default = Points(18.0))]
    pub line_height: Prop<Points>,
    /// Built-in terminal color theme preset (default `"auto"`).
    #[prop(default)]
    pub theme: Prop<TerminalThemeName>,
    /// Rendering backend mode (`"auto"`, `"gpu"`, or `"canvas"`; default `"auto"`).
    #[prop(default)]
    pub renderer: Prop<TerminalRendererMode>,
    /// Default cursor shape when not overridden by DECSCUSR (default `"block"`).
    #[prop(default)]
    pub cursor_style: Prop<GhosttyCursorStyle>,
    /// Whether the cursor blinks while the terminal has keyboard focus (default `false`).
    #[prop(default = false)]
    pub cursor_blink: Prop<bool>,
    /// How macOS Option keys are interpreted by the key encoder (`"false"`, `"true"`, `"left"`, or `"right"`).
    #[prop(default)]
    pub macos_option_as_alt: Prop<OptionAsAltMode>,
    /// Whether terminal mouse tracking modes (X10 / SGR) receive pointer events (default `true`).
    #[prop(default = true)]
    pub mouse_reporting: Prop<bool>,
    /// Whether programs may write to the clipboard via OSC 52 / OSC 5522 (default `true`).
    #[prop(default = true)]
    pub clipboard_write: Prop<bool>,
    /// Inner padding around the terminal cell grid in logical points (default `8`).
    #[prop(default = Points(8.0))]
    pub padding: Prop<Points>,
    /// Accessible label announced by screen readers for the terminal surface.
    pub accessibility_label: Prop<Option<SharedString>>,
    /// Whether OpenType programming ligatures (`->`, `=>`, `!=`, `===`) are shaped in GPU mode (default `true`).
    #[prop(default = true)]
    pub ligatures: Prop<bool>,
    /// Optional JSON runtime theme patch overriding foreground, background, cursor, or ANSI palette entries.
    pub custom_theme: Prop<Option<SharedString>>,
    /// Whether URLs and source file paths (`https://...`, `path/file.rs:42:5`) are auto-detected on hover and Cmd/Ctrl+click (default `true`).
    #[prop(default = true)]
    pub auto_detect_links: Prop<bool>,
    /// Whether programs may query the host clipboard via OSC 52 `?` requests (default `false`).
    #[prop(default = false)]
    pub clipboard_read: Prop<bool>,
    /// Optional custom WGSL post-process fragment shader defining `fn post_process(uv: vec2<f32>, color: vec4<f32>, time: f32) -> vec4<f32>`.
    pub post_process_shader: Prop<Option<SharedString>>,
}

/// Events emitted by [`GhosttyTerminal`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum GhosttyTerminalEvent {
    /// Bytes to send to the host program (user input, pastes, mouse reports, and VT query replies).
    #[args(data)]
    Data(SharedString),
    /// The terminal grid dimensions changed after layout (`cols` × `rows`).
    #[args(cols, rows)]
    Resize(u32, u32),
    /// The program updated the terminal window title via OSC 0 or OSC 2.
    #[args(title)]
    TitleChange(SharedString),
    /// The program reported a working directory change via OSC 7, OSC 9, or OSC 1337.
    #[args(pwd)]
    PwdChange(SharedString),
    /// The program rang the terminal bell (`BEL` / `0x07`).
    Bell,
    /// The program requested a clipboard write via OSC 52 / OSC 5522.
    #[args(text)]
    ClipboardWrite(SharedString),
    /// The program requested a clipboard read via OSC 52 `?` query (respond with `replyClipboardRead`).
    #[args(location)]
    ClipboardRead(SharedString),
    /// The program emitted a desktop notification via OSC 9 or OSC 777.
    #[args(title, body)]
    Notification(SharedString, SharedString),
    /// The program reported command progress via OSC 9;4 (`progress` is `-1` when omitted).
    #[args(state, progress)]
    Progress(SharedString, i32),
    /// The user changed or cleared the active text selection.
    #[args(text)]
    SelectionChange(SharedString),
    /// The user Cmd/Ctrl-clicked an OSC 8 hyperlink or auto-detected URL/file path.
    #[args(url)]
    HyperlinkClick(SharedString),
    /// The user invoked the context menu (right-click) at logical coordinates `(x, y)` with the current selection text.
    #[args(x, y, selection)]
    ContextMenu(f32, f32, SharedString),
}

/// Imperative handle exposed on a [`GhosttyTerminal`] ref (`ComponentRef<GhosttyTerminal>` in Rust,
/// `ref` in TSX).
pub struct GhosttyTerminalApi {
    term: TermState,
}

impl GhosttyTerminalApi {
    /// Feed raw VT/ANSI output bytes directly into the terminal without UTF-8 conversion
    /// (Rust-only zero-copy convenience method).
    pub fn write_bytes(&self, data: &[u8]) {
        self.term.feed_bytes(data);
    }

    /// Extract the latest immutable [`TerminalFrame`] snapshot directly in Rust.
    pub fn frame_snapshot(&self) -> TerminalFrame {
        self.term.engine.borrow_mut().frame()
    }

    /// Build, publish to the GPU [`SurfaceRegistry`](crate::gpu::registry::SurfaceRegistry),
    /// and return the latest immutable [`GpuScene`] directly in Rust.
    pub fn gpu_scene(&self) -> Arc<GpuScene> {
        self.term.build_and_publish_scene()
    }

    /// Inspect the current scrollback and viewport geometry directly in Rust.
    pub fn scrollbar(&self) -> ScrollbarInfo {
        self.term.engine.borrow().scrollbar()
    }

    /// Detect a clickable OSC 8 hyperlink, URL, or file path at viewport cell `(col, row)` in Rust.
    pub fn detect_link_at(&self, col: u16, row: u16) -> Option<DetectedLink> {
        self.term.engine.borrow().detect_link_at(col, row)
    }
}

#[methods]
impl GhosttyTerminalApi {
    /// Feed UTF-8 terminal output text from the host program.
    pub fn write(&self, data: String) {
        self.term.feed_bytes(data.as_bytes());
    }

    /// Feed raw VT/ANSI output bytes from the host program.
    pub fn write_raw(&self, bytes: Vec<u8>) {
        self.term.feed_bytes(&bytes);
    }

    /// Perform a full terminal reset (RIS), clearing the screen, scrollback, and modes.
    pub fn reset(&self) {
        self.term.engine.borrow_mut().reset();
        self.term.sink_text.borrow_mut().reset();
        self.term.composition.set(None);
        self.term.set_hovered_link(None);
        self.term.bump_rev(true);
    }

    /// Clear scrollback history while preserving the active visible screen.
    pub fn clear_scrollback(&self) {
        self.term.engine.borrow_mut().clear_scrollback();
        self.term.set_hovered_link(None);
        self.term.bump_rev(false);
    }

    /// Give keyboard focus to the terminal (raising the soft keyboard on mobile platforms).
    pub fn focus(&self) {
        self.term.sink.focus();
    }

    /// Remove keyboard focus from the terminal.
    pub fn blur(&self) {
        self.term.sink.blur();
    }

    /// Encode and emit `text` as a terminal paste (honoring bracketed paste mode 2004).
    pub fn paste(&self, text: String) {
        self.term.paste(&text);
    }

    /// Scroll the viewport by `delta` rows (negative scrolls up into scrollback, positive scrolls down).
    pub fn scroll_lines(&self, delta: i32) {
        self.term.engine.borrow_mut().scroll_lines(delta);
        self.term.set_hovered_link(None);
        self.term.bump_rev(false);
    }

    /// Scroll the viewport to the oldest line in scrollback.
    pub fn scroll_to_top(&self) {
        self.term.engine.borrow_mut().scroll_to_top();
        self.term.set_hovered_link(None);
        self.term.bump_rev(false);
    }

    /// Pin the viewport back to the live bottom of the active screen.
    pub fn scroll_to_bottom(&self) {
        self.term.engine.borrow_mut().scroll_to_bottom();
        self.term.set_hovered_link(None);
        self.term.bump_rev(false);
    }

    /// Search scrollback and screen for `query`, returning the total number of matches found.
    pub fn search(&self, query: String) -> u32 {
        let (total, _) = self.term.engine.borrow_mut().search(&query);
        self.term.bump_rev(false);
        total.min(u32::MAX as usize) as u32
    }

    /// Jump to the next search match; returns `true` when an active match was selected.
    pub fn find_next(&self) -> bool {
        let found = self.term.engine.borrow_mut().find_next().is_some();
        if found {
            self.term.bump_rev(false);
        }
        found
    }

    /// Jump to the previous search match; returns `true` when an active match was selected.
    pub fn find_prev(&self) -> bool {
        let found = self.term.engine.borrow_mut().find_prev().is_some();
        if found {
            self.term.bump_rev(false);
        }
        found
    }

    /// Clear the active search query and all search highlights.
    pub fn clear_search(&self) {
        self.term.engine.borrow_mut().clear_search();
        self.term.bump_rev(false);
    }

    /// Select all content across scrollback and the active screen.
    pub fn select_all(&self) {
        self.term.engine.borrow_mut().select_all();
        self.term.bump_rev(false);
        self.term.emit_selection_if_changed();
    }

    /// Clear the current text selection.
    pub fn clear_selection(&self) {
        self.term.engine.borrow_mut().clear_selection();
        self.term.bump_rev(false);
        self.term.emit_selection_if_changed();
    }

    /// Return the currently selected plain text, or an empty string if nothing is selected.
    pub fn selection_text(&self) -> String {
        self.term
            .engine
            .borrow()
            .selection_text()
            .unwrap_or_default()
    }

    /// Return the plain text of the currently visible viewport rows, joined by `\n`.
    pub fn screen_text(&self) -> String {
        self.term.engine.borrow().screen_text()
    }

    /// Return the plain text of the entire terminal buffer (scrollback + active screen).
    pub fn text(&self) -> String {
        self.term.engine.borrow().full_text()
    }

    /// Return the current terminal window title set by OSC 0 or OSC 2.
    pub fn title(&self) -> String {
        self.term.engine.borrow().title()
    }

    /// Return the current working directory reported by OSC 7, OSC 9, or OSC 1337.
    pub fn pwd(&self) -> String {
        self.term.engine.borrow().pwd()
    }

    /// Return the current viewport width in columns.
    pub fn cols(&self) -> u32 {
        u32::from(self.term.engine.borrow().cols())
    }

    /// Return the current viewport height in rows.
    pub fn rows(&self) -> u32 {
        u32::from(self.term.engine.borrow().rows())
    }

    /// Return `true` when the alternate screen buffer (`?1049h`) is active.
    pub fn is_alternate_screen(&self) -> bool {
        self.term.engine.borrow().is_alternate_screen()
    }

    /// Return `true` when any terminal mouse tracking mode is active.
    pub fn is_mouse_tracking(&self) -> bool {
        self.term.engine.borrow().is_mouse_tracking()
    }

    /// Capture a CRC-protected binary snapshot of the terminal state.
    pub fn snapshot(&self) -> Vec<u8> {
        self.term.engine.borrow().snapshot()
    }

    /// Restore terminal state from a binary snapshot previously produced by `snapshot()`.
    pub fn restore_snapshot(&self, data: Vec<u8>) -> bool {
        let ok = self.term.engine.borrow_mut().restore_snapshot(&data);
        if ok {
            self.term.bump_rev(true);
        }
        ok
    }

    /// Encode the current terminal viewport as a compact binary `GHFR` GPU frame packet.
    pub fn gpu_packet(&self) -> Vec<u8> {
        let scene = self.term.build_and_publish_scene();
        encode_packet(&scene)
    }

    /// Return the unique GPU surface session identifier registered for this terminal instance.
    pub fn session_id(&self) -> u64 {
        self.term.session_id
    }

    /// Return the active renderer backend identifier (e.g. `"wgpu-metal (...)"`,
    /// `"harmony-xcomponent-gles3"`, or `"canvas"`).
    pub fn renderer_backend(&self) -> String {
        self.term.active_renderer_backend()
    }

    /// Apply a custom runtime JSON theme patch on top of the active theme, returning `true` on success.
    pub fn set_custom_theme(&self, json: String) -> bool {
        let base = resolve_theme(
            self.term.props.theme.get_untracked(),
            dark(),
            self.term.props.custom_theme.get_untracked().as_deref(),
            None,
        );
        let Ok(patched) = base.apply_custom_json(&json) else {
            return false;
        };
        self.term.engine.borrow_mut().set_theme(patched);
        self.term.imperative_custom_theme.set(Some(json));
        self.term.bump_rev(false);
        true
    }

    /// Scroll upward to the previous OSC 133 shell prompt row, returning `true` if navigated.
    pub fn jump_to_prev_prompt(&self) -> bool {
        let jumped = self.term.engine.borrow_mut().jump_to_prev_prompt();
        if jumped {
            self.term.set_hovered_link(None);
            self.term.bump_rev(false);
        }
        jumped
    }

    /// Scroll downward to the next OSC 133 shell prompt row, returning `true` if navigated.
    pub fn jump_to_next_prompt(&self) -> bool {
        let jumped = self.term.engine.borrow_mut().jump_to_next_prompt();
        if jumped {
            self.term.set_hovered_link(None);
            self.term.bump_rev(false);
        }
        jumped
    }

    /// Select and return the OSC 133 command output block containing viewport cell `(col, row)`.
    pub fn select_command_output(&self, col: u32, row: u32) -> String {
        let col = col.min(u32::from(u16::MAX)) as u16;
        let row = row.min(u32::from(u16::MAX)) as u16;
        let text = self
            .term
            .engine
            .borrow_mut()
            .select_command_output(col, row);
        self.term.bump_rev(false);
        self.term.emit_selection_if_changed();
        text
    }

    /// Return the clickable URL or source file path at viewport cell `(col, row)`, if any.
    pub fn link_at(&self, col: u32, row: u32) -> Option<String> {
        let col = col.min(u32::from(u16::MAX)) as u16;
        let row = row.min(u32::from(u16::MAX)) as u16;
        if self.term.props.auto_detect_links.get_untracked() {
            self.term
                .engine
                .borrow()
                .detect_link_at(col, row)
                .map(|link| link.url)
        } else {
            self.term.engine.borrow().hyperlink_at(col, row)
        }
    }

    /// Encode and emit a host clipboard text response for a prior OSC 52 `?` read query.
    pub fn reply_clipboard_read(&self, text: String) {
        let encoded = self.term.engine.borrow().encode_clipboard_read_reply(&text);
        self.term.send_bytes(&encoded);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GridSize {
    cols: u16,
    rows: u16,
    cell_w_px: u32,
    cell_h_px: u32,
}

#[derive(Clone, Copy, Debug)]
struct DragSelection {
    start_col: u16,
    start_row: u16,
    rectangle: bool,
    moved: bool,
    had_selection: bool,
}

#[derive(Clone)]
struct TermState {
    engine: Rc<RefCell<GhosttyEngine>>,
    props: GhosttyTerminalProps,
    cx: Scope<GhosttyTerminalEvent>,
    owner: Owner,
    sink: ElementRef,
    session_id: u64,
    rev: Signal<u64>,
    frame_rev: Signal<u64>,
    bounds: Signal<Bounds<Points>>,
    focused: Signal<bool>,
    composition: Signal<Option<String>>,
    cursor_blink_on: Signal<bool>,
    blink_reset: Signal<u64>,
    zoom_scale: Signal<f32>,
    hovered_link: Signal<Option<(u16, u16, u16)>>,
    imperative_custom_theme: Signal<Option<String>>,
    cell_width: Memo<Points>,
    applied_size: Rc<Cell<Option<GridSize>>>,
    pending_resize: Rc<Cell<Option<(GridSize, Instant)>>>,
    sink_text: Rc<RefCell<SinkText>>,
    last_selection: Rc<RefCell<String>>,
    drag: Rc<Cell<Option<DragSelection>>>,
    scrollbar_dragging: Rc<Cell<bool>>,
    mouse_button_down: Rc<Cell<Option<TermMouseButton>>>,
    wheel_accum: Rc<Cell<f32>>,
    touch_is_finger: Rc<Cell<bool>>,
    touch_last_y: Rc<Cell<Option<f32>>>,
    touch_scroll_accum: Rc<Cell<f32>>,
    cached_frame: Rc<RefCell<Option<(u64, TerminalFrame)>>>,
}

impl TermState {
    fn bump_rev(&self, reset_blink: bool) {
        self.rev.update(|r| *r = r.wrapping_add(1));
        if reset_blink {
            self.blink_reset.update(|b| *b = b.wrapping_add(1));
        }
    }

    fn set_hovered_link(&self, next: Option<(u16, u16, u16)>) {
        if self.hovered_link.get_untracked() != next {
            self.hovered_link.set(next);
        }
    }

    /// Return the [`TerminalFrame`] for the current `rev`, avoiding duplicate
    /// `engine.frame()` extractions when multiple reactive observers read the
    /// same revision (e.g. canvas paint + IME cursor placement).
    fn frame_for_rev(&self, rev: u64) -> TerminalFrame {
        if let Some((cached_rev, frame)) = self.cached_frame.borrow().as_ref()
            && *cached_rev == rev
        {
            return frame.clone();
        }
        let frame = self.engine.borrow_mut().frame();
        *self.cached_frame.borrow_mut() = Some((rev, frame.clone()));
        frame
    }

    fn effective_font_size(&self) -> Points {
        let base = self.props.font_size.get_untracked().0.max(6.0);
        let scale = self.zoom_scale.get_untracked().clamp(0.5, 3.0);
        Points((base * scale).clamp(6.0, 96.0))
    }

    fn effective_line_height(&self) -> Points {
        let base = self.props.line_height.get_untracked().0.max(8.0);
        let scale = self.zoom_scale.get_untracked().clamp(0.5, 3.0);
        Points((base * scale).clamp(8.0, 144.0))
    }

    fn effective_font_size_tracked(&self) -> Points {
        let base = self.props.font_size.get().0.max(6.0);
        let scale = self.zoom_scale.get().clamp(0.5, 3.0);
        Points((base * scale).clamp(6.0, 96.0))
    }

    fn effective_line_height_tracked(&self) -> Points {
        let base = self.props.line_height.get().0.max(8.0);
        let scale = self.zoom_scale.get().clamp(0.5, 3.0);
        Points((base * scale).clamp(8.0, 144.0))
    }

    fn resolved_family_untracked(&self) -> SharedString {
        resolve_font_family(self.props.font_family.get_untracked())
    }

    fn active_renderer_backend(&self) -> String {
        match self.props.renderer.get_untracked() {
            TerminalRendererMode::Canvas => "canvas".to_owned(),
            TerminalRendererMode::Gpu => active_surface_backend()
                .or_else(probe_gpu_backend)
                .unwrap_or_else(|| "gpu-surface".to_owned()),
            TerminalRendererMode::Auto => {
                if let Some(native) = active_surface_backend() {
                    native
                } else {
                    "canvas".to_owned()
                }
            }
        }
    }

    fn send_bytes(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let text = String::from_utf8_lossy(bytes).into_owned();
            self.cx.emit(GhosttyTerminalEvent::Data(text.into()));
        }
    }

    fn send_str(&self, data: &str) {
        if !data.is_empty() {
            self.cx
                .emit(GhosttyTerminalEvent::Data(data.to_owned().into()));
        }
    }

    fn feed_bytes(&self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let events = self.engine.borrow_mut().feed(bytes);
        self.set_hovered_link(None);
        self.bump_rev(true);
        for ev in events {
            match ev {
                GhosttyEvent::PtyWrite(reply) => self.send_bytes(&reply),
                GhosttyEvent::TitleChanged(title) => {
                    self.cx
                        .emit(GhosttyTerminalEvent::TitleChange(title.into()));
                }
                GhosttyEvent::PwdChanged(pwd) => {
                    self.cx.emit(GhosttyTerminalEvent::PwdChange(pwd.into()));
                }
                GhosttyEvent::Bell => self.cx.emit(GhosttyTerminalEvent::Bell),
                GhosttyEvent::ClipboardWrite { text } => {
                    if self.props.clipboard_write.get_untracked() {
                        self.cx
                            .emit(GhosttyTerminalEvent::ClipboardWrite(text.into()));
                    }
                }
                GhosttyEvent::ClipboardRead { location } => {
                    if self.props.clipboard_read.get_untracked() {
                        self.cx
                            .emit(GhosttyTerminalEvent::ClipboardRead(location.into()));
                    }
                }
                GhosttyEvent::DesktopNotification { title, body } => {
                    self.cx.emit(GhosttyTerminalEvent::Notification(
                        title.into(),
                        body.into(),
                    ));
                }
                GhosttyEvent::ProgressReport { state, progress } => {
                    let pct = progress.map(i32::from).unwrap_or(-1);
                    self.cx
                        .emit(GhosttyTerminalEvent::Progress(state.into(), pct));
                }
                GhosttyEvent::RenderHold(_) => {}
            }
        }
    }

    fn build_paint_metrics(&self, bounds: Bounds<Points>, tracked: bool) -> PaintMetrics {
        let (cw, lh, fs, pad, fam) = self.resolved_metric_values(tracked);
        PaintMetrics {
            cell_width: cw,
            line_height: lh,
            font_family: fam,
            font_size: fs,
            padding: pad,
            width: bounds.size.width.0,
            height: bounds.size.height.0,
        }
    }

    fn build_gpu_metrics(&self, bounds: Bounds<Points>, tracked: bool) -> GpuMetrics {
        let (cw, lh, fs, pad, fam) = self.resolved_metric_values(tracked);
        GpuMetrics {
            cell_width: cw,
            line_height: lh,
            font_family: fam,
            font_size: fs,
            padding: pad,
            width: bounds.size.width.0,
            height: bounds.size.height.0,
        }
    }

    fn resolved_metric_values(&self, tracked: bool) -> (f32, f32, f32, f32, String) {
        if tracked {
            (
                self.cell_width.get().0.max(1.0),
                self.effective_line_height_tracked().0.max(1.0),
                self.effective_font_size_tracked().0.max(6.0),
                self.props.padding.get().0.max(0.0),
                resolve_font_family(self.props.font_family.get()).to_string(),
            )
        } else {
            (
                self.cell_width.get_untracked().0.max(1.0),
                self.effective_line_height().0.max(1.0),
                self.effective_font_size().0.max(6.0),
                self.props.padding.get_untracked().0.max(0.0),
                self.resolved_family_untracked().to_string(),
            )
        }
    }

    fn build_and_publish_scene(&self) -> Arc<GpuScene> {
        let bounds = self.bounds.get_untracked();
        let gpu_metrics = self.build_gpu_metrics(bounds, false);
        let focused = self.focused.get_untracked();
        let comp = self.composition.get_untracked();
        let blink_on = self.cursor_blink_on.get_untracked();
        let ligatures = self.props.ligatures.get_untracked();
        let hovered_link = self.hovered_link.get_untracked();
        let post_process = self.props.post_process_shader.get_untracked();
        let post_process_wgsl = post_process.as_deref().filter(|s| !s.trim().is_empty());
        let (frame, theme) = {
            let mut eng = self.engine.borrow_mut();
            let frame = eng.frame();
            let theme = eng.theme().clone();
            (frame, theme)
        };
        let overlay = GpuOverlay {
            focused,
            composition: comp.as_deref(),
            cursor_blink_on: blink_on,
            theme: &theme,
            ligatures,
            hovered_link,
            post_process_wgsl,
        };
        let scene = Arc::new(build_gpu_scene(&frame, &gpu_metrics, &overlay));
        let published = publish_scene(self.session_id, Arc::clone(&scene));
        if self.frame_rev.get_untracked() != published {
            self.frame_rev.set(published);
        }
        scene
    }

    fn schedule_resize_for_bounds(&self, b: Bounds<Points>) {
        let pad = self.props.padding.get_untracked().0.max(0.0);
        let cw = self.cell_width.get_untracked().0;
        let lh = self.effective_line_height().0;
        if cw <= 0.0 || lh <= 0.0 || b.size.width.0 <= 0.0 || b.size.height.0 <= 0.0 {
            return;
        }
        let inner_w = (b.size.width.0 - 2.0 * pad).max(cw);
        let inner_h = (b.size.height.0 - 2.0 * pad).max(lh);
        let cols = (inner_w / cw).floor().clamp(1.0, u16::MAX as f32) as u16;
        let rows = (inner_h / lh).floor().clamp(1.0, u16::MAX as f32) as u16;
        let target = GridSize {
            cols,
            rows,
            cell_w_px: cw.round().max(1.0) as u32,
            cell_h_px: lh.round().max(1.0) as u32,
        };
        self.schedule_resize(target);
    }

    fn schedule_resize(&self, target: GridSize) {
        if self.applied_size.get().is_none() {
            self.apply_resize(target);
            return;
        }
        if self.applied_size.get() == Some(target) {
            self.pending_resize.set(None);
            return;
        }
        let due = now() + RESIZE_SETTLE;
        if self.pending_resize.replace(Some((target, due))).is_none() {
            self.resize_after(RESIZE_SETTLE);
        }
    }

    fn resize_after(&self, delay: Duration) {
        let state = self.clone();
        self.owner.run(move || {
            set_timeout(delay, move || {
                let Some((target, due)) = state.pending_resize.get() else {
                    return;
                };
                let left = due.saturating_duration_since(now());
                if left.is_zero() {
                    state.pending_resize.set(None);
                    state.apply_resize(target);
                } else {
                    state.resize_after(left);
                }
            });
        });
    }

    fn apply_resize(&self, target: GridSize) {
        if self.applied_size.get() == Some(target) {
            return;
        }
        self.applied_size.set(Some(target));
        self.drag.set(None);
        self.scrollbar_dragging.set(false);
        self.set_hovered_link(None);
        self.engine.borrow_mut().resize(
            target.cols,
            target.rows,
            target.cell_w_px,
            target.cell_h_px,
        );
        self.bump_rev(false);
        self.cx.emit(GhosttyTerminalEvent::Resize(
            u32::from(target.cols),
            u32::from(target.rows),
        ));
    }

    fn sink_changed(&self, text: &str) {
        let typed = self.sink_text.borrow_mut().changed(text);
        if !typed.is_empty() {
            self.blink_reset.update(|b| *b = b.wrapping_add(1));
            self.send_str(&typed);
        }
    }

    fn sink_composed(&self, comp: &Composition) {
        self.composition
            .set(comp.composing.then(|| comp.text.clone()));
        let committed = self.sink_text.borrow_mut().composed(comp.composing);
        if !committed.is_empty() {
            self.blink_reset.update(|b| *b = b.wrapping_add(1));
            self.send_str(&committed);
        }
    }

    fn paste(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        let encoded = self.engine.borrow().encode_paste(text);
        if !encoded.is_empty() {
            self.blink_reset.update(|b| *b = b.wrapping_add(1));
            self.send_bytes(&encoded);
        }
    }

    fn on_focus_changed(&self, now_focused: bool) {
        if self.focused.get_untracked() == now_focused {
            return;
        }
        self.focused.set(now_focused);
        if now_focused {
            self.blink_reset.update(|b| *b = b.wrapping_add(1));
        } else {
            self.composition.set(None);
        }
        let report = self.engine.borrow().encode_focus(now_focused);
        self.send_bytes(&report);
    }

    fn handle_key_down(&self, ev: &KeyEvent) {
        let apple = try_apple_keys().unwrap_or(false);
        let kitty_all = self.engine.borrow().is_kitty_report_all_keys();
        if !should_handle_in_key_down(ev, kitty_all, apple) {
            return;
        }
        let text = if ev.key.chars().count() == 1 {
            Some(ev.key.as_str())
        } else {
            None
        };
        let encoded = self.engine.borrow_mut().encode_key(
            ev.key.as_str(),
            ev.code.as_str(),
            ev.modifiers,
            true,
            ev.repeat,
            text,
            apple,
        );
        if !encoded.is_empty() {
            self.blink_reset.update(|b| *b = b.wrapping_add(1));
            self.send_bytes(&encoded);
        }
    }

    fn handle_key_up(&self, ev: &KeyEvent) {
        let apple = try_apple_keys().unwrap_or(false);
        let encoded = self.engine.borrow_mut().encode_key(
            ev.key.as_str(),
            ev.code.as_str(),
            ev.modifiers,
            false,
            false,
            None,
            apple,
        );
        if !encoded.is_empty() {
            self.send_bytes(&encoded);
        }
    }

    fn handle_bound_key(&self, dom_key: &str, dom_code: &str, mods: Modifiers) {
        let apple = try_apple_keys().unwrap_or(false);
        let text = if dom_key.chars().count() == 1 {
            Some(dom_key)
        } else {
            None
        };
        let encoded = self
            .engine
            .borrow_mut()
            .encode_key(dom_key, dom_code, mods, true, false, text, apple);
        if !encoded.is_empty() {
            self.blink_reset.update(|b| *b = b.wrapping_add(1));
            self.send_bytes(&encoded);
        }
    }

    fn bind_keys(&self) {
        let state = self.clone();
        effect(move || {
            if !state.focused.get() {
                return;
            }
            let current_os = try_os().unwrap_or_default();
            let apple = try_apple_keys().unwrap_or(false);
            let opt_as_alt = state.props.macos_option_as_alt.get();
            for binding in bindable_keys(current_os, apple, opt_as_alt) {
                let state = state.clone();
                on_key_with(
                    binding.stroke,
                    KeyOptions {
                        when: When::Always,
                        repeat: true,
                        for_focus: true,
                        ..Default::default()
                    },
                    move |_| {
                        state.handle_bound_key(binding.dom_key, binding.dom_code, binding.mods);
                    },
                );
            }
        });
    }

    fn point_to_cell(&self, pos: Point<Points>) -> (u16, u16, f32, f32, u32, u32) {
        let pad = self.props.padding.get_untracked().0.max(0.0);
        let cw = self.cell_width.get_untracked().0.max(1.0);
        let lh = self.effective_line_height().0.max(1.0);
        let (cols, rows) = {
            let eng = self.engine.borrow();
            (eng.cols().max(1), eng.rows().max(1))
        };
        let gx = (pos.x.0 - pad).max(0.0);
        let gy = (pos.y.0 - pad).max(0.0);
        let col = ((gx / cw).floor() as u16).min(cols.saturating_sub(1));
        let row = ((gy / lh).floor() as u16).min(rows.saturating_sub(1));
        (
            col,
            row,
            gx,
            gy,
            cw.round().max(1.0) as u32,
            lh.round().max(1.0) as u32,
        )
    }

    fn emit_selection_if_changed(&self) {
        let current = self.engine.borrow().selection_text().unwrap_or_default();
        let mut prev = self.last_selection.borrow_mut();
        if *prev != current {
            *prev = current.clone();
            drop(prev);
            self.cx
                .emit(GhosttyTerminalEvent::SelectionChange(current.into()));
        }
    }

    fn apply_scroll_steps(&self, lines: i32, pointer: Option<(Point<Points>, Modifiers)>) {
        if lines == 0 {
            return;
        }
        let steps = lines.unsigned_abs().min(32);
        let mouse_reporting = self.props.mouse_reporting.get_untracked();
        let mods = pointer.map(|(_, m)| m).unwrap_or_default();

        let (tracking, alt_screen, alt_scroll) = {
            let eng = self.engine.borrow();
            (
                eng.is_mouse_tracking(),
                eng.is_alternate_screen(),
                eng.is_alt_scroll(),
            )
        };

        if mouse_reporting && tracking && !mods.shift {
            let btn = if lines < 0 {
                TermMouseButton::WheelUp
            } else {
                TermMouseButton::WheelDown
            };
            let pos = pointer.map(|(p, _)| p).unwrap_or_default();
            let (_, _, gx, gy, cw_u, ch_u) = self.point_to_cell(pos);
            let mut batch = Vec::with_capacity(steps as usize * 16);
            {
                let mut eng = self.engine.borrow_mut();
                for _ in 0..steps {
                    let bytes = eng.encode_mouse_button(btn, true, gx, gy, cw_u, ch_u, mods);
                    batch.extend_from_slice(&bytes);
                }
            }
            self.send_bytes(&batch);
            return;
        }

        if alt_screen && alt_scroll {
            let (dom_key, dom_code) = if lines < 0 {
                ("ArrowUp", "ArrowUp")
            } else {
                ("ArrowDown", "ArrowDown")
            };
            let apple = try_apple_keys().unwrap_or(false);
            let mut batch = Vec::with_capacity(steps as usize * 4);
            {
                let mut eng = self.engine.borrow_mut();
                for _ in 0..steps {
                    let bytes = eng.encode_key(
                        dom_key,
                        dom_code,
                        Modifiers::default(),
                        true,
                        false,
                        None,
                        apple,
                    );
                    batch.extend_from_slice(&bytes);
                }
            }
            self.send_bytes(&batch);
            return;
        }

        self.engine.borrow_mut().scroll_lines(lines);
        self.set_hovered_link(None);
        self.bump_rev(false);
    }

    fn try_scrub_scrollbar(&self, pos: Point<Points>, require_hit: bool) -> bool {
        let sb = self.engine.borrow().scrollbar();
        if sb.total <= sb.len {
            return false;
        }
        let b = self.bounds.get_untracked();
        let metrics = self.build_paint_metrics(b, false);
        let track = scrollbar_track_rect(&metrics);
        if require_hit && !point_in_bounds(pos, track) {
            return false;
        }
        let Some(target_row) = scrollbar_row_for_y(pos.y.0, track, sb) else {
            return false;
        };
        self.set_hovered_link(None);
        self.engine.borrow_mut().scroll_to_row(target_row);
        self.bump_rev(false);
        true
    }

    fn point_in_grid(&self, pos: Point<Points>) -> bool {
        let pad = self.props.padding.get_untracked().0.max(0.0);
        let cw = self.cell_width.get_untracked().0.max(1.0);
        let lh = self.effective_line_height().0.max(1.0);
        let (cols, rows) = {
            let eng = self.engine.borrow();
            (eng.cols().max(1), eng.rows().max(1))
        };
        let gx = pos.x.0 - pad;
        let gy = pos.y.0 - pad;
        gx >= 0.0 && gy >= 0.0 && gx < f32::from(cols) * cw && gy < f32::from(rows) * lh
    }

    fn handle_wheel(&self, ev: &WheelEvent) {
        let lh = self.effective_line_height().0.max(1.0);
        let delta_lines = match ev.delta {
            WheelDelta::Lines(p) => p.y,
            WheelDelta::Points(p) => p.y.0 / lh,
        };
        if !delta_lines.is_finite() || delta_lines == 0.0 {
            return;
        }
        let mut accum = self.wheel_accum.get();
        if (accum > 0.0 && delta_lines < 0.0) || (accum < 0.0 && delta_lines > 0.0) {
            accum = 0.0;
        }
        accum += delta_lines;
        let whole = accum.trunc() as i32;
        self.wheel_accum.set(accum - whole as f32);
        if whole != 0 {
            self.apply_scroll_steps(whole, Some((ev.position, ev.modifiers)));
        }
    }

    fn handle_press_down(&self, ev: &PressEvent) {
        self.sink.focus();
        let (col, row, gx, gy, cw_u, ch_u) = self.point_to_cell(ev.position);
        let mouse_reporting = self.props.mouse_reporting.get_untracked();
        let tracking = self.engine.borrow().is_mouse_tracking();

        if mouse_reporting && tracking && !ev.modifiers.shift {
            self.drag.set(None);
            self.scrollbar_dragging.set(false);
            self.mouse_button_down.set(Some(TermMouseButton::Left));
            let bytes = self.engine.borrow_mut().encode_mouse_button(
                TermMouseButton::Left,
                true,
                gx,
                gy,
                cw_u,
                ch_u,
                ev.modifiers,
            );
            self.send_bytes(&bytes);
            return;
        }

        // Pressing inside the right-edge scrollbar track starts smooth scrollback scrubbing.
        if self.try_scrub_scrollbar(ev.position, true) {
            self.drag.set(None);
            self.scrollbar_dragging.set(true);
            return;
        }

        // Cmd+Click (macOS) or Ctrl+Click (other platforms) opens OSC 8 or auto-detected links.
        let apple = try_apple_keys().unwrap_or(false);
        let link_mod = if apple {
            ev.modifiers.cmd
        } else {
            ev.modifiers.ctrl
        };
        if link_mod {
            let url = if self.props.auto_detect_links.get_untracked() {
                self.engine
                    .borrow()
                    .detect_link_at(col, row)
                    .map(|link| link.url)
            } else {
                self.engine.borrow().hyperlink_at(col, row)
            };
            if let Some(url) = url {
                self.drag.set(None);
                self.cx
                    .emit(GhosttyTerminalEvent::HyperlinkClick(url.into()));
                return;
            }
        }

        match ev.clicks {
            2 => {
                self.drag.set(None);
                self.engine.borrow_mut().select_word(col, row);
                self.bump_rev(false);
                self.emit_selection_if_changed();
            }
            c if c >= 3 => {
                self.drag.set(None);
                self.engine.borrow_mut().select_line(row);
                self.bump_rev(false);
                self.emit_selection_if_changed();
            }
            _ => {
                let had_selection = !self.last_selection.borrow().is_empty();
                self.drag.set(Some(DragSelection {
                    start_col: col,
                    start_row: row,
                    rectangle: ev.modifiers.alt,
                    moved: false,
                    had_selection,
                }));
            }
        }
    }

    fn handle_mouse_move(&self, ev: &MouseEvent) {
        if self.scrollbar_dragging.get() {
            if ev.pressed_button == Some(MouseButton::Left) {
                self.try_scrub_scrollbar(ev.position, false);
                return;
            }
            self.scrollbar_dragging.set(false);
        }

        let (col, row, gx, gy, cw_u, ch_u) = self.point_to_cell(ev.position);
        let mouse_reporting = self.props.mouse_reporting.get_untracked();
        let tracking = self.engine.borrow().is_mouse_tracking();

        if mouse_reporting && tracking && !ev.modifiers.shift {
            self.set_hovered_link(None);
            let btn = ev.pressed_button.and_then(map_mouse_button);
            let bytes =
                self.engine
                    .borrow_mut()
                    .encode_mouse_motion(btn, gx, gy, cw_u, ch_u, ev.modifiers);
            self.send_bytes(&bytes);
            return;
        }

        if ev.pressed_button == Some(MouseButton::Left)
            && let Some(mut drag) = self.drag.get()
        {
            self.set_hovered_link(None);
            if drag.moved || col != drag.start_col || row != drag.start_row {
                drag.moved = true;
                self.drag.set(Some(drag));
                self.engine.borrow_mut().select_range(
                    drag.start_col,
                    drag.start_row,
                    col,
                    row,
                    drag.rectangle || ev.modifiers.alt,
                );
                self.bump_rev(false);
                self.emit_selection_if_changed();
            }
            return;
        }

        if ev.pressed_button.is_some() || !self.point_in_grid(ev.position) {
            self.set_hovered_link(None);
            return;
        }

        // Do not underline links underneath the interactive scrollbar track.
        let sb = self.engine.borrow().scrollbar();
        if sb.total > sb.len {
            let b = self.bounds.get_untracked();
            let metrics = self.build_paint_metrics(b, false);
            if point_in_bounds(ev.position, scrollbar_track_rect(&metrics)) {
                self.set_hovered_link(None);
                return;
            }
        }

        let span = if self.props.auto_detect_links.get_untracked() {
            self.engine
                .borrow()
                .detect_link_at(col, row)
                .map(|link| (row, link.start_col, link.end_col))
        } else {
            let eng = self.engine.borrow();
            if eng.hyperlink_at(col, row).is_some() {
                eng.detect_link_at(col, row)
                    .map(|link| (row, link.start_col, link.end_col))
            } else {
                None
            }
        };
        self.set_hovered_link(span);
    }

    fn handle_mouse_leave(&self) {
        self.set_hovered_link(None);
    }

    fn handle_mouse_up(&self, ev: &MouseEvent) {
        if self.scrollbar_dragging.replace(false) {
            return;
        }
        let (_, _, gx, gy, cw_u, ch_u) = self.point_to_cell(ev.position);
        let released = ev
            .button
            .and_then(map_mouse_button)
            .or_else(|| self.mouse_button_down.get());

        if let Some(btn) = released
            && self.mouse_button_down.take().is_some()
        {
            let bytes = self.engine.borrow_mut().encode_mouse_button(
                btn,
                false,
                gx,
                gy,
                cw_u,
                ch_u,
                ev.modifiers,
            );
            self.send_bytes(&bytes);
            return;
        }

        if let Some(drag) = self.drag.take()
            && !drag.moved
            && drag.had_selection
        {
            self.engine.borrow_mut().clear_selection();
            self.bump_rev(false);
            self.emit_selection_if_changed();
        }
    }

    fn handle_press_up(&self, ev: &PressEvent) {
        if self.scrollbar_dragging.replace(false) {
            return;
        }
        if let Some(btn) = self.mouse_button_down.take() {
            let (_, _, gx, gy, cw_u, ch_u) = self.point_to_cell(ev.position);
            let bytes = self.engine.borrow_mut().encode_mouse_button(
                btn,
                false,
                gx,
                gy,
                cw_u,
                ch_u,
                ev.modifiers,
            );
            self.send_bytes(&bytes);
            return;
        }

        if let Some(drag) = self.drag.take()
            && !drag.moved
            && drag.had_selection
        {
            self.engine.borrow_mut().clear_selection();
            self.bump_rev(false);
            self.emit_selection_if_changed();
        }
    }

    fn handle_context_menu(&self, ev: &ContextMenuEvent) {
        let mouse_reporting = self.props.mouse_reporting.get_untracked();
        let tracking = self.engine.borrow().is_mouse_tracking();
        if mouse_reporting && tracking && !ev.modifiers.shift {
            let (_, _, gx, gy, cw_u, ch_u) = self.point_to_cell(ev.position);
            let mut eng = self.engine.borrow_mut();
            let mut bytes = eng.encode_mouse_button(
                TermMouseButton::Right,
                true,
                gx,
                gy,
                cw_u,
                ch_u,
                ev.modifiers,
            );
            let up = eng.encode_mouse_button(
                TermMouseButton::Right,
                false,
                gx,
                gy,
                cw_u,
                ch_u,
                ev.modifiers,
            );
            bytes.extend_from_slice(&up);
            drop(eng);
            self.send_bytes(&bytes);
            return;
        }

        let selection = self.engine.borrow().selection_text().unwrap_or_default();
        self.cx.emit(GhosttyTerminalEvent::ContextMenu(
            ev.position.x.0,
            ev.position.y.0,
            selection.into(),
        ));
    }

    fn handle_touch_event(&self, touch: &nsh_core::TouchEvent) {
        if let Some(pt) = touch
            .points
            .iter()
            .find(|p| p.changed)
            .or_else(|| touch.points.first())
        {
            self.touch_is_finger
                .set(pt.pointer_type == PointerType::Touch);
        }
    }

    fn handle_responder_grant(&self, ev: &ResponderEvent) {
        self.drag.set(None);
        self.touch_last_y.set(Some(ev.gesture.position.y.0));
        self.touch_scroll_accum.set(0.0);
    }

    fn handle_responder_move(&self, ev: &ResponderEvent) {
        let y = ev.gesture.position.y.0;
        let prev_y = self.touch_last_y.replace(Some(y)).unwrap_or(y);
        let dy = y - prev_y;
        if !dy.is_finite() || dy == 0.0 {
            return;
        }
        // Natural touch scrolling: dragging finger down pulls older scrollback into view (negative lines).
        let lh = self.effective_line_height().0.max(1.0);
        let delta_lines = -dy / lh;
        let mut accum = self.touch_scroll_accum.get();
        if (accum > 0.0 && delta_lines < 0.0) || (accum < 0.0 && delta_lines > 0.0) {
            accum = 0.0;
        }
        accum += delta_lines;
        let whole = accum.trunc() as i32;
        self.touch_scroll_accum.set(accum - whole as f32);
        if whole != 0 {
            self.apply_scroll_steps(whole, Some((ev.location, ev.modifiers)));
        }
    }

    fn handle_responder_end(&self) {
        self.touch_last_y.set(None);
        self.touch_scroll_accum.set(0.0);
    }

    fn handle_pinch(&self, ev: &PinchEvent) {
        let factor = (1.0 + ev.delta.0).clamp(0.5, 2.0);
        if !factor.is_finite() || (factor - 1.0).abs() < 1e-4 {
            return;
        }
        self.zoom_scale
            .update(|s| *s = (*s * factor).clamp(0.5, 3.0));
    }
}

fn map_mouse_button(btn: MouseButton) -> Option<TermMouseButton> {
    match btn {
        MouseButton::Left => Some(TermMouseButton::Left),
        MouseButton::Middle => Some(TermMouseButton::Middle),
        MouseButton::Right => Some(TermMouseButton::Right),
        _ => None,
    }
}

fn resolve_font_family(family: Option<SharedString>) -> SharedString {
    family
        .or_else(|| nsh_base::theme().font_mono.clone())
        .unwrap_or_else(|| "monospace".into())
}

#[derive(Clone, Copy, Debug)]
struct BoundKey {
    stroke: &'static str,
    dom_key: &'static str,
    dom_code: &'static str,
    mods: Modifiers,
}

const fn mods_none() -> Modifiers {
    Modifiers {
        ctrl: false,
        alt: false,
        shift: false,
        cmd: false,
        alt_graph: false,
    }
}

const fn mods_shift() -> Modifiers {
    Modifiers {
        shift: true,
        ..mods_none()
    }
}

const fn mods_ctrl() -> Modifiers {
    Modifiers {
        ctrl: true,
        ..mods_none()
    }
}

const fn mods_alt() -> Modifiers {
    Modifiers {
        alt: true,
        ..mods_none()
    }
}

const fn mods_cmd() -> Modifiers {
    Modifiers {
        cmd: true,
        ..mods_none()
    }
}

const fn mods_ctrl_shift() -> Modifiers {
    Modifiers {
        ctrl: true,
        shift: true,
        ..mods_none()
    }
}

const fn mods_alt_shift() -> Modifiers {
    Modifiers {
        alt: true,
        shift: true,
        ..mods_none()
    }
}

fn bound_keys(apple: bool, option_as_alt: OptionAsAltMode) -> Vec<BoundKey> {
    let mut keys = vec![
        // Enter / Backspace / Tab / Escape
        BoundKey {
            stroke: "enter",
            dom_key: "Enter",
            dom_code: "Enter",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "shift+enter",
            dom_key: "Enter",
            dom_code: "Enter",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "alt+enter",
            dom_key: "Enter",
            dom_code: "Enter",
            mods: mods_alt(),
        },
        BoundKey {
            stroke: "ctrl+enter",
            dom_key: "Enter",
            dom_code: "Enter",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "backspace",
            dom_key: "Backspace",
            dom_code: "Backspace",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "shift+backspace",
            dom_key: "Backspace",
            dom_code: "Backspace",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "alt+backspace",
            dom_key: "Backspace",
            dom_code: "Backspace",
            mods: mods_alt(),
        },
        BoundKey {
            stroke: "ctrl+backspace",
            dom_key: "Backspace",
            dom_code: "Backspace",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "tab",
            dom_key: "Tab",
            dom_code: "Tab",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "shift+tab",
            dom_key: "Tab",
            dom_code: "Tab",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "escape",
            dom_key: "Escape",
            dom_code: "Escape",
            mods: mods_none(),
        },
        // Arrows (plain + modified)
        BoundKey {
            stroke: "up",
            dom_key: "ArrowUp",
            dom_code: "ArrowUp",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "down",
            dom_key: "ArrowDown",
            dom_code: "ArrowDown",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "left",
            dom_key: "ArrowLeft",
            dom_code: "ArrowLeft",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "right",
            dom_key: "ArrowRight",
            dom_code: "ArrowRight",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "shift+up",
            dom_key: "ArrowUp",
            dom_code: "ArrowUp",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "shift+down",
            dom_key: "ArrowDown",
            dom_code: "ArrowDown",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "shift+left",
            dom_key: "ArrowLeft",
            dom_code: "ArrowLeft",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "shift+right",
            dom_key: "ArrowRight",
            dom_code: "ArrowRight",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "alt+up",
            dom_key: "ArrowUp",
            dom_code: "ArrowUp",
            mods: mods_alt(),
        },
        BoundKey {
            stroke: "alt+down",
            dom_key: "ArrowDown",
            dom_code: "ArrowDown",
            mods: mods_alt(),
        },
        BoundKey {
            stroke: "alt+left",
            dom_key: "ArrowLeft",
            dom_code: "ArrowLeft",
            mods: mods_alt(),
        },
        BoundKey {
            stroke: "alt+right",
            dom_key: "ArrowRight",
            dom_code: "ArrowRight",
            mods: mods_alt(),
        },
        BoundKey {
            stroke: "ctrl+up",
            dom_key: "ArrowUp",
            dom_code: "ArrowUp",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+down",
            dom_key: "ArrowDown",
            dom_code: "ArrowDown",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+left",
            dom_key: "ArrowLeft",
            dom_code: "ArrowLeft",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+right",
            dom_key: "ArrowRight",
            dom_code: "ArrowRight",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+shift+up",
            dom_key: "ArrowUp",
            dom_code: "ArrowUp",
            mods: mods_ctrl_shift(),
        },
        BoundKey {
            stroke: "ctrl+shift+down",
            dom_key: "ArrowDown",
            dom_code: "ArrowDown",
            mods: mods_ctrl_shift(),
        },
        BoundKey {
            stroke: "ctrl+shift+left",
            dom_key: "ArrowLeft",
            dom_code: "ArrowLeft",
            mods: mods_ctrl_shift(),
        },
        BoundKey {
            stroke: "ctrl+shift+right",
            dom_key: "ArrowRight",
            dom_code: "ArrowRight",
            mods: mods_ctrl_shift(),
        },
        BoundKey {
            stroke: "alt+shift+up",
            dom_key: "ArrowUp",
            dom_code: "ArrowUp",
            mods: mods_alt_shift(),
        },
        BoundKey {
            stroke: "alt+shift+down",
            dom_key: "ArrowDown",
            dom_code: "ArrowDown",
            mods: mods_alt_shift(),
        },
        BoundKey {
            stroke: "alt+shift+left",
            dom_key: "ArrowLeft",
            dom_code: "ArrowLeft",
            mods: mods_alt_shift(),
        },
        BoundKey {
            stroke: "alt+shift+right",
            dom_key: "ArrowRight",
            dom_code: "ArrowRight",
            mods: mods_alt_shift(),
        },
        // Navigation & editing
        BoundKey {
            stroke: "home",
            dom_key: "Home",
            dom_code: "Home",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "end",
            dom_key: "End",
            dom_code: "End",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "delete",
            dom_key: "Delete",
            dom_code: "Delete",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "insert",
            dom_key: "Insert",
            dom_code: "Insert",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "pageup",
            dom_key: "PageUp",
            dom_code: "PageUp",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "pagedown",
            dom_key: "PageDown",
            dom_code: "PageDown",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "shift+home",
            dom_key: "Home",
            dom_code: "Home",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "shift+end",
            dom_key: "End",
            dom_code: "End",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "shift+delete",
            dom_key: "Delete",
            dom_code: "Delete",
            mods: mods_shift(),
        },
        BoundKey {
            stroke: "ctrl+home",
            dom_key: "Home",
            dom_code: "Home",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+end",
            dom_key: "End",
            dom_code: "End",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+delete",
            dom_key: "Delete",
            dom_code: "Delete",
            mods: mods_ctrl(),
        },
        // Function keys F1..F12
        BoundKey {
            stroke: "f1",
            dom_key: "F1",
            dom_code: "F1",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f2",
            dom_key: "F2",
            dom_code: "F2",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f3",
            dom_key: "F3",
            dom_code: "F3",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f4",
            dom_key: "F4",
            dom_code: "F4",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f5",
            dom_key: "F5",
            dom_code: "F5",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f6",
            dom_key: "F6",
            dom_code: "F6",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f7",
            dom_key: "F7",
            dom_code: "F7",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f8",
            dom_key: "F8",
            dom_code: "F8",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f9",
            dom_key: "F9",
            dom_code: "F9",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f10",
            dom_key: "F10",
            dom_code: "F10",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f11",
            dom_key: "F11",
            dom_code: "F11",
            mods: mods_none(),
        },
        BoundKey {
            stroke: "f12",
            dom_key: "F12",
            dom_code: "F12",
            mods: mods_none(),
        },
        // Ctrl punctuation
        BoundKey {
            stroke: "ctrl+space",
            dom_key: " ",
            dom_code: "Space",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+[",
            dom_key: "[",
            dom_code: "BracketLeft",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+\\",
            dom_key: "\\",
            dom_code: "Backslash",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+]",
            dom_key: "]",
            dom_code: "BracketRight",
            mods: mods_ctrl(),
        },
        BoundKey {
            stroke: "ctrl+-",
            dom_key: "-",
            dom_code: "Minus",
            mods: mods_ctrl(),
        },
    ];

    const CTRL_LETTERS: [(&str, &str, &str); 26] = [
        ("ctrl+a", "a", "KeyA"),
        ("ctrl+b", "b", "KeyB"),
        ("ctrl+c", "c", "KeyC"),
        ("ctrl+d", "d", "KeyD"),
        ("ctrl+e", "e", "KeyE"),
        ("ctrl+f", "f", "KeyF"),
        ("ctrl+g", "g", "KeyG"),
        ("ctrl+h", "h", "KeyH"),
        ("ctrl+i", "i", "KeyI"),
        ("ctrl+j", "j", "KeyJ"),
        ("ctrl+k", "k", "KeyK"),
        ("ctrl+l", "l", "KeyL"),
        ("ctrl+m", "m", "KeyM"),
        ("ctrl+n", "n", "KeyN"),
        ("ctrl+o", "o", "KeyO"),
        ("ctrl+p", "p", "KeyP"),
        ("ctrl+q", "q", "KeyQ"),
        ("ctrl+r", "r", "KeyR"),
        ("ctrl+s", "s", "KeyS"),
        ("ctrl+t", "t", "KeyT"),
        ("ctrl+u", "u", "KeyU"),
        ("ctrl+v", "v", "KeyV"),
        ("ctrl+w", "w", "KeyW"),
        ("ctrl+x", "x", "KeyX"),
        ("ctrl+y", "y", "KeyY"),
        ("ctrl+z", "z", "KeyZ"),
    ];

    for (stroke, dom_key, dom_code) in CTRL_LETTERS {
        if !apple && stroke == "ctrl+q" {
            continue;
        }
        keys.push(BoundKey {
            stroke,
            dom_key,
            dom_code,
            mods: mods_ctrl(),
        });
    }

    if !apple || option_as_alt != OptionAsAltMode::False {
        const ALT_LETTERS: [(&str, &str, &str); 26] = [
            ("alt+a", "a", "KeyA"),
            ("alt+b", "b", "KeyB"),
            ("alt+c", "c", "KeyC"),
            ("alt+d", "d", "KeyD"),
            ("alt+e", "e", "KeyE"),
            ("alt+f", "f", "KeyF"),
            ("alt+g", "g", "KeyG"),
            ("alt+h", "h", "KeyH"),
            ("alt+i", "i", "KeyI"),
            ("alt+j", "j", "KeyJ"),
            ("alt+k", "k", "KeyK"),
            ("alt+l", "l", "KeyL"),
            ("alt+m", "m", "KeyM"),
            ("alt+n", "n", "KeyN"),
            ("alt+o", "o", "KeyO"),
            ("alt+p", "p", "KeyP"),
            ("alt+q", "q", "KeyQ"),
            ("alt+r", "r", "KeyR"),
            ("alt+s", "s", "KeyS"),
            ("alt+t", "t", "KeyT"),
            ("alt+u", "u", "KeyU"),
            ("alt+v", "v", "KeyV"),
            ("alt+w", "w", "KeyW"),
            ("alt+x", "x", "KeyX"),
            ("alt+y", "y", "KeyY"),
            ("alt+z", "z", "KeyZ"),
        ];
        for (stroke, dom_key, dom_code) in ALT_LETTERS {
            keys.push(BoundKey {
                stroke,
                dom_key,
                dom_code,
                mods: mods_alt(),
            });
        }
    }

    if apple {
        keys.push(BoundKey {
            stroke: "cmd+backspace",
            dom_key: "Backspace",
            dom_code: "Backspace",
            mods: mods_cmd(),
        });
        keys.push(BoundKey {
            stroke: "cmd+left",
            dom_key: "ArrowLeft",
            dom_code: "ArrowLeft",
            mods: mods_cmd(),
        });
        keys.push(BoundKey {
            stroke: "cmd+right",
            dom_key: "ArrowRight",
            dom_code: "ArrowRight",
            mods: mods_cmd(),
        });
    }

    keys
}

/// High-performance Ghostty (`libghostty-vt`) native terminal component for Native Shell (NSH).
///
/// Renders via hardware GPU surface (`"nsh-ghostty.surface"` with `wgpu` / HarmonyOS GLES3 /
/// WebGL 2) when enabled and registered, or seamlessly falls back to NSH's native batched
/// Canvas `Painter` across desktop, mobile, HarmonyOS, and web targets. Usable identically
/// from Rust (`ghostty_terminal()`) and TSX (`<GhosttyTerminal />`).
#[component(methods = GhosttyTerminalApi)]
pub fn GhosttyTerminal(
    props: GhosttyTerminalProps,
    cx: Scope<GhosttyTerminalEvent>,
) -> impl IntoElement {
    let initial_theme = resolve_theme(
        props.theme.get_untracked(),
        dark(),
        props.custom_theme.get_untracked().as_deref(),
        None,
    );
    let scrollback = props.scrollback.get_untracked() as usize;
    let mut initial_engine = GhosttyEngine::new(80, 24, scrollback, initial_theme);
    initial_engine.set_default_cursor_style(
        props.cursor_style.get_untracked(),
        props.cursor_blink.get_untracked(),
    );
    initial_engine.set_clipboard_write_allowed(props.clipboard_write.get_untracked());
    initial_engine.set_clipboard_read_allowed(props.clipboard_read.get_untracked());
    initial_engine.set_option_as_alt(props.macos_option_as_alt.get_untracked());

    let session_id = allocate_session();
    cleanup(move || {
        release_session(session_id);
    });

    let zoom_scale = signal(1.0_f32);
    let imperative_custom_theme = signal(None::<String>);
    let resolved_theme = computed(move || {
        let prop_patch = props.custom_theme.get();
        let imp_patch = imperative_custom_theme.get();
        resolve_theme(
            props.theme.get(),
            dark(),
            prop_patch.as_deref(),
            imp_patch.as_deref(),
        )
    });
    let family = move || resolve_font_family(props.font_family.get());
    let eff_font_size = move || {
        let base = props.font_size.get().0.max(6.0);
        Points((base * zoom_scale.get().clamp(0.5, 3.0)).clamp(6.0, 96.0))
    };
    let eff_line_height = move || {
        let base = props.line_height.get().0.max(8.0);
        Points((base * zoom_scale.get().clamp(0.5, 3.0)).clamp(8.0, 144.0))
    };
    let cell_width = computed(move || {
        let fs = eff_font_size().0;
        let css = format_font_css(&family(), fs, false, false);
        let measured = measure_text(&css, "0000000000").0 / 10.0;
        Points(if measured.is_finite() && measured > 0.5 {
            measured
        } else {
            fs * 0.6
        })
    });

    let state = TermState {
        engine: Rc::new(RefCell::new(initial_engine)),
        props,
        cx,
        owner: Owner::current(),
        sink: element_ref(),
        session_id,
        rev: signal(0),
        frame_rev: signal(0),
        bounds: signal(Bounds::default()),
        focused: signal(false),
        composition: signal(None),
        cursor_blink_on: signal(true),
        blink_reset: signal(0),
        zoom_scale,
        hovered_link: signal(None),
        imperative_custom_theme,
        cell_width,
        applied_size: Rc::new(Cell::new(None)),
        pending_resize: Rc::new(Cell::new(None)),
        sink_text: Rc::default(),
        last_selection: Rc::default(),
        drag: Rc::new(Cell::new(None)),
        scrollbar_dragging: Rc::new(Cell::new(false)),
        mouse_button_down: Rc::new(Cell::new(None)),
        wheel_accum: Rc::new(Cell::new(0.0)),
        touch_is_finger: Rc::new(Cell::new(false)),
        touch_last_y: Rc::new(Cell::new(None)),
        touch_scroll_accum: Rc::new(Cell::new(0.0)),
        cached_frame: Rc::default(),
    };

    cx.methods(GhosttyTerminalApi {
        term: state.clone(),
    });
    state.bind_keys();

    // Sync theme preset + custom JSON patch + system appearance (light/dark) into the engine.
    {
        let s = state.clone();
        effect(move || {
            let resolved = resolved_theme.get();
            s.engine.borrow_mut().set_theme(resolved);
            *s.cached_frame.borrow_mut() = None;
            s.bump_rev(false);
        });
    }

    // Sync default cursor style, blink, clipboard write/read policies, and macOS Option-as-Alt.
    {
        let s = state.clone();
        effect(move || {
            let style = props.cursor_style.get();
            let blink = props.cursor_blink.get();
            let clip_write = props.clipboard_write.get();
            let clip_read = props.clipboard_read.get();
            let opt_alt = props.macos_option_as_alt.get();
            {
                let mut eng = s.engine.borrow_mut();
                eng.set_default_cursor_style(style, blink);
                eng.set_clipboard_write_allowed(clip_write);
                eng.set_clipboard_read_allowed(clip_read);
                eng.set_option_as_alt(opt_alt);
            }
            s.bump_rev(false);
        });
    }

    // Recompute cell grid when font size, line height, zoom, or padding changes after layout.
    // Deliberately reads `bounds` untracked so `on_layout` drives layout-triggered resizes directly.
    {
        let s = state.clone();
        effect(move || {
            let _ = s.cell_width.get();
            let _ = eff_line_height();
            let _ = props.padding.get();
            let b = s.bounds.get_untracked();
            if b.size.width.0 > 0.0 && b.size.height.0 > 0.0 {
                s.schedule_resize_for_bounds(b);
            }
        });
    }

    // Cursor blink timer: runs ONLY while focused and `cursor_blink` is true; resets solid on activity.
    {
        let s = state.clone();
        effect(move || {
            let active = s.focused.get() && props.cursor_blink.get();
            let _ = s.blink_reset.get();
            s.cursor_blink_on.set(true);
            if !active {
                return;
            }
            let blink_sig = s.cursor_blink_on;
            set_interval(CURSOR_BLINK_INTERVAL, move || {
                blink_sig.update(|on| *on = !*on);
            });
        });
    }

    let use_gpu = computed(move || match props.renderer.get() {
        TerminalRendererMode::Gpu => true,
        TerminalRendererMode::Canvas => false,
        TerminalRendererMode::Auto => has_native_surface(),
    });

    // When native GPU surface mode is active, publish fresh `Arc<GpuScene>` reactively.
    {
        let s = state.clone();
        effect(move || {
            if !use_gpu.get() {
                return;
            }
            let rev = s.rev.get();
            let b = s.bounds.get();
            let focused = s.focused.get();
            let comp = s.composition.get();
            let blink_on = s.cursor_blink_on.get();
            let ligatures = props.ligatures.get();
            let hovered_link = s.hovered_link.get();
            let post_process = props.post_process_shader.get();
            let post_process_wgsl = post_process.as_deref().filter(|w| !w.trim().is_empty());
            let _ = resolved_theme.get();
            let gpu_metrics = s.build_gpu_metrics(b, true);
            let frame = s.frame_for_rev(rev);
            let theme = s.engine.borrow().theme().clone();
            let overlay = GpuOverlay {
                focused,
                composition: comp.as_deref(),
                cursor_blink_on: blink_on,
                theme: &theme,
                ligatures,
                hovered_link,
                post_process_wgsl,
            };
            let scene = Arc::new(build_gpu_scene(&frame, &gpu_metrics, &overlay));
            let published = publish_scene(s.session_id, scene);
            s.frame_rev.set(published);
        });
    }

    // Visual surface: switches cleanly between native GPU surface and Canvas `Painter`.
    let surface_state = state.clone();
    let surface = dynamic(move || {
        if use_gpu.get() {
            let sid = surface_state.session_id;
            let frame_rev = surface_state.frame_rev;
            let b_sig = surface_state.bounds;
            let focused_sig = surface_state.focused;
            native(NATIVE_SURFACE_COMPONENT)
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .pointer_events(PointerEvents::None)
                .prop("sessionId", move || serde_json::json!(sid))
                .prop("frameRev", move || serde_json::json!(frame_rev.get()))
                .prop("width", move || serde_json::json!(b_sig.get().size.width.0))
                .prop("height", move || {
                    serde_json::json!(b_sig.get().size.height.0)
                })
                .prop("fontFamily", move || serde_json::json!(family().as_str()))
                .prop("fontSize", move || serde_json::json!(eff_font_size().0))
                .prop("lineHeight", move || serde_json::json!(eff_line_height().0))
                .prop("padding", move || serde_json::json!(props.padding.get().0))
                .prop("theme", move || {
                    serde_json::json!(props.theme.get().js_name())
                })
                .prop("ligatures", move || {
                    serde_json::json!(props.ligatures.get())
                })
                .prop("postProcessShader", move || {
                    serde_json::json!(props.post_process_shader.get().as_deref())
                })
                .prop("focused", move || serde_json::json!(focused_sig.get()))
                .into_element()
        } else {
            let paint_state = surface_state.clone();
            canvas(move || {
                let rev = paint_state.rev.get();
                let b = paint_state.bounds.get();
                let focused = paint_state.focused.get();
                let comp = paint_state.composition.get();
                let blink_on = paint_state.cursor_blink_on.get();
                let hovered_link = paint_state.hovered_link.get();
                let _ = resolved_theme.get();
                let paint_metrics = paint_state.build_paint_metrics(b, true);
                let frame = paint_state.frame_for_rev(rev);
                let theme = paint_state.engine.borrow().theme().clone();
                let paint_overlay = PaintOverlay {
                    focused,
                    composition: comp.as_deref(),
                    cursor_blink_on: blink_on,
                    theme: &theme,
                    hovered_link,
                };
                paint_frame(&frame, &paint_metrics, &paint_overlay)
            })
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .right_0()
            .pointer_events(PointerEvents::None)
            .into_element()
        }
    });

    // Hidden IME sink placed directly over the cursor cell so platform candidate popups align.
    let ime_sink = build_ime_sink(state.clone(), props, eff_line_height);

    let (
        s_layout,
        s_key_down,
        s_key_up,
        s_wheel,
        s_press_down,
        s_press_up,
        s_mouse_move,
        s_mouse_leave,
        s_mouse_up,
        s_ctx_menu,
        s_touch,
        s_claim,
        s_grant,
        s_move,
        s_release,
        s_term,
        s_pinch,
        s_a11y,
    ) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );
    let capture_focused = state.focused;
    let hovered_sig = state.hovered_link;

    view()
        .relative()
        .overflow_hidden()
        .cursor(Cursor::Text)
        .style_when(
            move || hovered_sig.get().is_some(),
            |s| s.cursor(Cursor::Pointer),
        )
        .bg(move || resolved_theme.get().background.to_hsla())
        .optional_label(move || {
            let custom = props.accessibility_label.get();
            if use_gpu.get() {
                let rev = s_a11y.rev.get();
                let frame = s_a11y.frame_for_rev(rev);
                let title = s_a11y.engine.borrow().title();
                Some(format_gpu_accessibility_label(
                    custom.as_deref(),
                    &title,
                    &frame,
                ))
            } else {
                custom.filter(|label| !label.is_empty())
            }
        })
        .capture_keys(move || {
            if capture_focused.get() {
                KeyCapture::All
            } else {
                KeyCapture::None
            }
        })
        .on_layout(move |b: &Bounds<Points>| {
            if s_layout.bounds.get_untracked() != *b {
                s_layout.bounds.set(*b);
            }
            s_layout.schedule_resize_for_bounds(*b);
        })
        .on_key_down(move |ev: &KeyEvent| s_key_down.handle_key_down(ev))
        .on_key_up(move |ev: &KeyEvent| s_key_up.handle_key_up(ev))
        .on_wheel(move |ev: &WheelEvent| s_wheel.handle_wheel(ev))
        .on_press_down(move |ev: &PressEvent| s_press_down.handle_press_down(ev))
        .on_press_up(move |ev: &PressEvent| s_press_up.handle_press_up(ev))
        .on_mouse_move(move |ev: &MouseEvent| s_mouse_move.handle_mouse_move(ev))
        .on_mouse_leave(move |_: &MouseEvent| s_mouse_leave.handle_mouse_leave())
        .on_mouse_up(move |ev: &MouseEvent| s_mouse_up.handle_mouse_up(ev))
        .on_context_menu(move |ev: &ContextMenuEvent| s_ctx_menu.handle_context_menu(ev))
        .on_touch(move |ev: &nsh_core::TouchEvent| s_touch.handle_touch_event(ev))
        .claim_touches(TouchClaim::on_move().ask(move |req: &ClaimRequest| {
            let mobile_or_touch = s_claim.touch_is_finger.get() || !is_desktop();
            if mobile_or_touch && req.event.gesture.delta.y.0.abs() > 4.0 {
                req.claim();
            }
        }))
        .on_responder_grant(move |ev: &ResponderEvent| s_grant.handle_responder_grant(ev))
        .on_responder_move(move |ev: &ResponderEvent| s_move.handle_responder_move(ev))
        .on_responder_release(move |_: &ResponderEvent| s_release.handle_responder_end())
        .on_responder_terminate(move |_: &ResponderEvent| s_term.handle_responder_end())
        .on_pinch(move |ev: &PinchEvent| s_pinch.handle_pinch(ev))
        .child(surface)
        .child(ime_sink)
}

fn build_ime_sink(
    state: TermState,
    props: GhosttyTerminalProps,
    eff_line_height: impl Fn() -> Points + Copy + 'static,
) -> impl IntoElement {
    let place = {
        let s = state.clone();
        computed(move || {
            let rev = s.rev.get();
            let frame = s.frame_for_rev(rev);
            let pad = props.padding.get().0.max(0.0);
            let cw = s.cell_width.get().0.max(1.0);
            let lh = eff_line_height().0.max(1.0);
            let col = frame.cursor.col.min(frame.cols.saturating_sub(1));
            let row = frame.cursor.row.min(frame.rows.saturating_sub(1));
            point(px(pad + f32::from(col) * cw), px(pad + f32::from(row) * lh))
        })
    };

    let (s_change, s_compose, s_paste, s_focus, s_blur) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );

    input()
        .element_ref(&state.sink)
        .absolute()
        .left(move || Length::from(place.get().x))
        .top(move || Length::from(place.get().y))
        .w(px(1.0))
        .h(move || Length::from(eff_line_height()))
        .pointer_events(PointerEvents::None)
        .p_0()
        .border(px(0.0))
        .bg(AdaptiveColor::TRANSPARENT)
        .text_color(AdaptiveColor::TRANSPARENT)
        .opacity(0.02)
        .caret(false)
        .auto_correct(false)
        .auto_capitalize(AutoCapitalize::None)
        .paste_behavior(PasteBehavior::Report)
        .value(String::new())
        .label(move || props.accessibility_label.get().unwrap_or_default())
        .on_change(move |text: &str| s_change.sink_changed(text))
        .on_composition_change(move |comp: &Composition| s_compose.sink_composed(comp))
        .on_paste(move |paste: &PasteEvent| s_paste.paste(&paste.text))
        .on_focus(move || s_focus.on_focus_changed(true))
        .on_blur(move || s_blur.on_focus_changed(false))
}

fn resolve_theme(
    name: TerminalThemeName,
    is_dark: bool,
    prop_custom_json: Option<&str>,
    imperative_custom_json: Option<&str>,
) -> TerminalTheme {
    let mut resolved = TerminalTheme::from_name(name, is_dark);
    if let Some(json) = prop_custom_json
        && !json.trim().is_empty()
        && let Ok(patched) = resolved.apply_custom_json(json)
    {
        resolved = patched;
    }
    if let Some(json) = imperative_custom_json
        && !json.trim().is_empty()
        && let Ok(patched) = resolved.apply_custom_json(json)
    {
        resolved = patched;
    }
    resolved
}

fn point_in_bounds(pos: Point<Points>, rect: Bounds<Points>) -> bool {
    pos.x.0 >= rect.origin.x.0
        && pos.x.0 <= rect.origin.x.0 + rect.size.width.0
        && pos.y.0 >= rect.origin.y.0
        && pos.y.0 <= rect.origin.y.0 + rect.size.height.0
}

fn scrollbar_row_for_y(y: f32, track: Bounds<Points>, sb: ScrollbarInfo) -> Option<usize> {
    if sb.total <= sb.len {
        return None;
    }
    let max_offset = sb.total.saturating_sub(sb.len);
    if max_offset == 0 {
        return None;
    }
    let track_h = track.size.height.0.max(1.0);
    let ratio = ((y - track.origin.y.0) / track_h).clamp(0.0, 1.0);
    Some(((ratio as f64) * (max_offset as f64)).round() as usize)
}

fn last_non_empty_frame_line(frame: &TerminalFrame) -> String {
    const MAX_CHARS: usize = 160;
    for row in frame.rows_data.iter().rev() {
        if row.runs.is_empty() {
            continue;
        }
        let mut line = String::new();
        for run in &row.runs {
            if !run.attrs.invisible {
                line.push_str(&run.text);
            }
        }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            return trimmed.chars().take(MAX_CHARS).collect();
        }
    }
    String::new()
}

fn format_gpu_accessibility_label(
    base: Option<&str>,
    title: &str,
    frame: &TerminalFrame,
) -> SharedString {
    let prefix = base
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Terminal");
    let title_trimmed = title.trim();
    let last_line = last_non_empty_frame_line(frame);

    let mut parts: Vec<&str> = Vec::with_capacity(3);
    parts.push(prefix);
    if !title_trimmed.is_empty() && title_trimmed != prefix {
        parts.push(title_trimmed);
    }
    if !last_line.is_empty() && last_line != title_trimmed && last_line != prefix {
        parts.push(last_line.as_str());
    }
    parts.join(" — ").into()
}

/// Filter [`bound_keys`] against OS-reserved keystrokes (such as `F11` full-screen on
/// Windows / Linux / HarmonyOS desktop) so `on_key_with` never panics or logs errors on any host.
fn bindable_keys(
    current_os: nsh_core::platform::Os,
    apple: bool,
    option_as_alt: OptionAsAltMode,
) -> Vec<BoundKey> {
    bound_keys(apple, option_as_alt)
        .into_iter()
        .filter(|binding| {
            nsh_core::keymap::Keystroke::parse_with(binding.stroke, apple)
                .is_ok_and(|parsed| parsed.reserved(current_os).is_none())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Rgb;

    #[test]
    fn every_bound_key_parses_for_apple_and_non_apple() {
        for apple in [true, false] {
            for mode in [
                OptionAsAltMode::False,
                OptionAsAltMode::True,
                OptionAsAltMode::Left,
                OptionAsAltMode::Right,
            ] {
                for binding in bound_keys(apple, mode) {
                    nsh_core::keymap::Keystroke::parse_with(binding.stroke, apple)
                        .unwrap_or_else(|e| panic!("invalid keystroke `{}`: {e}", binding.stroke));
                }
            }
        }
    }

    #[test]
    fn bindable_keys_exclude_os_reserved_keystrokes() {
        use nsh_core::platform::Os;
        for (current_os, apple) in [
            (Os::MacOs, true),
            (Os::Ios, true),
            (Os::Windows, false),
            (Os::Linux, false),
            (Os::Android, false),
            (Os::Web, false),
        ] {
            let keys = bindable_keys(current_os, apple, OptionAsAltMode::True);
            for binding in &keys {
                let parsed = nsh_core::keymap::Keystroke::parse_with(binding.stroke, apple)
                    .expect("valid keystroke");
                assert!(
                    parsed.reserved(current_os).is_none(),
                    "`{}` must not be bound on {current_os:?}",
                    binding.stroke
                );
            }
            if matches!(current_os, Os::Windows | Os::Linux) {
                assert!(
                    !keys.iter().any(|b| b.stroke == "f11"),
                    "F11 is reserved on {current_os:?}"
                );
            }
        }
    }

    #[test]
    fn resolve_theme_layers_prop_and_imperative_custom_json() {
        let resolved = resolve_theme(
            TerminalThemeName::GhosttyDark,
            true,
            Some(r##"{"background":"#102030","foreground":"#abcdef"}"##),
            Some(r##"{"foreground":"#fedcba"}"##),
        );
        assert_eq!(resolved.background, Rgb(0x10, 0x20, 0x30));
        assert_eq!(resolved.foreground, Rgb(0xfe, 0xdc, 0xba));
    }

    #[test]
    fn scrollbar_row_for_y_maps_top_middle_and_bottom() {
        let track = bounds(point(px(642.0), px(4.0)), size(px(14.0), px(400.0)));
        let sb = ScrollbarInfo {
            total: 124,
            offset: 100,
            len: 24,
        };
        assert_eq!(scrollbar_row_for_y(4.0, track, sb), Some(0));
        assert_eq!(scrollbar_row_for_y(204.0, track, sb), Some(50));
        assert_eq!(scrollbar_row_for_y(404.0, track, sb), Some(100));
        assert_eq!(scrollbar_row_for_y(-50.0, track, sb), Some(0));
        assert_eq!(scrollbar_row_for_y(999.0, track, sb), Some(100));
        assert_eq!(
            scrollbar_row_for_y(
                100.0,
                track,
                ScrollbarInfo {
                    total: 24,
                    offset: 0,
                    len: 24,
                }
            ),
            None
        );
    }

    #[test]
    fn gpu_accessibility_label_summarizes_base_title_and_last_line() {
        let mut engine = GhosttyEngine::new(
            40,
            6,
            100,
            TerminalTheme::from_name(TerminalThemeName::GhosttyDark, true),
        );
        engine.feed(b"\x1b]2;zsh - nsh\x07$ cargo test\r\nok 42 passed");
        let frame = engine.frame();
        let label = format_gpu_accessibility_label(Some("Main Shell"), &engine.title(), &frame);
        assert!(label.contains("Main Shell"), "label was: {label}");
        assert!(label.contains("zsh - nsh"), "label was: {label}");
        assert!(label.contains("ok 42 passed"), "label was: {label}");
    }
}
