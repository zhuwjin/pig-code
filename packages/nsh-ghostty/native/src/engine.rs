//! High-performance `libghostty-vt` terminal engine with incremental row caching,
//! DEC 2026 synchronized output, viewport-anchored scrolling, search, selection,
//! hyperlinks, snapshots, and Kitty/xterm input encoding.

use std::sync::Arc;

use nsh_core::keymap::Modifiers;
use nsh_core::prelude::PropEnum;
use unicode_width::UnicodeWidthChar;

use crate::input::{TermMouseButton, encode_key_legacy};
use crate::theme::{Rgb, TerminalTheme};

#[cfg(not(target_arch = "wasm32"))]
use crate::input::apple_line_editing_bytes;

#[cfg(not(target_arch = "wasm32"))]
use std::{
    cell::{Cell as StdCell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

#[cfg(not(target_arch = "wasm32"))]
use ghostty_vt::{
    Event as VtEvent, RenderState, Terminal, TerminalOptions, fmt, focus,
    key::{self, KittyKeyFlags},
    kitty::graphics::{
        ImageFormat as VtImageFormat, PlacementIterator, RustPngDecoder, set_png_decoder,
    },
    mouse, paste,
    render::{
        self, CellIterator, CursorVisualStyle, Dirty, ImageIterator, ImageLayer, RowIterator,
    },
    screen::{CellContentTag, CellWide, RowSemanticPrompt, Screen},
    search::Search,
    selection::{self, FormatOptions, SelectLineOptions, SelectWordOptions, Selection},
    snapshot,
    style::{Palette, RgbColor, StyleColor, Underline},
    terminal::{
        ClipboardWritePolicy, ColorScheme, CursorStyle as VtCursorStyle, Mode, Point,
        PointCoordinate, PointSpace, ProgressState, ScrollViewport,
    },
};

#[cfg(not(target_arch = "wasm32"))]
use crate::input::{build_ghostty_key_event, to_ghostty_mods};

/// Visual shape of the terminal cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PropEnum)]
pub enum GhosttyCursorStyle {
    /// Solid filled block cursor covering the cell.
    #[default]
    Block,
    /// Thin vertical bar cursor at the left edge of the cell.
    Bar,
    /// Horizontal underline cursor at the bottom edge of the cell.
    Underline,
    /// Outlined hollow block cursor.
    Hollow,
}

/// How macOS Option keys are interpreted by the terminal key encoder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PropEnum)]
pub enum OptionAsAltMode {
    /// Preserve native macOS Option behavior (dead keys and accented characters).
    #[default]
    False,
    /// Treat both Left and Right Option keys as Alt/Meta.
    True,
    /// Treat only the Left Option key as Alt/Meta.
    Left,
    /// Treat only the Right Option key as Alt/Meta.
    Right,
}

/// Underline decoration style for a terminal text run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UnderlineKind {
    /// No underline decoration.
    #[default]
    None,
    /// Single straight underline (SGR 4 / 4:1).
    Single,
    /// Double straight underline (SGR 4:2).
    Double,
    /// Curly/wavy undercurl (SGR 4:3).
    Curly,
    /// Dotted underline (SGR 4:4).
    Dotted,
    /// Dashed underline (SGR 4:5).
    Dashed,
}

/// Resolved visual attributes shared by every cell in a [`FrameRun`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellAttrs {
    /// Resolved foreground RGB color, or `None` for the terminal's default foreground.
    pub fg: Option<Rgb>,
    /// Resolved background RGB color, or `None` for the terminal's default background.
    pub bg: Option<Rgb>,
    /// Resolved underline RGB color, or `None` to inherit the effective foreground.
    pub underline_color: Option<Rgb>,
    /// Bold weight (SGR 1).
    pub bold: bool,
    /// Italic slant (SGR 3).
    pub italic: bool,
    /// Faint / dimmed intensity (SGR 2).
    pub faint: bool,
    /// Blinking attribute (SGR 5).
    pub blink: bool,
    /// Inverse video (swap fg and bg, SGR 7).
    pub inverse: bool,
    /// Invisible / concealed text (SGR 8).
    pub invisible: bool,
    /// Strikethrough line (SGR 9).
    pub strikethrough: bool,
    /// Overline decoration (SGR 53).
    pub overline: bool,
    /// Underline decoration style (SGR 4 / 4:x).
    pub underline: UnderlineKind,
}

/// A contiguous horizontal span of styled text within a [`FrameRow`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameRun {
    /// Starting 0-based column index.
    pub col: u16,
    /// Width of this run in terminal grid cells.
    pub cols: u16,
    /// UTF-8 text of the cells in this run.
    pub text: String,
    /// Visual style attributes for this run.
    pub attrs: CellAttrs,
    /// True if any cell in this run is wide (2 cells) or a multi-codepoint grapheme cluster.
    pub has_wide: bool,
}

/// A merged horizontal span of cells sharing a non-default background color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BgSpan {
    /// Starting 0-based column index.
    pub col: u16,
    /// Span width in terminal grid cells.
    pub cols: u16,
    /// Resolved background RGB color.
    pub color: Rgb,
}

/// OSC 133 semantic shell prompt classification for a terminal row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SemanticPromptKind {
    /// Regular output row (not a shell prompt).
    #[default]
    None,
    /// Primary shell prompt row (`OSC 133 ; A`).
    Prompt,
    /// Secondary/continuation prompt row.
    Continuation,
}

/// Z-order layer for an inline Kitty Graphics image placement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImageLayerKind {
    /// Drawn beneath terminal cell backgrounds (`z < i32::MIN / 2`).
    BelowBackground,
    /// Drawn above cell backgrounds and beneath terminal text (`i32::MIN / 2 <= z < 0`).
    BelowText,
    /// Drawn above terminal text (`z >= 0`).
    #[default]
    AboveText,
}

/// Decoded RGBA8 pixel buffer for one Kitty Graphics image texture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameImageData {
    /// Image identifier referenced by [`FrameImagePlacement::image_id`].
    pub id: u32,
    /// Monotonic generation stamp for GPU texture cache invalidation.
    pub generation: u64,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Straight-alpha RGBA8 pixel bytes (`width * height * 4`).
    pub rgba: Arc<[u8]>,
}

/// Viewport-relative geometry and z-ordering for one visible Kitty Graphics placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameImagePlacement {
    /// Image identifier matching a [`FrameImageData::id`].
    pub image_id: u32,
    /// Generation stamp matching [`FrameImageData::generation`].
    pub image_generation: u64,
    /// Placement identifier (`0` if unspecified).
    pub placement_id: u32,
    /// Z-order rendering layer relative to backgrounds and text.
    pub layer: ImageLayerKind,
    /// Fine z-index ordering within [`Self::layer`] (lower draws first).
    pub z: i32,
    /// 0-based viewport column of the top-left corner (may be negative).
    pub viewport_col: i32,
    /// 0-based viewport row of the top-left corner (may be negative when scrolled above top).
    pub viewport_row: i32,
    /// Placement width in grid columns.
    pub grid_cols: u32,
    /// Placement height in grid rows.
    pub grid_rows: u32,
    /// Horizontal pixel offset within the top-left cell.
    pub cell_offset_x: u32,
    /// Vertical pixel offset within the top-left cell.
    pub cell_offset_y: u32,
    /// Target rendered width in pixels (`0` means derive from `grid_cols * cell_width`).
    pub pixel_width: u32,
    /// Target rendered height in pixels (`0` means derive from `grid_rows * cell_height`).
    pub pixel_height: u32,
    /// Source crop rectangle x origin in image pixels.
    pub source_x: u32,
    /// Source crop rectangle y origin in image pixels.
    pub source_y: u32,
    /// Source crop rectangle width in image pixels (`0` = full image width).
    pub source_width: u32,
    /// Source crop rectangle height in image pixels (`0` = full image height).
    pub source_height: u32,
}

/// Classification of a clickable link detected at a terminal cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DetectedLinkKind {
    /// Explicit OSC 8 terminal hyperlink escape sequence.
    Osc8,
    /// Automatically detected URL (`http://`, `https://`, `file://`, `mailto:`).
    Url,
    /// Automatically detected source file path with line/column (`path/file.rs:42:5`).
    FilePath,
}

/// Clickable link or file path detected at a viewport cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedLink {
    /// Resolved target URL or file-path string.
    pub url: String,
    /// Inclusive 0-based starting column on the row.
    pub start_col: u16,
    /// Inclusive 0-based ending column on the row.
    pub end_col: u16,
    /// Classification of the detected link.
    pub kind: DetectedLinkKind,
}

/// Render-ready snapshot of one visible viewport row, shared across frames via [`Arc`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameRow {
    /// Stable opaque row identity across render-state updates.
    pub id: [u64; 2],
    /// Whether this row soft-wraps into the following row.
    pub wrapped: bool,
    /// Inclusive `(start_col, end_col)` selection range on this row, if any.
    pub selection: Option<(u16, u16)>,
    /// OSC 133 semantic prompt classification for this row.
    pub semantic_prompt: SemanticPromptKind,
    /// Merged non-default cell background spans.
    pub bgs: Vec<BgSpan>,
    /// Merged styled text runs.
    pub runs: Vec<FrameRun>,
}

/// Render-ready cursor state in viewport coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameCursor {
    /// 0-based column in the viewport.
    pub col: u16,
    /// 0-based row in the viewport.
    pub row: u16,
    /// Whether the cursor is visible according to DEC mode 25.
    pub visible: bool,
    /// Whether the cursor lies inside the visible viewport.
    pub in_viewport: bool,
    /// Whether the cursor should blink.
    pub blinking: bool,
    /// Visual cursor shape.
    pub style: GhosttyCursorStyle,
    /// True when the cursor rests on the trailing spacer of a wide character.
    pub at_wide_tail: bool,
}

/// A viewport-relative highlight span (such as a search match).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    /// 0-based viewport row index.
    pub row: u16,
    /// Inclusive starting column.
    pub start_col: u16,
    /// Inclusive ending column.
    pub end_col: u16,
    /// True if this span belongs to the currently active search match.
    pub active: bool,
}

/// Scrollback and viewport geometry for scrollbar rendering and scroll anchoring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollbarInfo {
    /// Total rows in the active screen including scrollback.
    pub total: u64,
    /// 0-based row offset of the viewport's top row from the top of scrollback.
    pub offset: u64,
    /// Visible viewport height in rows.
    pub len: u64,
}

impl ScrollbarInfo {
    /// Returns `true` when the viewport is pinned to the live bottom of the terminal.
    #[inline]
    pub fn at_bottom(self) -> bool {
        self.offset.saturating_add(self.len) >= self.total
    }
}

/// Complete immutable snapshot of a visible terminal viewport for rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalFrame {
    /// Viewport width in columns.
    pub cols: u16,
    /// Viewport height in rows.
    pub rows: u16,
    /// Monotonically increasing frame revision counter.
    pub revision: u64,
    /// Effective default foreground color (respecting OSC 10 overrides).
    pub fg: Rgb,
    /// Effective default background color (respecting OSC 11 overrides).
    pub bg: Rgb,
    /// Effective cursor color (respecting OSC 12 overrides).
    pub cursor_color: Rgb,
    /// Visible viewport rows (`rows_data.len() == rows as usize`), shared via [`Arc`].
    pub rows_data: Vec<Arc<FrameRow>>,
    /// Cursor geometry and visual style.
    pub cursor: FrameCursor,
    /// Scrollbar geometry.
    pub scrollbar: ScrollbarInfo,
    /// Search match highlight spans currently visible in the viewport.
    pub search_highlights: Vec<HighlightSpan>,
    /// Visible Kitty Graphics image placements sorted by `(layer, z)`.
    pub images: Vec<FrameImagePlacement>,
    /// Decoded RGBA8 textures referenced by [`Self::images`] (deduplicated by `(id, generation)`).
    pub image_textures: Vec<FrameImageData>,
}

/// High-level terminal side-effect event produced while feeding VT output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhosttyEvent {
    /// Bytes to write back to the PTY (query responses and mode reports).
    PtyWrite(Vec<u8>),
    /// Terminal title changed via OSC 0 or OSC 2.
    TitleChanged(String),
    /// Current working directory changed via OSC 7, OSC 9, or OSC 1337.
    PwdChanged(String),
    /// Terminal bell (`0x07`).
    Bell,
    /// Program wrote text to the clipboard (OSC 52 / OSC 5522).
    ClipboardWrite {
        /// Decoded UTF-8 clipboard payload.
        text: String,
    },
    /// Program requested reading the system clipboard via OSC 52 `?` query.
    ClipboardRead {
        /// Clipboard selection target (e.g. `"c"` for clipboard, `"p"` for primary).
        location: String,
    },
    /// Program emitted a desktop notification (OSC 9 / OSC 777).
    DesktopNotification {
        /// Notification title (may be empty).
        title: String,
        /// Notification body text.
        body: String,
    },
    /// Program reported taskbar/command progress (OSC 9;4).
    ProgressReport {
        /// State name: `"remove"`, `"set"`, `"error"`, `"indeterminate"`, or `"pause"`.
        state: String,
        /// Optional percentage in `0..=100`.
        progress: Option<u8>,
    },
    /// Synchronized output (DEC mode 2026) entered (`true`) or exited (`false`).
    RenderHold(bool),
}

// ---------------------------------------------------------------------------
// Cross-platform shared helpers (injected images, OSC 52, links, prompts)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct InjectedImage {
    placement: FrameImagePlacement,
    texture: FrameImageData,
    screen_row: usize,
}

fn collect_visible_injected_images(
    injected: &[InjectedImage],
    scrollbar: ScrollbarInfo,
    rows: u16,
    out_placements: &mut Vec<FrameImagePlacement>,
    out_textures: &mut Vec<FrameImageData>,
) {
    let vp_top = scrollbar.offset as i64;
    let vp_rows = i64::from(rows);
    for img in injected {
        let rel_row = img.screen_row as i64 - vp_top;
        let bottom = rel_row.saturating_add(i64::from(img.placement.grid_rows.max(1)));
        if bottom <= 0 || rel_row >= vp_rows {
            continue;
        }
        let mut p = img.placement;
        p.viewport_row = rel_row.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        out_placements.push(p);
        if !out_textures
            .iter()
            .any(|t| t.id == img.texture.id && t.generation == img.texture.generation)
        {
            out_textures.push(img.texture.clone());
        }
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(any(target_arch = "wasm32", test))]
fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut vals = [0u8; 4];
    let mut count = 0usize;
    let mut pad = 0usize;
    for &b in input.as_bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            vals[count] = 0;
            count += 1;
        } else {
            if pad > 0 {
                return None;
            }
            let v = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            vals[count] = v;
            count += 1;
        }
        if count == 4 {
            out.push((vals[0] << 2) | (vals[1] >> 4));
            if pad < 2 {
                out.push((vals[1] << 4) | (vals[2] >> 2));
            }
            if pad == 0 {
                out.push((vals[2] << 6) | vals[3]);
            }
            count = 0;
            pad = 0;
        }
    }
    if count != 0 {
        return None;
    }
    Some(out)
}

fn encode_osc52_reply(text: &str) -> Vec<u8> {
    let encoded = base64_encode(text.as_bytes());
    format!("\x1b]52;c;{encoded}\x1b\\").into_bytes()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Osc52State {
    #[default]
    Ground,
    Esc,
    Osc,
    OscEsc,
}

/// Lightweight streaming scanner that intercepts OSC 52 `?` clipboard read queries
/// even when split across arbitrary chunk boundaries.
#[derive(Debug, Default)]
struct Osc52ReadScanner {
    state: Osc52State,
    buf: Vec<u8>,
    overflowed: bool,
}

impl Osc52ReadScanner {
    fn reset(&mut self) {
        self.state = Osc52State::Ground;
        self.buf.clear();
        self.overflowed = false;
    }

    fn scan(&mut self, bytes: &[u8], allow_read: bool, events: &mut Vec<GhosttyEvent>) {
        for &b in bytes {
            match self.state {
                Osc52State::Ground => {
                    if b == 0x1b {
                        self.state = Osc52State::Esc;
                    }
                }
                Osc52State::Esc => {
                    if b == b']' {
                        self.state = Osc52State::Osc;
                        self.buf.clear();
                        self.overflowed = false;
                    } else if b == 0x1b {
                        self.state = Osc52State::Esc;
                    } else {
                        self.state = Osc52State::Ground;
                    }
                }
                Osc52State::Osc => {
                    if b == 0x07 {
                        self.finish(allow_read, events);
                        self.state = Osc52State::Ground;
                    } else if b == 0x1b {
                        self.state = Osc52State::OscEsc;
                    } else if !self.overflowed {
                        if self.buf.len() < 128 {
                            self.buf.push(b);
                        } else {
                            self.overflowed = true;
                        }
                    }
                }
                Osc52State::OscEsc => {
                    if b == b'\\' {
                        self.finish(allow_read, events);
                        self.state = Osc52State::Ground;
                    } else if b == b']' {
                        self.buf.clear();
                        self.overflowed = false;
                        self.state = Osc52State::Osc;
                    } else {
                        self.state = Osc52State::Ground;
                    }
                }
            }
        }
    }

    fn finish(&mut self, allow_read: bool, events: &mut Vec<GhosttyEvent>) {
        if !allow_read || self.overflowed {
            self.buf.clear();
            return;
        }
        if let Ok(s) = std::str::from_utf8(&self.buf)
            && let Some(rest) = s.strip_prefix("52;")
            && let Some((loc, payload)) = rest.split_once(';')
            && payload == "?"
        {
            let location = if loc.is_empty() {
                "c".to_owned()
            } else {
                loc.to_owned()
            };
            events.push(GhosttyEvent::ClipboardRead { location });
        }
        self.buf.clear();
    }
}

fn resolve_prompt_jump(
    prompt_rows: &[usize],
    sb: ScrollbarInfo,
    last_prompt_row: Option<usize>,
    prev: bool,
) -> Option<usize> {
    if prompt_rows.is_empty() {
        return None;
    }
    let anchor = if let Some(r) = last_prompt_row {
        r
    } else if sb.at_bottom() {
        prompt_rows
            .last()
            .copied()
            .filter(|&p| p >= sb.offset as usize)
            .unwrap_or(sb.offset as usize)
    } else {
        sb.offset as usize
    };
    if prev {
        prompt_rows.iter().copied().rev().find(|&p| p < anchor)
    } else {
        prompt_rows.iter().copied().find(|&p| p > anchor)
    }
}

fn detect_auto_link_in_line(line: &str, target_col: u16) -> Option<DetectedLink> {
    if line.is_empty() {
        return None;
    }

    // Build `(byte_offset, char, col_start, col_width)` table so wide CJK/emoji
    // characters earlier on the row map to exact grid columns.
    let mut entries: Vec<(usize, char, u16, u16)> = Vec::with_capacity(line.len());
    let mut col: u16 = 0;
    for (byte_idx, ch) in line.char_indices() {
        let w = ch.width().unwrap_or(1).max(1) as u16;
        entries.push((byte_idx, ch, col, w));
        col = col.saturating_add(w);
    }

    // Find entry containing `target_col`.
    let target_idx = entries
        .iter()
        .position(|&(_, _, c, w)| target_col >= c && target_col < c.saturating_add(w))?;

    // Expand to whitespace-delimited token around `target_idx`.
    let is_token_break = |ch: char| {
        ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '`' | '\u{0000}'..='\u{001f}')
    };
    if is_token_break(entries[target_idx].1) {
        return None;
    }
    let mut start_i = target_idx;
    while start_i > 0 && !is_token_break(entries[start_i - 1].1) {
        start_i -= 1;
    }
    let mut end_i = target_idx;
    while end_i + 1 < entries.len() && !is_token_break(entries[end_i + 1].1) {
        end_i += 1;
    }

    // Strip leading wrapper delimiters like `'('`, `'['`, `'{'`, `'\''`.
    while start_i < end_i && matches!(entries[start_i].1, '(' | '[' | '{' | '\'') {
        start_i += 1;
    }

    let start_byte = entries[start_i].0;
    let end_byte = entries[end_i].0 + entries[end_i].1.len_utf8();
    let raw_token = &line[start_byte..end_byte];

    // 1. Check URL schemes anywhere inside the token (e.g. `url=https://...`).
    for scheme in ["https://", "http://", "file://", "mailto:"] {
        if let Some(rel) = raw_token.find(scheme) {
            let abs_start_byte = start_byte + rel;
            let Some(url_start_i) = entries.iter().position(|e| e.0 == abs_start_byte) else {
                continue;
            };
            let mut url_end_i = end_i;
            // Trim trailing sentence punctuation while keeping balanced parentheses.
            while url_end_i > url_start_i {
                let ch = entries[url_end_i].1;
                let trim = match ch {
                    '.' | ',' | ';' | ':' | '!' | '?' | '\'' => true,
                    ')' => {
                        let s = &line[entries[url_start_i].0..entries[url_end_i].0 + 1];
                        let opens = s.bytes().filter(|&b| b == b'(').count();
                        let closes = s.bytes().filter(|&b| b == b')').count();
                        closes > opens
                    }
                    ']' => {
                        let s = &line[entries[url_start_i].0..entries[url_end_i].0 + 1];
                        let opens = s.bytes().filter(|&b| b == b'[').count();
                        let closes = s.bytes().filter(|&b| b == b']').count();
                        closes > opens
                    }
                    '}' => {
                        let s = &line[entries[url_start_i].0..entries[url_end_i].0 + 1];
                        let opens = s.bytes().filter(|&b| b == b'{').count();
                        let closes = s.bytes().filter(|&b| b == b'}').count();
                        closes > opens
                    }
                    _ => false,
                };
                if trim {
                    url_end_i -= 1;
                } else {
                    break;
                }
            }
            let s_col = entries[url_start_i].2;
            let e_col = entries[url_end_i]
                .2
                .saturating_add(entries[url_end_i].3)
                .saturating_sub(1);
            if target_col >= s_col && target_col <= e_col {
                let url_str = &line[entries[url_start_i].0
                    ..entries[url_end_i].0 + entries[url_end_i].1.len_utf8()];
                if url_str.len() > scheme.len() {
                    return Some(DetectedLink {
                        url: url_str.to_owned(),
                        start_col: s_col,
                        end_col: e_col,
                        kind: DetectedLinkKind::Url,
                    });
                }
            }
        }
    }

    // 2. Check file path with `:line` or `:line:col` (e.g. `native/src/engine.rs:42:5`).
    let mut fp_end_i = end_i;
    while fp_end_i > start_i
        && matches!(
            entries[fp_end_i].1,
            ')' | ']' | '}' | ',' | ';' | ':' | '!' | '?' | '\'' | '.'
        )
    {
        fp_end_i -= 1;
    }
    let fp_s_col = entries[start_i].2;
    let fp_e_col = entries[fp_end_i]
        .2
        .saturating_add(entries[fp_end_i].3)
        .saturating_sub(1);
    if target_col >= fp_s_col && target_col <= fp_e_col {
        let cand = &line[entries[start_i].0..entries[fp_end_i].0 + entries[fp_end_i].1.len_utf8()];
        if is_file_path_with_line(cand) {
            return Some(DetectedLink {
                url: cand.to_owned(),
                start_col: fp_s_col,
                end_col: fp_e_col,
                kind: DetectedLinkKind::FilePath,
            });
        }
    }

    None
}

fn is_file_path_with_line(token: &str) -> bool {
    // Strip trailing `:<col>` and `:<line>` digits.
    let (prefix, last) = match token.rsplit_once(':') {
        Some(pair) => pair,
        None => return false,
    };
    if last.is_empty() || !last.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let path_part = match prefix.rsplit_once(':') {
        Some((p2, maybe_line))
            if !maybe_line.is_empty() && maybe_line.bytes().all(|b| b.is_ascii_digit()) =>
        {
            p2
        }
        _ => prefix,
    };
    if path_part.len() < 3 || path_part.contains("://") {
        return false;
    }
    let valid_chars = path_part
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'~' | b'+'));
    if !valid_chars {
        return false;
    }
    // Require a file extension (e.g. `.rs`, `.ts`, `.tsx`, `.md`) or path slash with filename.
    let file_name = path_part.rsplit('/').next().unwrap_or(path_part);
    if let Some((stem, ext)) = file_name.rsplit_once('.') {
        !stem.is_empty()
            && !ext.is_empty()
            && ext.len() <= 10
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    } else {
        false
    }
}

// ---------------------------------------------------------------------------
// Native implementation backed by `libghostty-vt`
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
struct HoldCapture {
    held: bool,
    theme: TerminalTheme,
    render_state: Option<RenderState>,
    row_iter: Option<RowIterator>,
    cell_iter: Option<CellIterator>,
    captured_frame: Option<TerminalFrame>,
}

#[cfg(not(target_arch = "wasm32"))]
impl HoldCapture {
    fn new(theme: TerminalTheme) -> Self {
        Self {
            held: false,
            theme,
            render_state: None,
            row_iter: None,
            cell_iter: None,
            captured_frame: None,
        }
    }
}

/// High-performance terminal engine backed by Ghostty's `libghostty-vt` on all native
/// targets (macOS, iOS, Windows, Linux, HarmonyOS, Android), with a pure-Rust `wasm32`
/// crate implementation (Web JS uses official `ghostty-vt.wasm`).
#[cfg(not(target_arch = "wasm32"))]
pub struct GhosttyEngine {
    term: Terminal,
    render_state: RenderState,
    row_iter: RowIterator,
    cell_iter: CellIterator,
    image_iter: ImageIterator,
    image_cache: HashMap<(u32, u64), FrameImageData>,
    last_image_gen: u64,
    injected_images: Vec<InjectedImage>,
    next_injected_id: u32,
    next_injected_gen: u64,
    key_encoder: key::Encoder,
    mouse_encoder: mouse::Encoder,
    search: Search,
    search_query: String,
    search_dirty: bool,
    theme: TerminalTheme,
    default_cursor_style: GhosttyCursorStyle,
    default_cursor_blink: bool,
    option_as_alt: OptionAsAltMode,
    clipboard_write_allowed: bool,
    clipboard_read_allowed: bool,
    osc52_scanner: Osc52ReadScanner,
    last_prompt_row: Option<usize>,
    cols: u16,
    rows: u16,
    max_scrollback_lines: usize,
    max_scrollback_bytes: usize,
    revision: u64,
    force_rebuild: bool,
    cached_rows_by_id: HashMap<[u64; 2], Arc<FrameRow>>,
    last_frame: Option<TerminalFrame>,
    hold_capture: Rc<RefCell<HoldCapture>>,
    held_frame: Option<TerminalFrame>,
}

#[cfg(not(target_arch = "wasm32"))]
fn to_vt_rgb(c: Rgb) -> RgbColor {
    RgbColor {
        r: c.0,
        g: c.1,
        b: c.2,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn from_vt_rgb(c: RgbColor) -> Rgb {
    Rgb(c.r, c.g, c.b)
}

#[cfg(not(target_arch = "wasm32"))]
fn to_vt_cursor_style(style: GhosttyCursorStyle) -> VtCursorStyle {
    match style {
        GhosttyCursorStyle::Block => VtCursorStyle::Block,
        GhosttyCursorStyle::Bar => VtCursorStyle::Bar,
        GhosttyCursorStyle::Underline => VtCursorStyle::Underline,
        GhosttyCursorStyle::Hollow => VtCursorStyle::BlockHollow,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn from_vt_cursor_style(style: CursorVisualStyle) -> GhosttyCursorStyle {
    match style {
        CursorVisualStyle::Block => GhosttyCursorStyle::Block,
        CursorVisualStyle::Bar => GhosttyCursorStyle::Bar,
        CursorVisualStyle::Underline => GhosttyCursorStyle::Underline,
        CursorVisualStyle::BlockHollow => GhosttyCursorStyle::Hollow,
        _ => GhosttyCursorStyle::Block,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn from_vt_underline(u: Underline) -> UnderlineKind {
    match u {
        Underline::None => UnderlineKind::None,
        Underline::Single => UnderlineKind::Single,
        Underline::Double => UnderlineKind::Double,
        Underline::Curly => UnderlineKind::Curly,
        Underline::Dotted => UnderlineKind::Dotted,
        Underline::Dashed => UnderlineKind::Dashed,
        _ => UnderlineKind::Single,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn from_vt_semantic_prompt(sp: RowSemanticPrompt) -> SemanticPromptKind {
    match sp {
        RowSemanticPrompt::None => SemanticPromptKind::None,
        RowSemanticPrompt::Prompt => SemanticPromptKind::Prompt,
        RowSemanticPrompt::Continuation => SemanticPromptKind::Continuation,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn from_vt_image_layer(layer: ImageLayer) -> ImageLayerKind {
    match layer {
        ImageLayer::BelowBackground => ImageLayerKind::BelowBackground,
        ImageLayer::BelowText => ImageLayerKind::BelowText,
        ImageLayer::AboveText => ImageLayerKind::AboveText,
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::missing_const_for_thread_local)]
fn ensure_kitty_png_decoder() {
    thread_local! {
        static INSTALLED: StdCell<bool> = const { StdCell::new(false) };
    }
    INSTALLED.with(|flag| {
        if !flag.get() {
            let _ = set_png_decoder(Some(Box::new(RustPngDecoder::new())));
            flag.set(true);
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn decode_kitty_image_rgba(
    id: u32,
    generation: u64,
    width: u32,
    height: u32,
    format: VtImageFormat,
    raw: &[u8],
) -> Option<FrameImageData> {
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    if pixel_count == 0 {
        return None;
    }
    let expected_rgba = pixel_count.checked_mul(4)?;
    let rgba_vec: Vec<u8> = match format {
        VtImageFormat::Rgba => {
            if raw.len() < expected_rgba {
                return None;
            }
            raw[..expected_rgba].to_vec()
        }
        VtImageFormat::Rgb => {
            let expected_rgb = pixel_count.checked_mul(3)?;
            if raw.len() < expected_rgb {
                return None;
            }
            let mut out = Vec::with_capacity(expected_rgba);
            let (chunks, _) = raw[..expected_rgb].as_chunks::<3>();
            for &[r, g, b] in chunks {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            out
        }
        VtImageFormat::GrayAlpha => {
            let expected_ga = pixel_count.checked_mul(2)?;
            if raw.len() < expected_ga {
                return None;
            }
            let mut out = Vec::with_capacity(expected_rgba);
            let (chunks, _) = raw[..expected_ga].as_chunks::<2>();
            for &[y, a] in chunks {
                out.extend_from_slice(&[y, y, y, a]);
            }
            out
        }
        VtImageFormat::Gray => {
            if raw.len() < pixel_count {
                return None;
            }
            let mut out = Vec::with_capacity(expected_rgba);
            for &y in &raw[..pixel_count] {
                out.push(y);
                out.push(y);
                out.push(y);
                out.push(255);
            }
            out
        }
        VtImageFormat::Png => {
            // libghostty decodes PNG into RGBA when RustPngDecoder is installed.
            if raw.len() < expected_rgba {
                return None;
            }
            raw[..expected_rgba].to_vec()
        }
        _ => return None,
    };
    Some(FrameImageData {
        id,
        generation,
        width,
        height,
        rgba: Arc::from(rgba_vec),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn to_vt_option_as_alt(mode: OptionAsAltMode) -> key::OptionAsAlt {
    match mode {
        OptionAsAltMode::False => key::OptionAsAlt::False,
        OptionAsAltMode::True => key::OptionAsAlt::True,
        OptionAsAltMode::Left => key::OptionAsAlt::Left,
        OptionAsAltMode::Right => key::OptionAsAlt::Right,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn is_dark_bg(bg: Rgb) -> bool {
    let luma = (bg.0 as u32 * 299 + bg.1 as u32 * 587 + bg.2 as u32 * 114) / 1000;
    luma < 128
}

#[cfg(not(target_arch = "wasm32"))]
fn scrollback_byte_budget(max_lines: usize) -> usize {
    if max_lines == 0 {
        0
    } else {
        // Generous upper byte cap so `set_scrollback_max_lines` governs normal
        // lines while ultra-long lines remain memory-bounded.
        max_lines
            .saturating_mul(2048)
            .clamp(4 * 1024 * 1024, 64 * 1024 * 1024)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn apply_theme_to_terminal(term: &mut Terminal, theme: &TerminalTheme) {
    let _ = term.set_default_fg_color(Some(to_vt_rgb(theme.foreground)));
    let _ = term.set_default_bg_color(Some(to_vt_rgb(theme.background)));
    let _ = term.set_default_cursor_color(Some(to_vt_rgb(theme.cursor)));
    let palette = Palette(theme.palette.map(to_vt_rgb));
    let _ = term.set_default_color_palette(Some(palette));
    term.set_color_scheme(Some(if is_dark_bg(theme.background) {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    }));
}

#[cfg(not(target_arch = "wasm32"))]
fn install_render_hold_cb(term: &mut Terminal, hold: Rc<RefCell<HoldCapture>>) {
    term.set_render_hold(Some(Box::new(move |t, held| {
        let mut guard = hold.borrow_mut();
        guard.held = held;
        if !held {
            guard.captured_frame = None;
            return;
        }
        let HoldCapture {
            theme,
            render_state,
            row_iter,
            cell_iter,
            captured_frame,
            ..
        } = &mut *guard;
        let rs = match render_state {
            Some(rs) => rs,
            None => match RenderState::new() {
                Ok(rs) => render_state.insert(rs),
                Err(_) => return,
            },
        };
        let ri = match row_iter {
            Some(ri) => ri,
            None => match RowIterator::new() {
                Ok(ri) => row_iter.insert(ri),
                Err(_) => return,
            },
        };
        let ci = match cell_iter {
            Some(ci) => ci,
            None => match CellIterator::new() {
                Ok(ci) => cell_iter.insert(ci),
                Err(_) => return,
            },
        };
        let Ok(snapshot) = rs.update(t) else {
            return;
        };
        let cols = snapshot.cols().unwrap_or_else(|_| t.cols().unwrap_or(80));
        let rows = snapshot.rows().unwrap_or_else(|_| t.rows().unwrap_or(24));
        let colors = snapshot.colors().ok();
        let default_fg = colors
            .as_ref()
            .map(|c| from_vt_rgb(c.foreground))
            .unwrap_or(theme.foreground);
        let default_bg = colors
            .as_ref()
            .map(|c| from_vt_rgb(c.background))
            .unwrap_or(theme.background);
        let cursor_color = colors
            .as_ref()
            .and_then(|c| c.cursor.map(from_vt_rgb))
            .unwrap_or(theme.cursor);
        let palette: [Rgb; 256] = colors
            .as_ref()
            .map(|c| c.palette.map(from_vt_rgb))
            .unwrap_or(theme.palette);
        let cursor = match snapshot.cursor().ok() {
            Some(c) => match c.viewport {
                Some(vp) => FrameCursor {
                    col: vp.x,
                    row: vp.y,
                    visible: c.visible,
                    in_viewport: true,
                    blinking: c.blinking,
                    style: from_vt_cursor_style(c.visual_style),
                    at_wide_tail: vp.at_wide_tail,
                },
                None => FrameCursor {
                    col: t.cursor_x().unwrap_or(0),
                    row: t.cursor_y().unwrap_or(0),
                    visible: c.visible,
                    in_viewport: false,
                    blinking: c.blinking,
                    style: from_vt_cursor_style(c.visual_style),
                    at_wide_tail: false,
                },
            },
            None => FrameCursor::default(),
        };
        let scrollbar = match t.scrollbar() {
            Ok(sb) => ScrollbarInfo {
                total: sb.total,
                offset: sb.offset,
                len: sb.len,
            },
            Err(_) => ScrollbarInfo {
                total: u64::from(rows),
                offset: 0,
                len: u64::from(rows),
            },
        };
        let mut rows_data = Vec::with_capacity(rows as usize);
        let mut scratch = String::with_capacity(32);
        if let Ok(mut row_iteration) = ri.update(&snapshot) {
            while let Some(row) = row_iteration.next() {
                let row_id = row.id().map(|id| id.0).unwrap_or([0, 0]);
                let row_sel = row.selection().ok().flatten().map(|s| (s.start_x, s.end_x));
                rows_data.push(Arc::new(extract_row(
                    row,
                    ci,
                    row_id,
                    row_sel,
                    default_fg,
                    &palette,
                    &mut scratch,
                )));
            }
        }
        while rows_data.len() < rows as usize {
            rows_data.push(Arc::new(FrameRow {
                id: [0, 0],
                wrapped: false,
                selection: None,
                semantic_prompt: SemanticPromptKind::None,
                bgs: Vec::new(),
                runs: Vec::new(),
            }));
        }
        let _ = snapshot.clean();
        *captured_frame = Some(TerminalFrame {
            cols,
            rows,
            revision: 0,
            fg: default_fg,
            bg: default_bg,
            cursor_color,
            rows_data,
            cursor,
            scrollbar,
            search_highlights: Vec::new(),
            images: Vec::new(),
            image_textures: Vec::new(),
        });
    })));
}

#[cfg(not(target_arch = "wasm32"))]
impl GhosttyEngine {
    /// Create a new Ghostty terminal engine with `cols` × `rows`, retaining up
    /// to `max_scrollback_lines` scrollback lines and initialized with `theme`.
    pub fn new(cols: u16, rows: u16, max_scrollback_lines: usize, theme: TerminalTheme) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let max_scrollback_bytes = scrollback_byte_budget(max_scrollback_lines);

        let mut term = Terminal::new(TerminalOptions {
            cols,
            rows,
            max_scrollback: max_scrollback_bytes,
        })
        .expect("libghostty-vt terminal creation failed");
        let _ = term.set_scrollback_max_lines(Some(max_scrollback_lines));
        let _ = term.set_continuation_max_bytes(65_536);
        term.set_xtversion(Some(format!("nsh-ghostty {}", env!("CARGO_PKG_VERSION"))));
        term.set_clipboard_write_policy(ClipboardWritePolicy::Allow);
        apply_theme_to_terminal(&mut term, &theme);

        ensure_kitty_png_decoder();

        let hold_capture = Rc::new(RefCell::new(HoldCapture::new(theme.clone())));
        install_render_hold_cb(&mut term, Rc::clone(&hold_capture));

        let render_state = RenderState::new().expect("render state creation failed");
        let row_iter = RowIterator::new().expect("row iterator creation failed");
        let cell_iter = CellIterator::new().expect("cell iterator creation failed");
        let image_iter = ImageIterator::new().expect("image iterator creation failed");
        let key_encoder = key::Encoder::new().expect("key encoder creation failed");
        let mouse_encoder = mouse::Encoder::new().expect("mouse encoder creation failed");
        let search = Search::new(&term).expect("search creation failed");

        Self {
            term,
            render_state,
            row_iter,
            cell_iter,
            image_iter,
            image_cache: HashMap::new(),
            last_image_gen: 0,
            injected_images: Vec::new(),
            next_injected_id: 0x8000_0001,
            next_injected_gen: 1,
            key_encoder,
            mouse_encoder,
            search,
            search_query: String::new(),
            search_dirty: false,
            theme,
            default_cursor_style: GhosttyCursorStyle::Block,
            default_cursor_blink: false,
            option_as_alt: OptionAsAltMode::False,
            clipboard_write_allowed: true,
            clipboard_read_allowed: false,
            osc52_scanner: Osc52ReadScanner::default(),
            last_prompt_row: None,
            cols,
            rows,
            max_scrollback_lines,
            max_scrollback_bytes,
            revision: 0,
            force_rebuild: true,
            cached_rows_by_id: HashMap::with_capacity(rows as usize),
            last_frame: None,
            hold_capture,
            held_frame: None,
        }
    }

    /// Return the currently configured [`TerminalTheme`].
    pub fn theme(&self) -> &TerminalTheme {
        &self.theme
    }

    /// Replace the active [`TerminalTheme`] and update default terminal colors and palette.
    pub fn set_theme(&mut self, theme: TerminalTheme) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        self.hold_capture.borrow_mut().theme = self.theme.clone();
        apply_theme_to_terminal(&mut self.term, &self.theme);
        self.cached_rows_by_id.clear();
        self.force_rebuild = true;
    }

    /// Parse a custom runtime theme JSON patch, apply it on top of the current theme,
    /// and update terminal colors and palette immediately.
    pub fn set_custom_theme_json(&mut self, json: &str) -> Result<(), String> {
        let patched = self.theme.apply_custom_json(json)?;
        self.set_theme(patched);
        Ok(())
    }

    /// Configure the default cursor shape and blink preference (used on DECSCUSR 0 reset).
    pub fn set_default_cursor_style(&mut self, style: GhosttyCursorStyle, blink: bool) {
        self.default_cursor_style = style;
        self.default_cursor_blink = blink;
        let _ = self
            .term
            .set_default_cursor_style(Some(to_vt_cursor_style(style)));
        let _ = self.term.set_default_cursor_blink(Some(blink));
        self.force_rebuild = true;
    }

    /// Configure whether programs may write to the clipboard via OSC 52 / OSC 5522.
    pub fn set_clipboard_write_allowed(&mut self, allowed: bool) {
        self.clipboard_write_allowed = allowed;
        self.term.set_clipboard_write_policy(if allowed {
            ClipboardWritePolicy::Allow
        } else {
            ClipboardWritePolicy::Deny
        });
    }

    /// Configure whether OSC 52 `?` clipboard read queries emit [`GhosttyEvent::ClipboardRead`].
    pub fn set_clipboard_read_allowed(&mut self, allowed: bool) {
        self.clipboard_read_allowed = allowed;
    }

    /// Return whether OSC 52 clipboard read queries are currently permitted.
    pub fn is_clipboard_read_allowed(&self) -> bool {
        self.clipboard_read_allowed
    }

    /// Encode a host clipboard text reply for an OSC 52 `?` read query (`\x1b]52;c;<base64>\x1b\\`).
    pub fn encode_clipboard_read_reply(&self, text: &str) -> Vec<u8> {
        encode_osc52_reply(text)
    }

    /// Configure how macOS Option keys are handled by the key encoder.
    pub fn set_option_as_alt(&mut self, mode: OptionAsAltMode) {
        self.option_as_alt = mode;
    }

    /// Return the active [`OptionAsAltMode`] setting.
    pub fn option_as_alt(&self) -> OptionAsAltMode {
        self.option_as_alt
    }

    /// Feed raw VT/ANSI output bytes into the terminal and return all resulting events.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<GhosttyEvent> {
        if bytes.is_empty() {
            return Vec::new();
        }
        self.term.vt_write(bytes);
        if !self.search_query.is_empty() {
            self.search_dirty = true;
        }

        let mut out = Vec::new();
        self.osc52_scanner
            .scan(bytes, self.clipboard_read_allowed, &mut out);
        for ev in self.term.events() {
            match ev {
                VtEvent::PtyWrite(data) => out.push(GhosttyEvent::PtyWrite(data)),
                VtEvent::TitleChanged(title) => out.push(GhosttyEvent::TitleChanged(title)),
                VtEvent::PwdChanged(pwd) => out.push(GhosttyEvent::PwdChanged(pwd)),
                VtEvent::Bell => out.push(GhosttyEvent::Bell),
                VtEvent::ClipboardWrite(cw) => {
                    let text = cw
                        .contents
                        .iter()
                        .find(|c| c.mime.starts_with("text/plain") || c.mime.is_empty())
                        .or_else(|| cw.contents.first())
                        .map(|c| String::from_utf8_lossy(&c.data).into_owned())
                        .unwrap_or_default();
                    out.push(GhosttyEvent::ClipboardWrite { text });
                }
                VtEvent::DesktopNotification { title, body } => {
                    out.push(GhosttyEvent::DesktopNotification { title, body });
                }
                VtEvent::ProgressReport { state, progress } => {
                    let state_str = match state {
                        ProgressState::Remove => "remove",
                        ProgressState::Set => "set",
                        ProgressState::Error => "error",
                        ProgressState::Indeterminate => "indeterminate",
                        ProgressState::Pause => "pause",
                    };
                    out.push(GhosttyEvent::ProgressReport {
                        state: state_str.to_owned(),
                        progress,
                    });
                }
                VtEvent::RenderHold(held) => {
                    if !held {
                        self.held_frame = None;
                    }
                    out.push(GhosttyEvent::RenderHold(held));
                }
            }
        }
        out
    }

    /// Resize the terminal grid to `cols` × `rows` with pixel cell metrics.
    pub fn resize(&mut self, cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        self.cols = cols;
        self.rows = rows;
        let _ = self.term.resize(cols, rows, cell_width_px, cell_height_px);
        {
            let mut hold = self.hold_capture.borrow_mut();
            hold.held = false;
            hold.captured_frame = None;
        }
        self.held_frame = None;
        self.last_prompt_row = None;
        self.cached_rows_by_id.clear();
        self.force_rebuild = true;
        if !self.search_query.is_empty() {
            self.search_dirty = true;
        }
    }

    /// Perform a full terminal reset (RIS), clearing scrollback, screen, and modes.
    pub fn reset(&mut self) {
        self.term.reset();
        {
            let mut hold = self.hold_capture.borrow_mut();
            hold.held = false;
            hold.captured_frame = None;
        }
        self.held_frame = None;
        self.last_prompt_row = None;
        self.osc52_scanner.reset();
        self.image_cache.clear();
        self.injected_images.clear();
        self.last_image_gen = 0;
        self.cached_rows_by_id.clear();
        self.force_rebuild = true;
        if !self.search_query.is_empty() {
            self.search_dirty = true;
        }
    }

    /// Clear retained scrollback history while keeping the visible active screen intact.
    pub fn clear_scrollback(&mut self) {
        let _ = self.term.set_scrollback_max_bytes(Some(0));
        let _ = self
            .term
            .set_scrollback_max_bytes(Some(self.max_scrollback_bytes));
        let _ = self
            .term
            .set_scrollback_max_lines(Some(self.max_scrollback_lines));
        self.term.scroll_viewport(ScrollViewport::Bottom);
        self.last_prompt_row = None;
        self.force_rebuild = true;
        if !self.search_query.is_empty() {
            self.search_dirty = true;
        }
    }

    /// Current terminal width in columns.
    pub fn cols(&self) -> u16 {
        self.term.cols().unwrap_or(self.cols)
    }

    /// Current terminal height in rows.
    pub fn rows(&self) -> u16 {
        self.term.rows().unwrap_or(self.rows)
    }

    /// Current terminal window title set by OSC 0 / OSC 2.
    pub fn title(&self) -> String {
        self.term.title().unwrap_or("").to_owned()
    }

    /// Current working directory reported by OSC 7 / OSC 9 / OSC 1337.
    pub fn pwd(&self) -> String {
        self.term.pwd().unwrap_or("").to_owned()
    }

    /// Returns `true` when the alternate screen buffer is active.
    pub fn is_alternate_screen(&self) -> bool {
        matches!(self.term.active_screen(), Ok(Screen::Alternate))
    }

    /// Returns `true` when any terminal mouse tracking mode is enabled.
    pub fn is_mouse_tracking(&self) -> bool {
        self.term.is_mouse_tracking().unwrap_or(false)
    }

    /// Returns `true` when alternate-scroll mode (DEC mode 1007) is enabled.
    pub fn is_alt_scroll(&self) -> bool {
        self.term.mode(Mode::ALT_SCROLL).unwrap_or(false)
    }

    /// Returns `true` when focus reporting mode (DEC mode 1004) is enabled.
    pub fn is_focus_reporting(&self) -> bool {
        self.term.mode(Mode::FOCUS_EVENT).unwrap_or(false)
    }

    /// Returns `true` when bracketed paste mode (DEC mode 2004) is enabled.
    pub fn is_bracketed_paste(&self) -> bool {
        self.term.mode(Mode::BRACKETED_PASTE).unwrap_or(false)
    }

    /// Returns `true` when Kitty keyboard protocol `REPORT_ALL` flag is active.
    pub fn is_kitty_report_all_keys(&self) -> bool {
        self.term
            .kitty_keyboard_flags()
            .map(|f| f.contains(KittyKeyFlags::REPORT_ALL))
            .unwrap_or(false)
    }

    /// Returns `true` when application cursor keys mode (DECCKM / mode 1) is enabled.
    pub fn is_application_cursor(&self) -> bool {
        self.term.mode(Mode::DECCKM).unwrap_or(false)
    }

    /// Returns `true` while DEC mode 2026 synchronized output hold is active.
    pub fn is_render_held(&self) -> bool {
        self.term.mode(Mode::SYNC_OUTPUT).unwrap_or(false)
    }

    /// Return current scrollbar geometry (total rows, viewport offset, viewport height).
    pub fn scrollbar(&self) -> ScrollbarInfo {
        match self.term.scrollbar() {
            Ok(sb) => ScrollbarInfo {
                total: sb.total,
                offset: sb.offset,
                len: sb.len,
            },
            Err(_) => {
                let rows = u64::from(self.rows());
                ScrollbarInfo {
                    total: rows,
                    offset: 0,
                    len: rows,
                }
            }
        }
    }

    /// Scroll the viewport by `delta` rows (negative scrolls up into history,
    /// positive scrolls down toward live bottom).
    pub fn scroll_lines(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        self.term
            .scroll_viewport(ScrollViewport::Delta(delta as isize));
        self.last_prompt_row = None;
        self.force_rebuild = true;
    }

    /// Scroll the viewport to the oldest line in scrollback.
    pub fn scroll_to_top(&mut self) {
        self.term.scroll_viewport(ScrollViewport::Top);
        self.last_prompt_row = None;
        self.force_rebuild = true;
    }

    /// Pin the viewport back to the live bottom (active screen).
    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_viewport(ScrollViewport::Bottom);
        self.last_prompt_row = None;
        self.force_rebuild = true;
    }

    /// Scroll the viewport to an absolute 0-based row offset from the top of scrollback.
    pub fn scroll_to_row(&mut self, row: usize) {
        self.term.scroll_viewport(ScrollViewport::Row(row));
        self.last_prompt_row = None;
        self.force_rebuild = true;
    }

    /// Return all 0-based screen row indices marked as OSC 133 primary prompts.
    fn collect_prompt_rows(&self) -> Vec<usize> {
        let total = self.line_count();
        let mut prompts = Vec::new();
        for y in 0..total {
            let Ok(y32) = u32::try_from(y) else {
                break;
            };
            if let Ok(grid_ref) = self
                .term
                .grid_ref(Point::Screen(PointCoordinate { x: 0, y: y32 }))
                && let Ok(row) = grid_ref.row()
                && matches!(row.semantic_prompt(), Ok(RowSemanticPrompt::Prompt))
            {
                prompts.push(y);
            }
        }
        prompts
    }

    /// Scroll upward to the previous OSC 133 shell prompt row.
    ///
    /// Returns `true` if a previous prompt was found and navigated to.
    pub fn jump_to_prev_prompt(&mut self) -> bool {
        let prompts = self.collect_prompt_rows();
        let sb = self.scrollbar();
        let Some(target) = resolve_prompt_jump(&prompts, sb, self.last_prompt_row, true) else {
            return false;
        };
        self.term.scroll_viewport(ScrollViewport::Row(target));
        self.last_prompt_row = Some(target);
        self.force_rebuild = true;
        true
    }

    /// Scroll downward to the next OSC 133 shell prompt row.
    ///
    /// Returns `true` if a subsequent prompt was found and navigated to.
    pub fn jump_to_next_prompt(&mut self) -> bool {
        let prompts = self.collect_prompt_rows();
        let sb = self.scrollbar();
        let Some(target) = resolve_prompt_jump(&prompts, sb, self.last_prompt_row, false) else {
            return false;
        };
        self.term.scroll_viewport(ScrollViewport::Row(target));
        self.last_prompt_row = Some(target);
        self.force_rebuild = true;
        true
    }

    /// Select and return the OSC 133 command output block containing viewport cell `(col, row)`.
    pub fn select_command_output(&mut self, col: u16, row: u16) -> String {
        let pt = Point::Viewport(PointCoordinate {
            x: col.min(self.cols().saturating_sub(1)),
            y: u32::from(row.min(self.rows().saturating_sub(1))),
        });
        if let Ok(grid_ref) = self.term.grid_ref(pt)
            && let Ok(Some(sel)) = self.term.select_output(grid_ref)
        {
            let _ = self.term.set_selection(Some(&sel));
            self.force_rebuild = true;
            let opts = FormatOptions::new()
                .with_emit_format(fmt::Format::Plain)
                .with_unwrap(true)
                .with_trim(true);
            if let Ok(Some(bytes)) = self.term.format_selection_alloc(opts) {
                return String::from_utf8_lossy(&bytes).into_owned();
            }
        }
        String::new()
    }

    /// Return the number of active Kitty Graphics image placements (native + injected).
    pub fn kitty_image_count(&self) -> usize {
        let mut native_count = 0usize;
        if let Ok(graphics) = self.term.kitty_graphics()
            && graphics.generation().unwrap_or(0) > 0
            && let Ok(mut iter) = PlacementIterator::new()
            && let Ok(mut it) = iter.update(&graphics)
        {
            while it.next().is_some() {
                native_count += 1;
            }
        }
        native_count.saturating_add(self.injected_images.len())
    }

    /// Inject a raw RGBA8 inline image at viewport `(col, row)` spanning `cols` × `rows` cells
    /// on the [`ImageLayerKind::AboveText`] layer, returning its assigned image ID (or `0` on invalid input).
    #[allow(clippy::too_many_arguments)]
    pub fn inject_inline_image_rgba(
        &mut self,
        col: u16,
        row: u16,
        cols: u16,
        rows: u16,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> u32 {
        self.inject_inline_image_rgba_layered(
            col,
            row,
            cols,
            rows,
            width,
            height,
            rgba,
            ImageLayerKind::AboveText,
            0,
        )
    }

    /// Inject a raw RGBA8 inline image with an explicit Kitty Z-layer and z-index.
    #[allow(clippy::too_many_arguments)]
    pub fn inject_inline_image_rgba_layered(
        &mut self,
        col: u16,
        row: u16,
        cols: u16,
        rows: u16,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        layer: ImageLayerKind,
        z: i32,
    ) -> u32 {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4));
        if width == 0 || height == 0 || expected != Some(rgba.len()) {
            return 0;
        }
        let id = self.next_injected_id;
        self.next_injected_id = self.next_injected_id.wrapping_add(1).max(0x8000_0001);
        let generation = self.next_injected_gen;
        self.next_injected_gen = self.next_injected_gen.wrapping_add(1).max(1);
        let screen_row = (self.scrollbar().offset as usize).saturating_add(row as usize);
        let placement = FrameImagePlacement {
            image_id: id,
            image_generation: generation,
            placement_id: id,
            layer,
            z,
            viewport_col: i32::from(col),
            viewport_row: i32::from(row),
            grid_cols: u32::from(cols.max(1)),
            grid_rows: u32::from(rows.max(1)),
            cell_offset_x: 0,
            cell_offset_y: 0,
            pixel_width: 0,
            pixel_height: 0,
            source_x: 0,
            source_y: 0,
            source_width: width,
            source_height: height,
        };
        let texture = FrameImageData {
            id,
            generation,
            width,
            height,
            rgba: Arc::from(rgba),
        };
        self.injected_images.push(InjectedImage {
            placement,
            texture,
            screen_row,
        });
        self.force_rebuild = true;
        id
    }

    /// Remove all injected inline images.
    pub fn clear_injected_images(&mut self) {
        if !self.injected_images.is_empty() {
            self.injected_images.clear();
            self.force_rebuild = true;
        }
    }

    /// Search scrollback and screen for `query` (case-insensitive ASCII), returning
    /// `(total_matches, active_match_index)`. Passing an empty string clears search.
    pub fn search(&mut self, query: &str) -> (usize, Option<usize>) {
        if query.is_empty() {
            self.clear_search();
            return (0, None);
        }
        self.search_query.clear();
        self.search_query.push_str(query);
        let _ = self.search.set_needle(&self.term, Some(query));
        let _ = self.search.run(&self.term);
        self.search_dirty = false;

        let total = self.search.total_matches().unwrap_or(0);
        if total > 0 && self.search.selected_index().ok().flatten().is_none() {
            let _ = self.search.select_next(&self.term);
        }
        let active = self.search.selected_index().ok().flatten();
        self.force_rebuild = true;
        (total, active)
    }

    /// Advance to the next search match (older direction, wrapping around).
    pub fn find_next(&mut self) -> Option<usize> {
        if self.search_query.is_empty() {
            return None;
        }
        if self.search_dirty {
            let _ = self.search.run(&self.term);
            self.search_dirty = false;
        }
        if self.search.select_next(&self.term).unwrap_or(false) {
            self.force_rebuild = true;
            self.search.selected_index().ok().flatten()
        } else {
            None
        }
    }

    /// Move to the previous search match (newer direction, wrapping around).
    pub fn find_prev(&mut self) -> Option<usize> {
        if self.search_query.is_empty() {
            return None;
        }
        if self.search_dirty {
            let _ = self.search.run(&self.term);
            self.search_dirty = false;
        }
        if self.search.select_prev(&self.term).unwrap_or(false) {
            self.force_rebuild = true;
            self.search.selected_index().ok().flatten()
        } else {
            None
        }
    }

    /// Clear the active search query and all search match highlights.
    pub fn clear_search(&mut self) {
        self.search_query.clear();
        self.search_dirty = false;
        let _ = self.search.set_needle(&self.term, None);
        self.force_rebuild = true;
    }

    /// Select a range between two 0-based viewport cell coordinates.
    pub fn select_range(
        &mut self,
        start_col: u16,
        start_row: u16,
        end_col: u16,
        end_row: u16,
        rectangle: bool,
    ) {
        let max_x = self.cols().saturating_sub(1);
        let max_y = u32::from(self.rows().saturating_sub(1));
        let start = Point::Viewport(PointCoordinate {
            x: start_col.min(max_x),
            y: u32::from(start_row).min(max_y),
        });
        let end = Point::Viewport(PointCoordinate {
            x: end_col.min(max_x),
            y: u32::from(end_row).min(max_y),
        });
        if let (Ok(s_ref), Ok(e_ref)) = (self.term.grid_ref(start), self.term.grid_ref(end)) {
            let sel = Selection::new(s_ref, e_ref, rectangle);
            let _ = self.term.set_selection(Some(&sel));
            self.force_rebuild = true;
        }
    }

    /// Select the word under viewport cell `(col, row)` using Ghostty's word rules.
    pub fn select_word(&mut self, col: u16, row: u16) {
        let pt = Point::Viewport(PointCoordinate {
            x: col.min(self.cols().saturating_sub(1)),
            y: u32::from(row.min(self.rows().saturating_sub(1))),
        });
        if let Ok(grid_ref) = self.term.grid_ref(pt)
            && let Ok(Some(sel)) = self.term.select_word(SelectWordOptions::new(grid_ref))
        {
            let _ = self.term.set_selection(Some(&sel));
            self.force_rebuild = true;
        }
    }

    /// Select the logical line containing viewport row `row`.
    pub fn select_line(&mut self, row: u16) {
        let pt = Point::Viewport(PointCoordinate {
            x: 0,
            y: u32::from(row.min(self.rows().saturating_sub(1))),
        });
        if let Ok(grid_ref) = self.term.grid_ref(pt)
            && let Ok(Some(sel)) = self.term.select_line(SelectLineOptions::new(grid_ref))
        {
            let _ = self.term.set_selection(Some(&sel));
            self.force_rebuild = true;
        }
    }

    /// Select all selectable content in the active screen and scrollback.
    pub fn select_all(&mut self) {
        if let Ok(Some(sel)) = self.term.select_all() {
            let _ = self.term.set_selection(Some(&sel));
            self.force_rebuild = true;
        }
    }

    /// Clear any active text selection.
    pub fn clear_selection(&mut self) {
        let _ = self.term.set_selection(None);
        self.force_rebuild = true;
    }

    /// Return the plain-text contents of the active selection, if any.
    pub fn selection_text(&self) -> Option<String> {
        let opts = FormatOptions::new()
            .with_emit_format(fmt::Format::Plain)
            .with_unwrap(true)
            .with_trim(true);
        let bytes = self.term.format_selection_alloc(opts).ok()??;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Return the OSC 8 hyperlink URI at viewport cell `(col, row)`, if any.
    pub fn hyperlink_at(&self, col: u16, row: u16) -> Option<String> {
        let pt = Point::Viewport(PointCoordinate {
            x: col.min(self.cols().saturating_sub(1)),
            y: u32::from(row.min(self.rows().saturating_sub(1))),
        });
        let grid_ref = self.term.grid_ref(pt).ok()?;
        let cell = grid_ref.cell().ok()?;
        if !cell.has_hyperlink().unwrap_or(false) {
            return None;
        }
        let mut stack = [0u8; 256];
        match grid_ref.hyperlink_uri(&mut stack) {
            Ok(0) => None,
            Ok(len) => Some(String::from_utf8_lossy(&stack[..len]).into_owned()),
            Err(ghostty_vt::Error::OutOfSpace { required }) => {
                let mut heap = vec![0u8; required];
                let len = grid_ref.hyperlink_uri(&mut heap).ok()?;
                (len > 0).then(|| String::from_utf8_lossy(&heap[..len]).into_owned())
            }
            Err(_) => None,
        }
    }

    /// Detect a clickable link at viewport cell `(col, row)`, prioritizing explicit
    /// OSC 8 hyperlinks and falling back to automatic URL (`http://`, `https://`,
    /// `file://`, `mailto:`) and source file-path (`path/file.ext:line[:col]`) matching.
    pub fn detect_link_at(&self, col: u16, row: u16) -> Option<DetectedLink> {
        let cols = self.cols();
        let rows = self.rows();
        if col >= cols || row >= rows {
            return None;
        }
        if let Some(url) = self.hyperlink_at(col, row) {
            let mut start_col = col;
            while start_col > 0
                && self.hyperlink_at(start_col - 1, row).as_deref() == Some(url.as_str())
            {
                start_col -= 1;
            }
            let mut end_col = col;
            while end_col + 1 < cols
                && self.hyperlink_at(end_col + 1, row).as_deref() == Some(url.as_str())
            {
                end_col += 1;
            }
            return Some(DetectedLink {
                url,
                start_col,
                end_col,
                kind: DetectedLinkKind::Osc8,
            });
        }
        let line_idx = (self.scrollbar().offset as usize).saturating_add(row as usize);
        let text = self.line(line_idx);
        detect_auto_link_in_line(&text, col)
    }

    /// Return total row count (scrollback + active screen).
    pub fn line_count(&self) -> usize {
        self.term.total_rows().unwrap_or(self.rows() as usize)
    }

    /// Return plain text of a single row at 0-based screen index (scrollback + active).
    pub fn line(&self, index: usize) -> String {
        let total = self.line_count();
        if index >= total {
            return String::new();
        }
        let Ok(y) = u32::try_from(index) else {
            return String::new();
        };
        let cols = self.cols();
        let mut out = String::new();
        let mut grapheme_stack = ['\0'; 16];
        for x in 0..cols {
            let Ok(grid_ref) = self.term.grid_ref(Point::Screen(PointCoordinate { x, y })) else {
                break;
            };
            let Ok(cell) = grid_ref.cell() else {
                continue;
            };
            if matches!(
                cell.wide().unwrap_or(CellWide::Narrow),
                CellWide::SpacerTail | CellWide::SpacerHead
            ) {
                continue;
            }
            match cell.content_tag().unwrap_or(CellContentTag::Codepoint) {
                CellContentTag::CodepointGrapheme => {
                    match grid_ref.graphemes(&mut grapheme_stack) {
                        Ok(len) if len > 0 => out.extend(grapheme_stack[..len].iter().copied()),
                        Err(ghostty_vt::Error::OutOfSpace { required }) => {
                            let mut heap = vec!['\0'; required];
                            if let Ok(len) = grid_ref.graphemes(&mut heap) {
                                out.extend(heap[..len].iter().copied());
                            }
                        }
                        _ => out.push(' '),
                    }
                }
                CellContentTag::Codepoint => {
                    let cp = cell.codepoint().unwrap_or(0);
                    if cp == 0 {
                        out.push(' ');
                    } else {
                        out.push(char::from_u32(cp).unwrap_or(' '));
                    }
                }
                CellContentTag::BgColorPalette | CellContentTag::BgColorRgb => out.push(' '),
            }
        }
        out.trim_end().to_owned()
    }

    /// Return plain text of the currently visible viewport rows, joined by `\n`.
    pub fn screen_text(&self) -> String {
        let sb = self.scrollbar();
        let rows = self.rows() as usize;
        let start = sb.offset as usize;
        let mut lines = Vec::with_capacity(rows);
        for i in 0..rows {
            lines.push(self.line(start + i));
        }
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// Return plain text of the entire screen buffer including scrollback.
    pub fn full_text(&self) -> String {
        let opts = fmt::FormatterOptions::new()
            .with_format(fmt::Format::Plain)
            .with_trim(true);
        let Ok(mut formatter) = fmt::Formatter::new(&self.term, opts) else {
            return self.screen_text();
        };
        match formatter.format_alloc() {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(_) => self.screen_text(),
        }
    }

    /// Encode a complete CRC-protected binary snapshot of this terminal's state.
    pub fn snapshot(&self) -> Vec<u8> {
        snapshot::encode(&self.term)
            .map(|b| b.to_vec())
            .unwrap_or_default()
    }

    /// Restore terminal state from a binary snapshot previously produced by [`Self::snapshot`].
    ///
    /// Returns `true` on success, or `false` if the snapshot is invalid or corrupted.
    pub fn restore_snapshot(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        let Ok(mut restored) = snapshot::Decoder::from_slice(bytes).decode() else {
            return false;
        };
        let _ = restored.set_scrollback_max_bytes(Some(self.max_scrollback_bytes));
        let _ = restored.set_scrollback_max_lines(Some(self.max_scrollback_lines));
        let _ = restored.set_continuation_max_bytes(65_536);
        restored.set_xtversion(Some(format!("nsh-ghostty {}", env!("CARGO_PKG_VERSION"))));
        restored.set_clipboard_write_policy(if self.clipboard_write_allowed {
            ClipboardWritePolicy::Allow
        } else {
            ClipboardWritePolicy::Deny
        });
        apply_theme_to_terminal(&mut restored, &self.theme);
        let _ =
            restored.set_default_cursor_style(Some(to_vt_cursor_style(self.default_cursor_style)));
        let _ = restored.set_default_cursor_blink(Some(self.default_cursor_blink));

        let hold_capture = Rc::new(RefCell::new(HoldCapture::new(self.theme.clone())));
        install_render_hold_cb(&mut restored, Rc::clone(&hold_capture));

        let Ok(search) = Search::new(&restored) else {
            return false;
        };

        self.cols = restored.cols().unwrap_or(self.cols);
        self.rows = restored.rows().unwrap_or(self.rows);
        self.term = restored;
        self.search = search;
        self.search_query.clear();
        self.search_dirty = false;
        self.hold_capture = hold_capture;
        self.held_frame = None;
        self.last_prompt_row = None;
        self.osc52_scanner.reset();
        self.image_cache.clear();
        self.injected_images.clear();
        self.last_image_gen = 0;
        self.cached_rows_by_id.clear();
        self.last_frame = None;
        self.force_rebuild = true;
        true
    }

    /// Encode a keyboard event into terminal escape bytes using Ghostty's key encoder
    /// (supporting both Kitty Keyboard Protocol and xterm legacy modes).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_key(
        &mut self,
        key: &str,
        code: &str,
        mods: Modifiers,
        pressed: bool,
        repeat: bool,
        text: Option<&str>,
        apple: bool,
    ) -> Vec<u8> {
        if pressed && let Some(bytes) = apple_line_editing_bytes(key, code, mods, apple) {
            return bytes.to_vec();
        }

        self.key_encoder.set_options_from_terminal(&self.term);
        self.key_encoder
            .set_macos_option_as_alt(to_vt_option_as_alt(self.option_as_alt));

        let Ok(ev) = build_ghostty_key_event(key, code, mods, pressed, repeat, text) else {
            return encode_key_legacy(
                key,
                code,
                mods,
                pressed,
                text,
                self.is_application_cursor(),
                apple,
            );
        };

        let mut out = Vec::with_capacity(16);
        if self.key_encoder.encode_to_vec(&ev, &mut out).is_ok() {
            out
        } else {
            Vec::new()
        }
    }

    /// Encode a mouse button press/release or scroll wheel event into terminal mouse bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mouse_button(
        &mut self,
        button: TermMouseButton,
        pressed: bool,
        x_px: f32,
        y_px: f32,
        cell_w: u32,
        cell_h: u32,
        mods: Modifiers,
    ) -> Vec<u8> {
        if !self.is_mouse_tracking() {
            return Vec::new();
        }
        // Wheel events only report press in terminal mouse protocols.
        if !pressed
            && matches!(
                button,
                TermMouseButton::WheelUp | TermMouseButton::WheelDown
            )
        {
            return Vec::new();
        }

        let vt_btn = match button {
            TermMouseButton::Left => mouse::Button::Left,
            TermMouseButton::Middle => mouse::Button::Middle,
            TermMouseButton::Right => mouse::Button::Right,
            TermMouseButton::WheelUp => mouse::Button::Four,
            TermMouseButton::WheelDown => mouse::Button::Five,
        };
        let action = if pressed {
            mouse::Action::Press
        } else {
            mouse::Action::Release
        };

        self.configure_mouse_encoder(cell_w, cell_h, pressed);
        let Ok(mut ev) = mouse::Event::new() else {
            return Vec::new();
        };
        ev.set_action(action)
            .set_button(Some(vt_btn))
            .set_mods(to_ghostty_mods(mods, ""))
            .set_position(mouse::Position {
                x: x_px.max(0.0),
                y: y_px.max(0.0),
            });

        let mut out = Vec::with_capacity(24);
        let _ = self.mouse_encoder.encode_to_vec(&ev, &mut out);
        out
    }

    /// Encode a mouse pointer motion event into terminal mouse bytes (respecting
    /// button-event / any-event tracking and cell deduplication).
    pub fn encode_mouse_motion(
        &mut self,
        button: Option<TermMouseButton>,
        x_px: f32,
        y_px: f32,
        cell_w: u32,
        cell_h: u32,
        mods: Modifiers,
    ) -> Vec<u8> {
        if !self.is_mouse_tracking() {
            return Vec::new();
        }
        let vt_btn = button.map(|b| match b {
            TermMouseButton::Left => mouse::Button::Left,
            TermMouseButton::Middle => mouse::Button::Middle,
            TermMouseButton::Right => mouse::Button::Right,
            TermMouseButton::WheelUp => mouse::Button::Four,
            TermMouseButton::WheelDown => mouse::Button::Five,
        });

        self.configure_mouse_encoder(cell_w, cell_h, vt_btn.is_some());
        let Ok(mut ev) = mouse::Event::new() else {
            return Vec::new();
        };
        ev.set_action(mouse::Action::Motion)
            .set_button(vt_btn)
            .set_mods(to_ghostty_mods(mods, ""))
            .set_position(mouse::Position {
                x: x_px.max(0.0),
                y: y_px.max(0.0),
            });

        let mut out = Vec::with_capacity(24);
        let _ = self.mouse_encoder.encode_to_vec(&ev, &mut out);
        out
    }

    fn configure_mouse_encoder(&mut self, cell_w: u32, cell_h: u32, any_button_pressed: bool) {
        let cw = cell_w.max(1);
        let ch = cell_h.max(1);
        let cols = u32::from(self.cols());
        let rows = u32::from(self.rows());
        self.mouse_encoder
            .set_options_from_terminal(&self.term)
            .set_size(mouse::EncoderSize {
                screen_width: cols.saturating_mul(cw),
                screen_height: rows.saturating_mul(ch),
                cell_width: cw,
                cell_height: ch,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            })
            .set_any_button_pressed(any_button_pressed)
            .set_track_last_cell(true);
    }

    /// Encode a focus gained/lost report (CSI I / CSI O) if mode 1004 is enabled.
    pub fn encode_focus(&self, focused: bool) -> Vec<u8> {
        if !self.is_focus_reporting() {
            return Vec::new();
        }
        let ev = if focused {
            focus::Event::Gained
        } else {
            focus::Event::Lost
        };
        let mut buf = [0u8; 8];
        match ev.encode(&mut buf) {
            Ok(len) => buf[..len].to_vec(),
            Err(_) => Vec::new(),
        }
    }

    /// Sanitize and encode clipboard paste text (wrapping in bracketed paste markers
    /// when DEC mode 2004 is active).
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        if text.is_empty() {
            return Vec::new();
        }
        let bracketed = self.is_bracketed_paste();
        let mut input = text.as_bytes().to_vec();
        let mut out = vec![0u8; input.len().saturating_add(32)];
        match paste::encode(&mut input, bracketed, &mut out) {
            Ok(len) => {
                out.truncate(len);
                out
            }
            Err(ghostty_vt::Error::OutOfSpace { required }) => {
                let mut retry_input = text.as_bytes().to_vec();
                let mut grown = vec![0u8; required];
                match paste::encode(&mut retry_input, bracketed, &mut grown) {
                    Ok(len) => {
                        grown.truncate(len);
                        grown
                    }
                    Err(_) => Vec::new(),
                }
            }
            Err(_) => Vec::new(),
        }
    }

    /// Extract the current immutable [`TerminalFrame`] for rendering.
    ///
    /// - Respects DEC 2026 synchronized output (`render_hold`) to prevent mid-frame tearing.
    /// - Reuses cached [`Arc<FrameRow>`] entries keyed by `RowId` on partial updates so
    ///   untouched rows perform zero cell iteration and preserve pointer identity (`Arc::ptr_eq`).
    /// - Always cleans `RenderState` dirty flags after extraction.
    pub fn frame(&mut self) -> TerminalFrame {
        // 1. Honor DEC 2026 synchronized output hold cleanly.
        if self.is_render_held() {
            if let Some(held) = &self.held_frame {
                return held.clone();
            }
            let captured = self.hold_capture.borrow_mut().captured_frame.take();
            if let Some(mut cap) = captured {
                if let Some(last) = &self.last_frame
                    && last.rows_data == cap.rows_data
                    && last.cursor == cap.cursor
                    && last.fg == cap.fg
                    && last.bg == cap.bg
                {
                    self.held_frame = Some(last.clone());
                    return last.clone();
                }
                self.revision = self.revision.wrapping_add(1);
                cap.revision = self.revision;
                self.held_frame = Some(cap.clone());
                self.last_frame = Some(cap.clone());
                return cap;
            }
            if let Some(last) = &self.last_frame {
                self.held_frame = Some(last.clone());
                return last.clone();
            }
        } else {
            self.held_frame = None;
        }

        // 2. Refresh search results if a query is active and terminal mutated.
        if !self.search_query.is_empty() && self.search_dirty {
            let _ = self.search.run(&self.term);
            self.search_dirty = false;
            self.force_rebuild = true;
        }

        let scrollbar = self.scrollbar();
        let search_highlights = self.collect_search_highlights(scrollbar);

        // 3. Update persistent RenderState from Terminal.
        let Ok(snapshot) = self.render_state.update(&self.term) else {
            return self.last_frame.clone().unwrap_or_else(|| {
                blank_frame(
                    self.cols(),
                    self.rows(),
                    self.revision,
                    &self.theme,
                    scrollbar,
                )
            });
        };

        let dirty = snapshot.dirty().unwrap_or(Dirty::Full);
        let img_gen = snapshot.image_placements_generation().unwrap_or(0);

        // O(1) idle fast path: nothing changed since last frame.
        if dirty == Dirty::Clean
            && !self.force_rebuild
            && img_gen == self.last_image_gen
            && let Some(last) = &self.last_frame
            && last.scrollbar == scrollbar
            && last.search_highlights == search_highlights
        {
            let _ = snapshot.clean();
            return last.clone();
        }

        let cols = snapshot.cols().unwrap_or(self.cols);
        let rows = snapshot.rows().unwrap_or(self.rows);
        let colors = snapshot.colors().ok();
        let default_fg = colors
            .as_ref()
            .map(|c| from_vt_rgb(c.foreground))
            .unwrap_or(self.theme.foreground);
        let default_bg = colors
            .as_ref()
            .map(|c| from_vt_rgb(c.background))
            .unwrap_or(self.theme.background);
        let cursor_color = colors
            .as_ref()
            .and_then(|c| c.cursor.map(from_vt_rgb))
            .unwrap_or(self.theme.cursor);
        let palette: [Rgb; 256] = colors
            .as_ref()
            .map(|c| c.palette.map(from_vt_rgb))
            .unwrap_or(self.theme.palette);

        let vt_cursor = snapshot.cursor().ok();
        let cursor = match vt_cursor {
            Some(c) => match c.viewport {
                Some(vp) => FrameCursor {
                    col: vp.x,
                    row: vp.y,
                    visible: c.visible,
                    in_viewport: true,
                    blinking: c.blinking,
                    style: from_vt_cursor_style(c.visual_style),
                    at_wide_tail: vp.at_wide_tail,
                },
                None => FrameCursor {
                    col: self.term.cursor_x().unwrap_or(0),
                    row: self.term.cursor_y().unwrap_or(0),
                    visible: c.visible,
                    in_viewport: false,
                    blinking: c.blinking,
                    style: from_vt_cursor_style(c.visual_style),
                    at_wide_tail: false,
                },
            },
            None => FrameCursor::default(),
        };

        let can_reuse_clean_rows = dirty == Dirty::Partial
            && !self.force_rebuild
            && self.last_frame.as_ref().is_some_and(|lf| {
                lf.cols == cols && lf.rows == rows && lf.fg == default_fg && lf.bg == default_bg
            });

        let mut rows_data: Vec<Arc<FrameRow>> = Vec::with_capacity(rows as usize);
        let mut next_cache: HashMap<[u64; 2], Arc<FrameRow>> =
            HashMap::with_capacity(rows as usize);
        let mut grapheme_scratch = String::with_capacity(32);

        if let Ok(mut row_iteration) = self.row_iter.update(&snapshot) {
            while let Some(row) = row_iteration.next() {
                let row_id = row.id().map(|id| id.0).unwrap_or([0, 0]);
                let row_dirty = row.dirty().unwrap_or(true);
                let row_sel = row.selection().ok().flatten().map(|s| (s.start_x, s.end_x));

                let reused = if can_reuse_clean_rows && !row_dirty && row_id != [0, 0] {
                    self.cached_rows_by_id
                        .get(&row_id)
                        .filter(|cached| cached.selection == row_sel)
                        .cloned()
                } else {
                    None
                };

                let arc_row = match reused {
                    Some(existing) => existing,
                    None => Arc::new(extract_row(
                        row,
                        &mut self.cell_iter,
                        row_id,
                        row_sel,
                        default_fg,
                        &palette,
                        &mut grapheme_scratch,
                    )),
                };

                if row_id != [0, 0] {
                    next_cache.insert(row_id, Arc::clone(&arc_row));
                }
                rows_data.push(arc_row);
            }
        }

        while rows_data.len() < rows as usize {
            rows_data.push(Arc::new(FrameRow {
                id: [0, 0],
                wrapped: false,
                selection: None,
                semantic_prompt: SemanticPromptKind::None,
                bgs: Vec::new(),
                runs: Vec::new(),
            }));
        }

        // 4. Extract Kitty Graphics image placements & cached RGBA8 textures.
        let mut images: Vec<FrameImagePlacement> = Vec::new();
        let mut image_textures: Vec<FrameImageData> = Vec::new();
        let mut seen_textures: HashSet<(u32, u64)> = HashSet::new();
        let graphics = self.term.kitty_graphics().ok();

        if let Ok(mut img_iteration) = self.image_iter.update(&snapshot) {
            while let Some(Ok(p)) = img_iteration.next() {
                let key = (p.image_id, p.image_generation);
                let tex = if let Some(cached) = self.image_cache.get(&key) {
                    Some(cached.clone())
                } else if let Some(g) = graphics.as_ref()
                    && let Some(img) = g.image(p.image_id)
                {
                    let decoded = (|| {
                        let width = img.width().ok()?;
                        let height = img.height().ok()?;
                        let format = img.format().ok()?;
                        let raw = img.data().ok()?;
                        decode_kitty_image_rgba(
                            p.image_id,
                            p.image_generation,
                            width,
                            height,
                            format,
                            raw,
                        )
                    })();
                    if let Some(d) = decoded {
                        self.image_cache.insert(key, d.clone());
                        Some(d)
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(tex_data) = tex {
                    images.push(FrameImagePlacement {
                        image_id: p.image_id,
                        image_generation: p.image_generation,
                        placement_id: p.placement_id,
                        layer: from_vt_image_layer(p.layer),
                        z: p.z,
                        viewport_col: p.viewport_col,
                        viewport_row: p.viewport_row,
                        grid_cols: p.grid_cols,
                        grid_rows: p.grid_rows,
                        cell_offset_x: p.cell_offset_x,
                        cell_offset_y: p.cell_offset_y,
                        pixel_width: p.pixel_width,
                        pixel_height: p.pixel_height,
                        source_x: p.source_x,
                        source_y: p.source_y,
                        source_width: p.source_width,
                        source_height: p.source_height,
                    });
                    if seen_textures.insert(key) {
                        image_textures.push(tex_data);
                    }
                }
            }
        }

        if self.image_cache.len() > 64 {
            self.image_cache.retain(|k, _| seen_textures.contains(k));
        }

        if !self.injected_images.is_empty() {
            collect_visible_injected_images(
                &self.injected_images,
                scrollbar,
                rows,
                &mut images,
                &mut image_textures,
            );
        }

        images.sort_by_key(|p| (p.layer, p.z, p.image_id, p.placement_id));

        let _ = snapshot.clean();
        self.last_image_gen = img_gen;
        self.force_rebuild = false;
        self.cached_rows_by_id = next_cache;
        self.revision = self.revision.wrapping_add(1);

        let frame = TerminalFrame {
            cols,
            rows,
            revision: self.revision,
            fg: default_fg,
            bg: default_bg,
            cursor_color,
            rows_data,
            cursor,
            scrollbar,
            search_highlights,
            images,
            image_textures,
        };
        self.last_frame = Some(frame.clone());
        frame
    }

    fn collect_search_highlights(&self, scrollbar: ScrollbarInfo) -> Vec<HighlightSpan> {
        if self.search_query.is_empty() {
            return Vec::new();
        }
        let Ok(matches) = self.search.viewport_matches(&self.term) else {
            return Vec::new();
        };
        if matches.is_empty() {
            return Vec::new();
        }
        let selected = self.search.selected_match(&self.term).ok().flatten();
        let cols = self.cols();
        let rows = u32::from(self.rows());
        let vp_top = scrollbar.offset as u32;
        let vp_bottom = vp_top.saturating_add(rows);

        let mut spans = Vec::with_capacity(matches.len());
        for m in matches {
            let active = selected
                .as_ref()
                .is_some_and(|s| m.equals(&self.term, s).unwrap_or(false));
            let ordered = m
                .to_ordered(&self.term, selection::Order::Forward)
                .unwrap_or(m);
            let Ok(Some(start)) = self
                .term
                .point_from_grid_ref(&ordered.start(), PointSpace::Screen)
            else {
                continue;
            };
            let Ok(Some(end)) = self
                .term
                .point_from_grid_ref(&ordered.end(), PointSpace::Screen)
            else {
                continue;
            };

            if end.y < vp_top || start.y >= vp_bottom {
                continue;
            }
            let r_start = start.y.max(vp_top);
            let r_end = end.y.min(vp_bottom.saturating_sub(1));
            for sy in r_start..=r_end {
                let start_col = if sy == start.y { start.x } else { 0 };
                let end_col = if sy == end.y {
                    end.x
                } else {
                    cols.saturating_sub(1)
                };
                spans.push(HighlightSpan {
                    row: (sy - vp_top) as u16,
                    start_col,
                    end_col,
                    active,
                });
            }
        }
        spans
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_style_color(color: StyleColor, palette: &[Rgb; 256]) -> Option<Rgb> {
    match color {
        StyleColor::None => None,
        StyleColor::Palette(idx) => Some(palette[idx.0 as usize]),
        StyleColor::Rgb(rgb) => Some(from_vt_rgb(rgb)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn push_bg_span(bgs: &mut Vec<BgSpan>, col: u16, cols: u16, color: Rgb) {
    if let Some(last) = bgs.last_mut()
        && last.col.saturating_add(last.cols) == col
        && last.color == color
    {
        last.cols = last.cols.saturating_add(cols);
        return;
    }
    bgs.push(BgSpan { col, cols, color });
}

#[cfg(not(target_arch = "wasm32"))]
fn extract_row(
    row: &render::RowIteration<'_>,
    cell_iter: &mut CellIterator,
    id: [u64; 2],
    selection: Option<(u16, u16)>,
    default_fg: Rgb,
    palette: &[Rgb; 256],
    grapheme_scratch: &mut String,
) -> FrameRow {
    let raw_row = row.raw_row().ok();
    let wrapped = raw_row.and_then(|r| r.is_wrapped().ok()).unwrap_or(false);
    let semantic_prompt = raw_row
        .and_then(|r| r.semantic_prompt().ok())
        .map(from_vt_semantic_prompt)
        .unwrap_or(SemanticPromptKind::None);

    let mut bgs: Vec<BgSpan> = Vec::new();
    let mut runs: Vec<FrameRun> = Vec::new();
    let mut raw_col: u16 = 0;

    // Buffer small internal spaces between same-styled text so `"hello world"`
    // emits as a single `FrameRun`, while trailing or wide blank gaps are skipped.
    let mut pending_spaces: u16 = 0;
    let mut pending_start_col: u16 = 0;
    let mut pending_attrs = CellAttrs::default();

    if let Ok(mut cells) = cell_iter.update(row) {
        while let Some(cell) = cells.next() {
            let col = raw_col;
            raw_col = raw_col.saturating_add(1);

            let Ok(raw_cell) = cell.raw_cell() else {
                continue;
            };
            let wide = raw_cell.wide().unwrap_or(CellWide::Narrow);
            if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                continue;
            }
            let cell_cols: u16 = if wide == CellWide::Wide { 2 } else { 1 };
            let content_tag = raw_cell.content_tag().unwrap_or(CellContentTag::Codepoint);

            let mut attrs = CellAttrs::default();
            if cell.has_styling().unwrap_or(false) {
                if let Ok(gs) = cell.style() {
                    attrs.bold = gs.bold;
                    attrs.italic = gs.italic;
                    attrs.faint = gs.faint;
                    attrs.blink = gs.blink;
                    attrs.inverse = gs.inverse;
                    attrs.invisible = gs.invisible;
                    attrs.strikethrough = gs.strikethrough;
                    attrs.overline = gs.overline;
                    attrs.underline = from_vt_underline(gs.underline);
                    attrs.underline_color = resolve_style_color(gs.underline_color, palette);
                }
                attrs.fg = cell.fg_color().ok().flatten().map(from_vt_rgb);
                attrs.bg = cell.bg_color().ok().flatten().map(from_vt_rgb);
            } else if matches!(
                content_tag,
                CellContentTag::BgColorPalette | CellContentTag::BgColorRgb
            ) {
                attrs.bg = cell.bg_color().ok().flatten().map(from_vt_rgb);
            }

            // Emit merged background span (including inverse cells whose background
            // becomes their effective foreground color).
            let eff_bg = if attrs.inverse {
                Some(attrs.fg.unwrap_or(default_fg))
            } else {
                attrs.bg
            };
            if let Some(bg_rgb) = eff_bg {
                push_bg_span(&mut bgs, col, cell_cols, bg_rgb);
            }

            // Extract cell text.
            grapheme_scratch.clear();
            let mut is_blank_space = false;
            let mut cell_is_wide = wide == CellWide::Wide;

            if raw_cell.has_text().unwrap_or(false) {
                match content_tag {
                    CellContentTag::Codepoint => {
                        let cp = raw_cell.codepoint().unwrap_or(0);
                        if cp == 0 || cp == u32::from(' ') {
                            is_blank_space = true;
                        } else if let Some(ch) = char::from_u32(cp) {
                            grapheme_scratch.push(ch);
                        } else {
                            is_blank_space = true;
                        }
                    }
                    CellContentTag::CodepointGrapheme => {
                        if cell.graphemes_utf8(grapheme_scratch).is_err()
                            || grapheme_scratch.is_empty()
                        {
                            is_blank_space = true;
                        } else if grapheme_scratch.chars().count() > 1 {
                            cell_is_wide = true;
                        }
                    }
                    CellContentTag::BgColorPalette | CellContentTag::BgColorRgb => {
                        is_blank_space = true;
                    }
                }
            } else {
                is_blank_space = true;
            }

            let has_decor =
                attrs.underline != UnderlineKind::None || attrs.strikethrough || attrs.overline;

            if is_blank_space && !has_decor {
                // Track small space gaps for merging into an active same-styled run.
                if pending_spaces == 0 {
                    pending_start_col = col;
                    pending_attrs = attrs;
                    pending_spaces = cell_cols;
                } else if pending_attrs == attrs
                    && pending_start_col.saturating_add(pending_spaces) == col
                {
                    pending_spaces = pending_spaces.saturating_add(cell_cols);
                } else {
                    pending_spaces = 0;
                }
                continue;
            }

            if is_blank_space && has_decor {
                grapheme_scratch.push(' ');
            }

            // Decide whether pending spaces bridge the previous run to this cell.
            if pending_spaces > 0 {
                let can_bridge = pending_spaces <= 4
                    && pending_attrs == attrs
                    && !cell_is_wide
                    && runs.last().is_some_and(|last| {
                        last.attrs == attrs
                            && !last.has_wide
                            && last.col.saturating_add(last.cols) == pending_start_col
                            && pending_start_col.saturating_add(pending_spaces) == col
                    });
                if can_bridge && let Some(last) = runs.last_mut() {
                    for _ in 0..pending_spaces {
                        last.text.push(' ');
                    }
                    last.cols = last.cols.saturating_add(pending_spaces);
                }
                pending_spaces = 0;
            }

            let can_merge = runs.last().is_some_and(|last| {
                last.attrs == attrs && last.col.saturating_add(last.cols) == col
            });
            if can_merge && let Some(last) = runs.last_mut() {
                last.text.push_str(grapheme_scratch);
                last.cols = last.cols.saturating_add(cell_cols);
                last.has_wide |= cell_is_wide;
            } else {
                runs.push(FrameRun {
                    col,
                    cols: cell_cols,
                    text: grapheme_scratch.clone(),
                    attrs,
                    has_wide: cell_is_wide,
                });
            }
        }
    }

    FrameRow {
        id,
        wrapped,
        selection,
        semantic_prompt,
        bgs,
        runs,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn blank_frame(
    cols: u16,
    rows: u16,
    revision: u64,
    theme: &TerminalTheme,
    scrollbar: ScrollbarInfo,
) -> TerminalFrame {
    let rows_data = (0..rows)
        .map(|_| {
            Arc::new(FrameRow {
                id: [0, 0],
                wrapped: false,
                selection: None,
                semantic_prompt: SemanticPromptKind::None,
                bgs: Vec::new(),
                runs: Vec::new(),
            })
        })
        .collect();
    TerminalFrame {
        cols,
        rows,
        revision,
        fg: theme.foreground,
        bg: theme.background,
        cursor_color: theme.cursor,
        rows_data,
        cursor: FrameCursor {
            col: 0,
            row: 0,
            visible: true,
            in_viewport: true,
            blinking: false,
            style: GhosttyCursorStyle::Block,
            at_wide_tail: false,
        },
        scrollbar,
        search_highlights: Vec::new(),
        images: Vec::new(),
        image_textures: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust `wasm32` crate implementation (Web JS uses `ghostty-vt.wasm`)
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
use std::collections::BTreeMap;

#[cfg(target_arch = "wasm32")]
use nsh_base::{TerminalColor, TerminalEmulator, TerminalSize, VtEmulator};

/// Pure-Rust `wasm32` engine matching the native [`GhosttyEngine`] API so
/// `nsh --target web` can link the crate (Web JS uses official `ghostty-vt.wasm`).
#[cfg(target_arch = "wasm32")]
pub struct GhosttyEngine {
    emu: VtEmulator,
    cols: u16,
    rows: u16,
    max_scrollback_lines: usize,
    theme: TerminalTheme,
    default_cursor_style: GhosttyCursorStyle,
    default_cursor_blink: bool,
    option_as_alt: OptionAsAltMode,
    clipboard_write_allowed: bool,
    clipboard_read_allowed: bool,
    osc52_scanner: Osc52ReadScanner,
    title: String,
    pwd: String,
    scroll_from_bottom: usize,
    search_query: String,
    search_matches: Vec<(usize, u16, u16)>,
    search_active: Option<usize>,
    selection: Option<((usize, u16), (usize, u16), bool)>,
    prompt_rows: BTreeMap<usize, SemanticPromptKind>,
    output_blocks: Vec<(usize, usize)>,
    open_output_start: Option<usize>,
    last_prompt_row: Option<usize>,
    injected_images: Vec<InjectedImage>,
    next_injected_id: u32,
    next_injected_gen: u64,
    kitty_apc_buf: String,
    kitty_apc_active: bool,
    kitty_chunk_b64: String,
    kitty_chunk_params: String,
    revision: u64,
    last_frame: Option<TerminalFrame>,
}

#[cfg(target_arch = "wasm32")]
impl GhosttyEngine {
    /// Create a new `wasm32` terminal engine.
    pub fn new(cols: u16, rows: u16, max_scrollback_lines: usize, theme: TerminalTheme) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            emu: VtEmulator::new(TerminalSize::new(cols, rows), max_scrollback_lines),
            cols,
            rows,
            max_scrollback_lines,
            theme,
            default_cursor_style: GhosttyCursorStyle::Block,
            default_cursor_blink: false,
            option_as_alt: OptionAsAltMode::False,
            clipboard_write_allowed: true,
            clipboard_read_allowed: false,
            osc52_scanner: Osc52ReadScanner::default(),
            title: String::new(),
            pwd: String::new(),
            scroll_from_bottom: 0,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_active: None,
            selection: None,
            prompt_rows: BTreeMap::new(),
            output_blocks: Vec::new(),
            open_output_start: None,
            last_prompt_row: None,
            injected_images: Vec::new(),
            next_injected_id: 1,
            next_injected_gen: 1,
            kitty_apc_buf: String::new(),
            kitty_apc_active: false,
            kitty_chunk_b64: String::new(),
            kitty_chunk_params: String::new(),
            revision: 0,
            last_frame: None,
        }
    }

    /// Return the currently configured [`TerminalTheme`].
    pub fn theme(&self) -> &TerminalTheme {
        &self.theme
    }

    /// Replace the active [`TerminalTheme`].
    pub fn set_theme(&mut self, theme: TerminalTheme) {
        self.theme = theme;
    }

    /// Parse a custom runtime theme JSON patch and apply it onto the current theme.
    pub fn set_custom_theme_json(&mut self, json: &str) -> Result<(), String> {
        let patched = self.theme.apply_custom_json(json)?;
        self.set_theme(patched);
        Ok(())
    }

    /// Configure the default cursor shape and blink preference.
    pub fn set_default_cursor_style(&mut self, style: GhosttyCursorStyle, blink: bool) {
        self.default_cursor_style = style;
        self.default_cursor_blink = blink;
    }

    /// Configure clipboard write permission.
    pub fn set_clipboard_write_allowed(&mut self, allowed: bool) {
        self.clipboard_write_allowed = allowed;
    }

    /// Configure whether OSC 52 `?` clipboard read queries emit [`GhosttyEvent::ClipboardRead`].
    pub fn set_clipboard_read_allowed(&mut self, allowed: bool) {
        self.clipboard_read_allowed = allowed;
    }

    /// Return whether OSC 52 clipboard read queries are currently permitted.
    pub fn is_clipboard_read_allowed(&self) -> bool {
        self.clipboard_read_allowed
    }

    /// Encode a host clipboard text reply for an OSC 52 `?` read query.
    pub fn encode_clipboard_read_reply(&self, text: &str) -> Vec<u8> {
        encode_osc52_reply(text)
    }

    /// Configure macOS Option-as-Alt mode.
    pub fn set_option_as_alt(&mut self, mode: OptionAsAltMode) {
        self.option_as_alt = mode;
    }

    /// Return active Option-as-Alt mode.
    pub fn option_as_alt(&self) -> OptionAsAltMode {
        self.option_as_alt
    }

    /// Feed raw VT/ANSI output bytes into the terminal and return resulting events.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<GhosttyEvent> {
        let mut out = Vec::new();
        self.osc52_scanner
            .scan(bytes, self.clipboard_read_allowed, &mut out);

        // Scan incoming bytes for OSC 133 prompt markers & basic Kitty Graphics APC sequences
        // while streaming chunks through `VtEmulator` so cursor rows stay exact.
        let prev_total = self.emu.line_count();
        self.feed_with_fallback_extensions(bytes);
        let new_total = self.emu.line_count();
        // Maintain viewport scroll anchoring when scrolled up in history.
        if self.scroll_from_bottom > 0 && new_total > prev_total {
            let max_scroll = new_total.saturating_sub(self.rows as usize);
            self.scroll_from_bottom =
                (self.scroll_from_bottom + (new_total - prev_total)).min(max_scroll);
        }

        for ev in self.emu.take_events() {
            match ev {
                nsh_base::TerminalEmulatorEvent::Title(t) => {
                    self.title = t.clone();
                    out.push(GhosttyEvent::TitleChanged(t));
                }
                nsh_base::TerminalEmulatorEvent::Bell => out.push(GhosttyEvent::Bell),
                nsh_base::TerminalEmulatorEvent::Reply(b) => out.push(GhosttyEvent::PtyWrite(b)),
                _ => {}
            }
        }
        if !self.search_query.is_empty() {
            let q = self.search_query.clone();
            self.recompute_search(&q);
        }
        out
    }

    fn current_abs_cursor_row(&self) -> usize {
        let scrollback = self.emu.line_count().saturating_sub(self.rows as usize);
        scrollback.saturating_add(self.emu.cursor_position().row as usize)
    }

    fn feed_with_fallback_extensions(&mut self, bytes: &[u8]) {
        let mut i = 0usize;
        let mut plain_start = 0usize;
        while i < bytes.len() {
            // Check OSC 133 (`\x1b]133;...(\x07|\x1b\\)`)
            if bytes[i] == 0x1b && i + 5 < bytes.len() && &bytes[i + 1..i + 6] == b"]133;" {
                if plain_start < i {
                    self.emu.feed(&bytes[plain_start..i]);
                }
                let mut end = i + 6;
                let mut term_len = 0usize;
                while end < bytes.len() {
                    if bytes[end] == 0x07 {
                        term_len = 1;
                        break;
                    }
                    if bytes[end] == 0x1b && end + 1 < bytes.len() && bytes[end + 1] == b'\\' {
                        term_len = 2;
                        break;
                    }
                    end += 1;
                }
                if term_len > 0 {
                    let payload = &bytes[i + 6..end];
                    let row = self.current_abs_cursor_row();
                    if let Some(&code) = payload.first() {
                        match code {
                            b'A' => {
                                if let Some(start_r) = self.open_output_start.take() {
                                    let end_r = row.saturating_sub(1).max(start_r);
                                    self.output_blocks.push((start_r, end_r));
                                }
                                let kind = if payload.windows(3).any(|w| w == b"k=s" || w == b"k=c")
                                {
                                    SemanticPromptKind::Continuation
                                } else {
                                    SemanticPromptKind::Prompt
                                };
                                self.prompt_rows.insert(row, kind);
                            }
                            b'C' => {
                                self.open_output_start = Some(row);
                            }
                            b'D' => {
                                if let Some(start_r) = self.open_output_start.take() {
                                    let end_r = row.saturating_sub(1).max(start_r);
                                    self.output_blocks.push((start_r, end_r));
                                }
                            }
                            _ => {}
                        }
                    }
                    i = end + term_len;
                    plain_start = i;
                    continue;
                }
            }

            // Check Kitty Graphics APC (`\x1b_G...;\x1b\\`)
            if !self.kitty_apc_active
                && bytes[i] == 0x1b
                && i + 2 < bytes.len()
                && bytes[i + 1] == b'_'
                && bytes[i + 2] == b'G'
            {
                if plain_start < i {
                    self.emu.feed(&bytes[plain_start..i]);
                }
                self.kitty_apc_active = true;
                self.kitty_apc_buf.clear();
                i += 3;
                plain_start = i;
                continue;
            }

            if self.kitty_apc_active {
                if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                    let apc = std::mem::take(&mut self.kitty_apc_buf);
                    self.kitty_apc_active = false;
                    self.handle_fallback_kitty_apc(&apc);
                    i += 2;
                    plain_start = i;
                    continue;
                }
                if self.kitty_apc_buf.len() < 4 * 1024 * 1024 {
                    self.kitty_apc_buf.push(bytes[i] as char);
                }
                i += 1;
                plain_start = i;
                continue;
            }

            i += 1;
        }
        if plain_start < bytes.len() && !self.kitty_apc_active {
            self.emu.feed(&bytes[plain_start..]);
        }
    }

    fn handle_fallback_kitty_apc(&mut self, apc: &str) {
        let (params_str, payload) = apc.split_once(';').unwrap_or((apc, ""));
        let mut action = None;
        let mut more = false;
        for part in params_str.split(',') {
            if let Some((k, v)) = part.split_once('=') {
                if k == "a" {
                    action = Some(v);
                } else if k == "m" {
                    more = v == "1";
                }
            }
        }
        if action == Some("d") {
            self.injected_images.clear();
            self.kitty_chunk_b64.clear();
            self.kitty_chunk_params.clear();
            return;
        }
        if self.kitty_chunk_params.is_empty() {
            self.kitty_chunk_params = params_str.to_owned();
        }
        self.kitty_chunk_b64.push_str(payload);
        if more {
            return;
        }
        let full_params = std::mem::take(&mut self.kitty_chunk_params);
        let full_b64 = std::mem::take(&mut self.kitty_chunk_b64);

        let mut format = 32u32;
        let mut width = 0u32;
        let mut height = 0u32;
        let mut cols = 0u16;
        let mut rows = 0u16;
        let mut z = 0i32;
        let mut act = "t";
        for part in full_params.split(',') {
            if let Some((k, v)) = part.split_once('=') {
                match k {
                    "a" => act = v,
                    "f" => format = v.parse().unwrap_or(32),
                    "s" => width = v.parse().unwrap_or(0),
                    "v" => height = v.parse().unwrap_or(0),
                    "c" => cols = v.parse().unwrap_or(0),
                    "r" => rows = v.parse().unwrap_or(0),
                    "z" => z = v.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
        if act != "T" && act != "t" {
            return;
        }
        let Some(raw) = base64_decode(&full_b64) else {
            return;
        };
        if width == 0 || height == 0 {
            return;
        }
        let rgba = match format {
            32 => raw,
            24 => {
                let mut out = Vec::with_capacity((raw.len() / 3) * 4);
                let (chunks, _) = raw.as_chunks::<3>();
                for &[r, g, b] in chunks {
                    out.extend_from_slice(&[r, g, b, 255]);
                }
                out
            }
            _ => return,
        };
        let pos = self.emu.cursor_position();
        let layer = if z < i32::MIN / 2 {
            ImageLayerKind::BelowBackground
        } else if z < 0 {
            ImageLayerKind::BelowText
        } else {
            ImageLayerKind::AboveText
        };
        let g_cols = if cols > 0 {
            cols
        } else {
            (width.div_ceil(8)).clamp(1, u32::from(self.cols)) as u16
        };
        let g_rows = if rows > 0 {
            rows
        } else {
            (height.div_ceil(16)).clamp(1, u32::from(self.rows)) as u16
        };
        self.inject_inline_image_rgba_layered(
            pos.col, pos.row, g_cols, g_rows, width, height, rgba, layer, z,
        );
    }

    /// Resize the terminal grid.
    pub fn resize(&mut self, cols: u16, rows: u16, _cell_width_px: u32, _cell_height_px: u32) {
        self.cols = cols.max(1);
        self.rows = rows.max(1);
        self.emu.resize(TerminalSize::new(self.cols, self.rows));
        self.last_prompt_row = None;
        let max_scroll = self.emu.line_count().saturating_sub(self.rows as usize);
        self.scroll_from_bottom = self.scroll_from_bottom.min(max_scroll);
    }

    /// Reset the terminal.
    pub fn reset(&mut self) {
        self.emu = VtEmulator::new(
            TerminalSize::new(self.cols, self.rows),
            self.max_scrollback_lines,
        );
        self.scroll_from_bottom = 0;
        self.selection = None;
        self.title.clear();
        self.pwd.clear();
        self.prompt_rows.clear();
        self.output_blocks.clear();
        self.open_output_start = None;
        self.last_prompt_row = None;
        self.osc52_scanner.reset();
        self.injected_images.clear();
        self.kitty_apc_buf.clear();
        self.kitty_apc_active = false;
        self.kitty_chunk_b64.clear();
        self.kitty_chunk_params.clear();
    }

    /// Clear scrollback history.
    pub fn clear_scrollback(&mut self) {
        self.scroll_from_bottom = 0;
        self.last_prompt_row = None;
    }

    /// Current terminal width in columns.
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// Current terminal height in rows.
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// Current terminal window title.
    pub fn title(&self) -> String {
        self.title.clone()
    }

    /// Current working directory.
    pub fn pwd(&self) -> String {
        self.pwd.clone()
    }

    /// Whether alternate screen is active (always `false` on `wasm32`).
    pub fn is_alternate_screen(&self) -> bool {
        false
    }

    /// Whether mouse tracking is active.
    pub fn is_mouse_tracking(&self) -> bool {
        false
    }

    /// Whether alt-scroll mode is active.
    pub fn is_alt_scroll(&self) -> bool {
        false
    }

    /// Whether focus reporting mode is active.
    pub fn is_focus_reporting(&self) -> bool {
        false
    }

    /// Whether bracketed paste mode is active.
    pub fn is_bracketed_paste(&self) -> bool {
        self.emu.modes().bracketed_paste
    }

    /// Whether Kitty report-all-keys mode is active.
    pub fn is_kitty_report_all_keys(&self) -> bool {
        false
    }

    /// Whether DECCKM application cursor mode is active.
    pub fn is_application_cursor(&self) -> bool {
        self.emu.modes().application_cursor
    }

    /// Whether DEC 2026 render hold is active.
    pub fn is_render_held(&self) -> bool {
        false
    }

    /// Current scrollbar geometry.
    pub fn scrollbar(&self) -> ScrollbarInfo {
        let total = self.emu.line_count().max(self.rows as usize);
        let len = self.rows as usize;
        let max_offset = total.saturating_sub(len);
        let clamped_from_bottom = self.scroll_from_bottom.min(max_offset);
        let offset = max_offset.saturating_sub(clamped_from_bottom);
        ScrollbarInfo {
            total: total as u64,
            offset: offset as u64,
            len: len as u64,
        }
    }

    /// Scroll by `delta` rows (negative up, positive down).
    pub fn scroll_lines(&mut self, delta: i32) {
        self.last_prompt_row = None;
        let max_scroll = self.emu.line_count().saturating_sub(self.rows as usize);
        if delta < 0 {
            self.scroll_from_bottom = self
                .scroll_from_bottom
                .saturating_add(delta.unsigned_abs() as usize)
                .min(max_scroll);
        } else {
            self.scroll_from_bottom = self.scroll_from_bottom.saturating_sub(delta as usize);
        }
    }

    /// Scroll to the top of scrollback.
    pub fn scroll_to_top(&mut self) {
        self.last_prompt_row = None;
        self.scroll_from_bottom = self.emu.line_count().saturating_sub(self.rows as usize);
    }

    /// Scroll to the bottom (live active area).
    pub fn scroll_to_bottom(&mut self) {
        self.last_prompt_row = None;
        self.scroll_from_bottom = 0;
    }

    /// Scroll to an absolute 0-based row offset.
    pub fn scroll_to_row(&mut self, row: usize) {
        self.last_prompt_row = None;
        let max_offset = self.emu.line_count().saturating_sub(self.rows as usize);
        let clamped = row.min(max_offset);
        self.scroll_from_bottom = max_offset.saturating_sub(clamped);
    }

    /// Scroll upward to the previous OSC 133 shell prompt row.
    pub fn jump_to_prev_prompt(&mut self) -> bool {
        let prompts: Vec<usize> = self
            .prompt_rows
            .iter()
            .filter_map(|(&r, &k)| (k == SemanticPromptKind::Prompt).then_some(r))
            .collect();
        let sb = self.scrollbar();
        let Some(target) = resolve_prompt_jump(&prompts, sb, self.last_prompt_row, true) else {
            return false;
        };
        let max_offset = self.emu.line_count().saturating_sub(self.rows as usize);
        let clamped = target.min(max_offset);
        self.scroll_from_bottom = max_offset.saturating_sub(clamped);
        self.last_prompt_row = Some(target);
        true
    }

    /// Scroll downward to the next OSC 133 shell prompt row.
    pub fn jump_to_next_prompt(&mut self) -> bool {
        let prompts: Vec<usize> = self
            .prompt_rows
            .iter()
            .filter_map(|(&r, &k)| (k == SemanticPromptKind::Prompt).then_some(r))
            .collect();
        let sb = self.scrollbar();
        let Some(target) = resolve_prompt_jump(&prompts, sb, self.last_prompt_row, false) else {
            return false;
        };
        let max_offset = self.emu.line_count().saturating_sub(self.rows as usize);
        let clamped = target.min(max_offset);
        self.scroll_from_bottom = max_offset.saturating_sub(clamped);
        self.last_prompt_row = Some(target);
        true
    }

    /// Select and return the OSC 133 command output block containing viewport `(col, row)`.
    pub fn select_command_output(&mut self, _col: u16, row: u16) -> String {
        let abs_row = (self.scrollbar().offset as usize).saturating_add(row as usize);
        let range = self
            .output_blocks
            .iter()
            .copied()
            .find(|&(s, e)| abs_row >= s && abs_row <= e)
            .or_else(|| {
                self.open_output_start.and_then(|s| {
                    let end = self.emu.line_count().saturating_sub(1);
                    (abs_row >= s && abs_row <= end).then_some((s, end))
                })
            });
        let Some((sr, er)) = range else {
            return String::new();
        };
        self.selection = Some(((sr, 0), (er, self.cols.saturating_sub(1)), false));
        (sr..=er)
            .map(|r| self.line(r))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Return the number of active inline Kitty Graphics image placements.
    pub fn kitty_image_count(&self) -> usize {
        self.injected_images.len()
    }

    /// Inject a raw RGBA8 inline image at viewport `(col, row)` spanning `cols` × `rows` cells.
    #[allow(clippy::too_many_arguments)]
    pub fn inject_inline_image_rgba(
        &mut self,
        col: u16,
        row: u16,
        cols: u16,
        rows: u16,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> u32 {
        self.inject_inline_image_rgba_layered(
            col,
            row,
            cols,
            rows,
            width,
            height,
            rgba,
            ImageLayerKind::AboveText,
            0,
        )
    }

    /// Inject a raw RGBA8 inline image with an explicit Kitty Z-layer and z-index.
    #[allow(clippy::too_many_arguments)]
    pub fn inject_inline_image_rgba_layered(
        &mut self,
        col: u16,
        row: u16,
        cols: u16,
        rows: u16,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        layer: ImageLayerKind,
        z: i32,
    ) -> u32 {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4));
        if width == 0 || height == 0 || expected != Some(rgba.len()) {
            return 0;
        }
        let id = self.next_injected_id;
        self.next_injected_id = self.next_injected_id.wrapping_add(1).max(1);
        let generation = self.next_injected_gen;
        self.next_injected_gen = self.next_injected_gen.wrapping_add(1).max(1);
        let screen_row = (self.scrollbar().offset as usize).saturating_add(row as usize);
        let placement = FrameImagePlacement {
            image_id: id,
            image_generation: generation,
            placement_id: id,
            layer,
            z,
            viewport_col: i32::from(col),
            viewport_row: i32::from(row),
            grid_cols: u32::from(cols.max(1)),
            grid_rows: u32::from(rows.max(1)),
            cell_offset_x: 0,
            cell_offset_y: 0,
            pixel_width: 0,
            pixel_height: 0,
            source_x: 0,
            source_y: 0,
            source_width: width,
            source_height: height,
        };
        let texture = FrameImageData {
            id,
            generation,
            width,
            height,
            rgba: Arc::from(rgba),
        };
        self.injected_images.push(InjectedImage {
            placement,
            texture,
            screen_row,
        });
        id
    }

    /// Clear all injected inline images.
    pub fn clear_injected_images(&mut self) {
        self.injected_images.clear();
    }

    fn recompute_search(&mut self, query: &str) {
        self.search_matches.clear();
        let needle = query.to_ascii_lowercase();
        if needle.is_empty() {
            self.search_active = None;
            return;
        }
        let total = self.emu.line_count();
        for row in (0..total).rev() {
            let line = self.emu.line(row).text();
            let lower = line.to_ascii_lowercase();
            let mut offset = 0usize;
            while let Some(pos) = lower[offset..].find(&needle) {
                let abs = offset + pos;
                let start_col = line[..abs]
                    .chars()
                    .map(|c| c.width().unwrap_or(1))
                    .sum::<usize>() as u16;
                let width = line[abs..abs + needle.len()]
                    .chars()
                    .map(|c| c.width().unwrap_or(1))
                    .sum::<usize>()
                    .max(1) as u16;
                self.search_matches
                    .push((row, start_col, start_col.saturating_add(width - 1)));
                offset = abs + needle.len().max(1);
            }
        }
        self.search_active = (!self.search_matches.is_empty()).then_some(0);
    }

    /// Search for `query`.
    pub fn search(&mut self, query: &str) -> (usize, Option<usize>) {
        if query.is_empty() {
            self.clear_search();
            return (0, None);
        }
        self.search_query = query.to_owned();
        self.recompute_search(query);
        (self.search_matches.len(), self.search_active)
    }

    /// Select next search match.
    pub fn find_next(&mut self) -> Option<usize> {
        if self.search_matches.is_empty() {
            return None;
        }
        let next = self
            .search_active
            .map(|i| (i + 1) % self.search_matches.len())
            .unwrap_or(0);
        self.search_active = Some(next);
        Some(next)
    }

    /// Select previous search match.
    pub fn find_prev(&mut self) -> Option<usize> {
        if self.search_matches.is_empty() {
            return None;
        }
        let prev = self
            .search_active
            .map(|i| (i + self.search_matches.len() - 1) % self.search_matches.len())
            .unwrap_or(0);
        self.search_active = Some(prev);
        Some(prev)
    }

    /// Clear search state.
    pub fn clear_search(&mut self) {
        self.search_query.clear();
        self.search_matches.clear();
        self.search_active = None;
    }

    /// Select a viewport range.
    pub fn select_range(
        &mut self,
        start_col: u16,
        start_row: u16,
        end_col: u16,
        end_row: u16,
        rectangle: bool,
    ) {
        let base = self.scrollbar().offset as usize;
        self.selection = Some((
            (base + start_row as usize, start_col),
            (base + end_row as usize, end_col),
            rectangle,
        ));
    }

    /// Select the word at viewport `(col, row)`.
    pub fn select_word(&mut self, col: u16, row: u16) {
        let base = self.scrollbar().offset as usize;
        let line_idx = base + row as usize;
        let text = self.emu.line(line_idx).text();
        let chars: Vec<char> = text.chars().collect();
        let idx = (col as usize).min(chars.len().saturating_sub(1));
        if chars.is_empty() {
            return;
        }
        let mut s = idx;
        while s > 0 && !chars[s - 1].is_whitespace() {
            s -= 1;
        }
        let mut e = idx;
        while e + 1 < chars.len() && !chars[e + 1].is_whitespace() {
            e += 1;
        }
        self.selection = Some(((line_idx, s as u16), (line_idx, e as u16), false));
    }

    /// Select the full viewport line `row`.
    pub fn select_line(&mut self, row: u16) {
        let base = self.scrollbar().offset as usize;
        let line_idx = base + row as usize;
        self.selection = Some((
            (line_idx, 0),
            (line_idx, self.cols.saturating_sub(1)),
            false,
        ));
    }

    /// Select all lines.
    pub fn select_all(&mut self) {
        let last = self.emu.line_count().saturating_sub(1);
        self.selection = Some(((0, 0), (last, self.cols.saturating_sub(1)), false));
    }

    /// Clear selection.
    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Extract selected text.
    pub fn selection_text(&self) -> Option<String> {
        let ((r1, c1), (r2, c2), rect) = self.selection?;
        let ((sr, sc), (er, ec)) = if (r1, c1) <= (r2, c2) {
            ((r1, c1), (r2, c2))
        } else {
            ((r2, c2), (r1, c1))
        };
        let mut out = Vec::new();
        for r in sr..=er {
            let line = self.emu.line(r).text();
            let chars: Vec<char> = line.chars().collect();
            let lo = if rect || r == sr { sc.min(ec) } else { 0 } as usize;
            let hi = if rect || r == er {
                sc.max(ec) as usize + 1
            } else {
                chars.len()
            };
            let slice: String = chars
                .get(lo.min(chars.len())..hi.min(chars.len()))
                .unwrap_or(&[])
                .iter()
                .collect();
            out.push(slice.trim_end().to_owned());
        }
        Some(out.join("\n"))
    }

    /// Hyperlink lookup (OSC 8 unsupported on `wasm32`; use [`Self::detect_link_at`]).
    pub fn hyperlink_at(&self, _col: u16, _row: u16) -> Option<String> {
        None
    }

    /// Detect a clickable URL or file path at viewport cell `(col, row)`.
    pub fn detect_link_at(&self, col: u16, row: u16) -> Option<DetectedLink> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        let line_idx = (self.scrollbar().offset as usize).saturating_add(row as usize);
        let text = self.line(line_idx);
        detect_auto_link_in_line(&text, col)
    }

    /// Total line count.
    pub fn line_count(&self) -> usize {
        self.emu.line_count()
    }

    /// Plain text of line at `index`.
    pub fn line(&self, index: usize) -> String {
        self.emu.line(index).text().trim_end().to_owned()
    }

    /// Visible viewport text.
    pub fn screen_text(&self) -> String {
        let sb = self.scrollbar();
        let start = sb.offset as usize;
        let mut lines: Vec<String> = (0..self.rows as usize)
            .map(|i| self.line(start + i))
            .collect();
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    /// Full scrollback + screen text.
    pub fn full_text(&self) -> String {
        (0..self.emu.line_count())
            .map(|i| self.line(i))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Snapshot as plain text bytes on wasm32.
    pub fn snapshot(&self) -> Vec<u8> {
        self.full_text().into_bytes()
    }

    /// Restore snapshot bytes on wasm32.
    pub fn restore_snapshot(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        self.reset();
        let text = String::from_utf8_lossy(bytes).replace('\n', "\r\n");
        self.emu.feed(text.as_bytes());
        true
    }

    /// Encode key using xterm legacy encoder on wasm32.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_key(
        &mut self,
        key: &str,
        code: &str,
        mods: Modifiers,
        pressed: bool,
        _repeat: bool,
        text: Option<&str>,
        apple: bool,
    ) -> Vec<u8> {
        encode_key_legacy(
            key,
            code,
            mods,
            pressed,
            text,
            self.is_application_cursor(),
            apple,
        )
    }

    /// Encode mouse button (no-op on `wasm32`).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mouse_button(
        &mut self,
        _button: TermMouseButton,
        _pressed: bool,
        _x_px: f32,
        _y_px: f32,
        _cell_w: u32,
        _cell_h: u32,
        _mods: Modifiers,
    ) -> Vec<u8> {
        Vec::new()
    }

    /// Encode mouse motion (no-op on `wasm32`).
    pub fn encode_mouse_motion(
        &mut self,
        _button: Option<TermMouseButton>,
        _x_px: f32,
        _y_px: f32,
        _cell_w: u32,
        _cell_h: u32,
        _mods: Modifiers,
    ) -> Vec<u8> {
        Vec::new()
    }

    /// Encode focus event (no-op on `wasm32`).
    pub fn encode_focus(&self, _focused: bool) -> Vec<u8> {
        Vec::new()
    }

    /// Encode paste text with optional bracketed paste markers.
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        let cleaned = text.replace("\x1b[201~", "");
        if self.is_bracketed_paste() {
            format!("\x1b[200~{cleaned}\x1b[201~").into_bytes()
        } else {
            cleaned.replace('\n', "\r").into_bytes()
        }
    }

    /// Build render frame on `wasm32`.
    pub fn frame(&mut self) -> TerminalFrame {
        let sb = self.scrollbar();
        let start = sb.offset as usize;
        let mut rows_data = Vec::with_capacity(self.rows as usize);

        for r in 0..self.rows as usize {
            let line_idx = start + r;
            let tline = self.emu.line(line_idx);
            let mut col: u16 = 0;
            let mut bgs = Vec::new();
            let mut runs = Vec::new();
            for run in tline.runs {
                let width = run
                    .text
                    .chars()
                    .map(|c| c.width().unwrap_or(1))
                    .sum::<usize>() as u16;
                let has_wide = run.text.chars().any(|c| c.width().unwrap_or(1) > 1);
                let fg = run.style.fg.map(|c| match c {
                    TerminalColor::Indexed(i) => self.theme.palette[i as usize],
                    TerminalColor::Rgb(r, g, b) => Rgb(r, g, b),
                });
                let bg = run.style.bg.map(|c| match c {
                    TerminalColor::Indexed(i) => self.theme.palette[i as usize],
                    TerminalColor::Rgb(r, g, b) => Rgb(r, g, b),
                });
                let attrs = CellAttrs {
                    fg,
                    bg,
                    underline_color: None,
                    bold: run.style.bold,
                    italic: run.style.italic,
                    faint: run.style.dim,
                    blink: false,
                    inverse: run.style.inverse,
                    invisible: run.style.hidden,
                    strikethrough: run.style.strikethrough,
                    overline: false,
                    underline: if run.style.underline {
                        UnderlineKind::Single
                    } else {
                        UnderlineKind::None
                    },
                };
                if let Some(bg_c) = if attrs.inverse {
                    Some(attrs.fg.unwrap_or(self.theme.foreground))
                } else {
                    attrs.bg
                } {
                    bgs.push(BgSpan {
                        col,
                        cols: width,
                        color: bg_c,
                    });
                }
                runs.push(FrameRun {
                    col,
                    cols: width,
                    text: run.text,
                    attrs,
                    has_wide,
                });
                col = col.saturating_add(width);
            }
            let row_sel = self.selection.and_then(|((r1, c1), (r2, c2), rect)| {
                let ((sr, sc), (er, ec)) = if (r1, c1) <= (r2, c2) {
                    ((r1, c1), (r2, c2))
                } else {
                    ((r2, c2), (r1, c1))
                };
                if line_idx < sr || line_idx > er {
                    return None;
                }
                if rect {
                    Some((sc.min(ec), sc.max(ec)))
                } else if sr == er {
                    Some((sc, ec))
                } else if line_idx == sr {
                    Some((sc, self.cols.saturating_sub(1)))
                } else if line_idx == er {
                    Some((0, ec))
                } else {
                    Some((0, self.cols.saturating_sub(1)))
                }
            });
            let semantic_prompt = self
                .prompt_rows
                .get(&line_idx)
                .copied()
                .unwrap_or(SemanticPromptKind::None);
            rows_data.push(Arc::new(FrameRow {
                id: [line_idx as u64 + 1, 0],
                wrapped: false,
                selection: row_sel,
                semantic_prompt,
                bgs,
                runs,
            }));
        }

        let cur = self.emu.cursor();
        let pos = self.emu.cursor_position();
        let cursor = FrameCursor {
            col: pos.col,
            row: pos.row,
            visible: cur.is_some(),
            in_viewport: sb.at_bottom(),
            blinking: self.default_cursor_blink,
            style: self.default_cursor_style,
            at_wide_tail: false,
        };

        let search_highlights = self
            .search_matches
            .iter()
            .enumerate()
            .filter_map(|(idx, &(line_idx, s_col, e_col))| {
                if line_idx >= start && line_idx < start + self.rows as usize {
                    Some(HighlightSpan {
                        row: (line_idx - start) as u16,
                        start_col: s_col,
                        end_col: e_col,
                        active: self.search_active == Some(idx),
                    })
                } else {
                    None
                }
            })
            .collect();

        let mut images = Vec::new();
        let mut image_textures = Vec::new();
        if !self.injected_images.is_empty() {
            collect_visible_injected_images(
                &self.injected_images,
                sb,
                self.rows,
                &mut images,
                &mut image_textures,
            );
            images.sort_by_key(|p| (p.layer, p.z, p.image_id, p.placement_id));
        }

        self.revision = self.revision.wrapping_add(1);
        let frame = TerminalFrame {
            cols: self.cols,
            rows: self.rows,
            revision: self.revision,
            fg: self.theme.foreground,
            bg: self.theme.background,
            cursor_color: self.theme.cursor,
            rows_data,
            cursor,
            scrollbar: sb,
            search_highlights,
            images,
            image_textures,
        };
        self.last_frame = Some(frame.clone());
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::TerminalThemeName;

    fn test_engine(cols: u16, rows: u16) -> GhosttyEngine {
        GhosttyEngine::new(
            cols,
            rows,
            1000,
            TerminalTheme::from_name(TerminalThemeName::GhosttyDark, true),
        )
    }

    #[test]
    fn partial_dirty_reuses_untouched_arc_rows() {
        let mut engine = test_engine(40, 10);
        engine.feed(b"line 0\r\nline 1\r\nline 2\r\nline 3");
        let f1 = engine.frame();

        // Modify only row 3.
        engine.feed(b" updated");
        let f2 = engine.frame();

        assert!(Arc::ptr_eq(&f1.rows_data[0], &f2.rows_data[0]));
        assert!(Arc::ptr_eq(&f1.rows_data[1], &f2.rows_data[1]));
        assert!(!Arc::ptr_eq(&f1.rows_data[3], &f2.rows_data[3]));
    }

    #[test]
    fn dec_2026_render_hold_prevents_tearing() {
        let mut engine = test_engine(40, 5);
        engine.feed(b"stable");
        let f1 = engine.frame();
        assert_eq!(f1.rows_data[0].runs[0].text, "stable");

        let events = engine.feed(b"\x1b[?2026h\r\npartial_update");
        assert!(events.contains(&GhosttyEvent::RenderHold(true)));
        assert!(engine.is_render_held());

        // While held, frame stays frozen at `f1`.
        let f_held = engine.frame();
        assert_eq!(f_held.revision, f1.revision);
        assert!(f_held.rows_data[1].runs.is_empty());

        let events_end = engine.feed(b" complete\x1b[?2026l");
        assert!(events_end.contains(&GhosttyEvent::RenderHold(false)));
        let f_final = engine.frame();
        assert_eq!(f_final.rows_data[1].runs[0].text, "partial_update complete");
    }

    #[test]
    fn scroll_anchoring_search_selection_hyperlink_and_snapshot() {
        let mut engine = test_engine(40, 5);
        for i in 0..30 {
            engine.feed(format!("row {i:02} needle\r\n").as_bytes());
        }
        assert!(engine.scrollbar().at_bottom());

        // Scroll up into history and verify viewport stays anchored when new lines arrive.
        engine.scroll_lines(-10);
        let sb_before = engine.scrollbar();
        assert!(!sb_before.at_bottom());
        let first_visible_before = engine.line(sb_before.offset as usize);

        engine.feed(b"new live line 1\r\nnew live line 2\r\n");
        let sb_after = engine.scrollbar();
        assert!(!sb_after.at_bottom());
        assert_eq!(engine.line(sb_after.offset as usize), first_visible_before);

        engine.scroll_to_bottom();
        assert!(engine.scrollbar().at_bottom());

        // Search
        let (total, active) = engine.search("needle");
        assert!(total >= 30);
        assert_eq!(active, Some(0));
        assert!(engine.find_next().is_some());
        assert!(engine.find_prev().is_some());
        engine.clear_search();

        // Selection & OSC 8 hyperlink
        engine.reset();
        engine.feed(b"hello \x1b]8;;https://ghostty.org\x1b\\Ghostty\x1b]8;;\x1b\\ world");
        assert_eq!(
            engine.hyperlink_at(7, 0).as_deref(),
            Some("https://ghostty.org")
        );
        engine.select_word(7, 0);
        assert_eq!(engine.selection_text().as_deref(), Some("Ghostty"));

        // Snapshot roundtrip
        let snap = engine.snapshot();
        assert!(!snap.is_empty());
        let mut restored = test_engine(40, 5);
        assert!(restored.restore_snapshot(&snap));
        assert!(restored.screen_text().contains("Ghostty"));
    }

    #[test]
    fn wide_cjk_alignment_has_no_column_drift() {
        let mut engine = test_engine(40, 5);
        engine.feed("\u{4e2d}\u{6587}X\r\n\x1b[42m\u{4e2d}\x1b[44m\u{6587}\x1b[0mY".as_bytes());
        let frame = engine.frame();

        let row0 = &frame.rows_data[0];
        assert_eq!(row0.runs.len(), 1);
        assert_eq!(row0.runs[0].col, 0);
        assert_eq!(row0.runs[0].cols, 5);
        assert_eq!(row0.runs[0].text, "\u{4e2d}\u{6587}X");
        assert!(row0.runs[0].has_wide);

        let row1 = &frame.rows_data[1];
        assert_eq!(row1.runs.len(), 3);
        assert_eq!((row1.runs[0].col, row1.runs[0].cols), (0, 2));
        assert_eq!((row1.runs[1].col, row1.runs[1].cols), (2, 2));
        assert_eq!((row1.runs[2].col, row1.runs[2].cols), (4, 1));
        assert_eq!(row1.runs[2].text, "Y");
        assert_eq!(row1.bgs.len(), 2);
        assert_eq!((row1.bgs[0].col, row1.bgs[0].cols), (0, 2));
        assert_eq!((row1.bgs[1].col, row1.bgs[1].cols), (2, 2));
    }

    #[test]
    fn osc133_semantic_prompts_jump_and_select_output() {
        let mut engine = test_engine(60, 6);
        engine.feed(
            b"\x1b]133;A\x07$ cmd1\x1b]133;B\x07\r\n\x1b]133;C\x07out1-a\r\nout1-b\r\nout1-c\r\nout1-d\r\n\x1b]133;D;0\x07\
              \x1b]133;A\x07$ cmd2\x1b]133;B\x07\r\n\x1b]133;C\x07out2-a\r\nout2-b\r\nout2-c\r\nout2-d\r\n\x1b]133;D;0\x07\
              \x1b]133;A\x07$ cmd3\x1b]133;B\x07",
        );

        let f_bottom = engine.frame();
        assert!(
            f_bottom
                .rows_data
                .iter()
                .any(|r| r.semantic_prompt == SemanticPromptKind::Prompt)
        );

        assert!(engine.jump_to_prev_prompt());
        let off1 = engine.scrollbar().offset;
        assert!(engine.line(off1 as usize).contains("$ cmd2"));

        assert!(engine.jump_to_prev_prompt());
        let off0 = engine.scrollbar().offset;
        assert_eq!(off0, 0);
        assert!(engine.line(0).contains("$ cmd1"));
        assert!(!engine.jump_to_prev_prompt());

        assert!(engine.jump_to_next_prompt());
        assert_eq!(engine.scrollbar().offset, off1);

        // Select command output for cmd2 (row 1 relative to viewport anchored at cmd2).
        let out = engine.select_command_output(0, 1);
        assert!(out.contains("out2-a"));
        assert!(out.contains("out2-d"));
    }

    #[test]
    fn auto_link_detection_covers_osc8_urls_and_file_paths() {
        let mut engine = test_engine(100, 6);
        engine.feed(
            b"visit (https://github.com/richerfu/nsh-ghostty). see native/src/engine.rs:42:5!\r\n\
              \x1b]8;;https://ghostty.org\x1b\\Ghostty\x1b]8;;\x1b\\ \xe4\xb8\xad\xe6\x96\x87 https://example.org/a_(b)\r\n",
        );

        let url = engine.detect_link_at(12, 0).expect("https url");
        assert_eq!(url.kind, DetectedLinkKind::Url);
        assert_eq!(url.url, "https://github.com/richerfu/nsh-ghostty");

        let fp = engine.detect_link_at(60, 0).expect("file path");
        assert_eq!(fp.kind, DetectedLinkKind::FilePath);
        assert_eq!(fp.url, "native/src/engine.rs:42:5");

        let osc8 = engine.detect_link_at(2, 1).expect("osc8 link");
        assert_eq!(osc8.kind, DetectedLinkKind::Osc8);
        assert_eq!(osc8.url, "https://ghostty.org");
        assert_eq!((osc8.start_col, osc8.end_col), (0, 6));

        // Wide CJK before URL: "Ghostty" (0..7) + " " (7) + "中文" (8..12) + " " (12) + URL (13..)
        let balanced = engine.detect_link_at(15, 1).expect("balanced paren url");
        assert_eq!(balanced.kind, DetectedLinkKind::Url);
        assert_eq!(balanced.url, "https://example.org/a_(b)");
    }

    #[test]
    fn osc52_clipboard_read_gating_and_reply_and_custom_theme() {
        let mut engine = test_engine(40, 5);
        // Disabled by default -> no ClipboardRead event.
        let ev0 = engine.feed(b"\x1b]52;c;?\x07");
        assert!(
            !ev0.iter()
                .any(|e| matches!(e, GhosttyEvent::ClipboardRead { .. }))
        );

        // Enable and test split chunk delivery.
        engine.set_clipboard_read_allowed(true);
        assert!(engine.is_clipboard_read_allowed());
        let ev1 = engine.feed(b"\x1b]52;p;");
        assert!(ev1.is_empty());
        let ev2 = engine.feed(b"?\x1b\\");
        assert!(ev2.contains(&GhosttyEvent::ClipboardRead {
            location: "p".to_owned(),
        }));

        let reply = engine.encode_clipboard_read_reply("hello!");
        assert_eq!(reply, b"\x1b]52;c;aGVsbG8h\x1b\\");
        assert_eq!(base64_decode("aGVsbG8h").as_deref(), Some(&b"hello!"[..]));

        // Custom runtime theme JSON
        engine
            .set_custom_theme_json(r##"{"background":"#090b10","foreground":"#eef2ff"}"##)
            .expect("apply custom theme");
        let f = engine.frame();
        assert_eq!(f.bg, Rgb(0x09, 0x0b, 0x10));
        assert_eq!(f.fg, Rgb(0xee, 0xf2, 0xff));
    }

    #[test]
    fn kitty_graphics_native_apc_and_injected_rgba_layers() {
        let mut engine = test_engine(40, 10);
        engine.resize(40, 10, 8, 16);

        // Transmit a 2x2 red RGBA image via real Kitty Graphics Protocol APC.
        let red_2x2 = [255u8, 0, 0, 255].repeat(4);
        let b64 = base64_encode(&red_2x2);
        let apc = format!("\x1b_Ga=T,f=32,s=2,v=2,c=4,r=2;{b64}\x1b\\");
        engine.feed(apc.as_bytes());

        assert!(engine.kitty_image_count() >= 1);
        let f1 = engine.frame();
        assert!(!f1.images.is_empty());
        assert!(!f1.image_textures.is_empty());
        assert_eq!(f1.image_textures[0].rgba.len(), 16);

        // Also inject layered RGBA images across all 3 Z-layers and verify sorting.
        let green_1x1 = vec![0u8, 255, 0, 255];
        let id_bg = engine.inject_inline_image_rgba_layered(
            0,
            0,
            2,
            2,
            1,
            1,
            green_1x1.clone(),
            ImageLayerKind::BelowBackground,
            -1_500_000_000,
        );
        let id_mid = engine.inject_inline_image_rgba_layered(
            2,
            0,
            2,
            2,
            1,
            1,
            green_1x1,
            ImageLayerKind::BelowText,
            -10,
        );
        assert!(id_bg > 0 && id_mid > 0);
        let f2 = engine.frame();
        assert!(f2.images.len() >= 3);
        assert_eq!(f2.images[0].layer, ImageLayerKind::BelowBackground);
        assert_eq!(f2.images[1].layer, ImageLayerKind::BelowText);
    }
}
