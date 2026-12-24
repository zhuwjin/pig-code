//! High-performance NSH Canvas [`Painter`] renderer for [`TerminalFrame`] snapshots.
//!
//! Draws only visible viewport rows (`O(viewport_rows * cols)`), batching cell
//! backgrounds (`BgSpan`) and contiguous narrow ASCII/Latin runs (`FrameRun`)
//! into minimal `CanvasOp`s while placing wide CJK/emoji grapheme clusters at
//! exact grid columns, rendering OSC 133 semantic prompt gutter markers, hovered
//! link underlines, 3-layer Kitty Graphics inline images, cursor shapes, IME
//! composition overlays, and an interactive scrollbar thumb pill.

use std::{cell::RefCell, collections::HashMap};

use nsh_core::{
    canvas::{CanvasTextAlign, CanvasTextBaseline},
    geometry::ScaledPixels,
    prelude::*,
};
use unicode_width::UnicodeWidthChar;

use crate::engine::{
    FrameCursor, FrameImageData, FrameImagePlacement, FrameRow, GhosttyCursorStyle, ImageLayerKind,
    SemanticPromptKind, TerminalFrame, UnderlineKind,
};
use crate::theme::{Rgb, TerminalTheme};

/// Visual width of the right-edge scrollbar thumb pill in logical points.
const SCROLLBAR_THUMB_W: f32 = 5.0;
/// Interactive hit-target width for scrollbar drag scrubbing on the right edge.
const SCROLLBAR_HIT_W: f32 = 14.0;
/// Horizontal inset of the visual scrollbar thumb from the right edge.
const SCROLLBAR_MARGIN_X: f32 = 3.0;
/// Vertical inset of the scrollbar track from top and bottom edges.
const SCROLLBAR_MARGIN_Y: f32 = 4.0;
/// Maximum number of PNG-encoded Kitty image data URIs cached per thread.
const MAX_CACHED_IMAGE_URIS: usize = 64;

thread_local! {
    /// Cached `data:image/png;base64,...` URIs keyed by `(image_id, generation)` so
    /// steady frames never re-encode unchanged Kitty Graphics textures.
    static IMAGE_URI_CACHE: RefCell<HashMap<(u32, u64), String>> = RefCell::new(HashMap::new());
}

/// Viewport geometry and font metrics used to paint a [`TerminalFrame`].
#[derive(Clone, Debug, PartialEq)]
pub struct PaintMetrics {
    /// Width of a single monospace cell in logical points.
    pub cell_width: f32,
    /// Height of a single terminal row in logical points.
    pub line_height: f32,
    /// CSS font family or fallback list (e.g. `"SF Mono, Menlo, monospace"`).
    pub font_family: String,
    /// Font size in logical points.
    pub font_size: f32,
    /// Inner padding around the cell grid in logical points.
    pub padding: f32,
    /// Canvas width in logical points.
    pub width: f32,
    /// Canvas height in logical points.
    pub height: f32,
}

impl Default for PaintMetrics {
    fn default() -> Self {
        Self {
            cell_width: 8.0,
            line_height: 18.0,
            font_family: "monospace".to_owned(),
            font_size: 13.0,
            padding: 8.0,
            width: 656.0,
            height: 448.0,
        }
    }
}

/// Transient UI overlay state layered over the terminal grid during painting.
#[derive(Clone, Copy, Debug)]
pub struct PaintOverlay<'a> {
    /// Whether the terminal currently holds keyboard focus.
    pub focused: bool,
    /// Active IME preedit text rendered at the cursor cell while composing.
    pub composition: Option<&'a str>,
    /// Whether a blinking cursor is currently in its visible ("on") phase.
    pub cursor_blink_on: bool,
    /// Resolved terminal color theme for selection, search, and link highlights.
    pub theme: &'a TerminalTheme,
    /// Optional hovered clickable link span `(row, start_col, end_col)` drawn with an underline.
    pub hovered_link: Option<(u16, u16, u16)>,
}

impl<'a> PaintOverlay<'a> {
    /// Construct a default [`PaintOverlay`] with `theme` (focused, cursor visible, no hover/IME).
    pub const fn new(theme: &'a TerminalTheme) -> Self {
        Self {
            focused: true,
            composition: None,
            cursor_blink_on: true,
            theme,
            hovered_link: None,
        }
    }
}

/// Compute the interactive right-edge scrollbar track bounds in canvas coordinates
/// for pointer hit-testing and thumb drag scrubbing.
pub fn scrollbar_track_rect(metrics: &PaintMetrics) -> Bounds<Points> {
    let cw = if metrics.cell_width.is_finite() && metrics.cell_width > 0.0 {
        metrics.cell_width
    } else {
        8.0
    };
    let lh = if metrics.line_height.is_finite() && metrics.line_height > 0.0 {
        metrics.line_height
    } else {
        18.0
    };
    let pad = if metrics.padding.is_finite() && metrics.padding >= 0.0 {
        metrics.padding
    } else {
        0.0
    };
    let canvas_w = if metrics.width.is_finite() && metrics.width > 0.0 {
        metrics.width
    } else {
        pad * 2.0 + cw * 80.0
    };
    let canvas_h = if metrics.height.is_finite() && metrics.height > 0.0 {
        metrics.height
    } else {
        pad * 2.0 + lh * 24.0
    };
    let track_w = SCROLLBAR_HIT_W.min(canvas_w);
    let track_x = (canvas_w - track_w).max(0.0);
    let track_h = (canvas_h - SCROLLBAR_MARGIN_Y * 2.0).max(12.0);
    bounds(
        point(px(track_x), px(SCROLLBAR_MARGIN_Y)),
        size(px(track_w), px(track_h)),
    )
}

/// Format a CSS `font` shorthand string understood by NSH's `CanvasFont::parse`
/// and `measure_text`.
pub fn format_font_css(family: &str, size: f32, bold: bool, italic: bool) -> String {
    let families = nsh_core::css_font_families(family);
    let resolved = if families.is_empty() {
        "monospace"
    } else {
        families.as_str()
    };
    let size = if size.is_finite() && size > 0.0 {
        size
    } else {
        13.0
    };
    match (italic, bold) {
        (false, false) => format!("{size}px {resolved}"),
        (false, true) => format!("bold {size}px {resolved}"),
        (true, false) => format!("italic {size}px {resolved}"),
        (true, true) => format!("italic bold {size}px {resolved}"),
    }
}

/// Small cached state tracker so [`paint_frame`] omits redundant `CanvasOp`
/// style mutations across adjacent spans and runs.
struct PaintState {
    painter: Painter,
    fonts: [String; 4],
    fill: Option<Hsla>,
    stroke: Option<Hsla>,
    font_idx: Option<u8>,
    alpha: f32,
    line_width: f32,
}

impl PaintState {
    fn new(family: &str, font_size: f32) -> Self {
        let fonts = [
            format_font_css(family, font_size, false, false),
            format_font_css(family, font_size, true, false),
            format_font_css(family, font_size, false, true),
            format_font_css(family, font_size, true, true),
        ];
        Self {
            painter: Painter::new(),
            fonts,
            fill: None,
            stroke: None,
            font_idx: None,
            alpha: 1.0,
            line_width: 1.0,
        }
    }

    #[inline]
    fn set_fill(&mut self, color: Hsla) {
        if self.fill != Some(color) {
            self.fill = Some(color);
            self.painter = std::mem::take(&mut self.painter).fill_color(color);
        }
    }

    #[inline]
    fn set_stroke(&mut self, color: Hsla) {
        if self.stroke != Some(color) {
            self.stroke = Some(color);
            self.painter = std::mem::take(&mut self.painter).stroke_color(color);
        }
    }

    #[inline]
    fn set_font(&mut self, bold: bool, italic: bool) {
        let idx = (u8::from(italic) << 1) | u8::from(bold);
        if self.font_idx != Some(idx) {
            self.font_idx = Some(idx);
            let css = &self.fonts[idx as usize];
            self.painter = std::mem::take(&mut self.painter).font(css);
        }
    }

    #[inline]
    fn set_alpha(&mut self, alpha: f32) {
        if (self.alpha - alpha).abs() > f32::EPSILON {
            self.alpha = alpha;
            self.painter = std::mem::take(&mut self.painter).global_alpha(alpha);
        }
    }

    #[inline]
    fn set_line_width(&mut self, width: f32) {
        if (self.line_width - width).abs() > f32::EPSILON {
            self.line_width = width;
            self.painter = std::mem::take(&mut self.painter).line_width(width);
        }
    }

    #[inline]
    fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if w > 0.0 && h > 0.0 {
            self.painter = std::mem::take(&mut self.painter).fill_rect(x, y, w, h);
        }
    }

    #[inline]
    fn fill_text(&mut self, text: &str, x: f32, y: f32) {
        self.painter = std::mem::take(&mut self.painter).fill_text(text, x, y);
    }

    fn finish(self) -> Painter {
        self.painter
    }
}

/// Render a [`TerminalFrame`] into an NSH Canvas [`Painter`].
///
/// The emitted draw list is strictly bounded by the visible viewport (`O(rows * cols)`),
/// regardless of scrollback size or wrapped line length.
pub fn paint_frame(
    frame: &TerminalFrame,
    metrics: &PaintMetrics,
    overlay: &PaintOverlay<'_>,
) -> Painter {
    let cw = if metrics.cell_width.is_finite() && metrics.cell_width > 0.0 {
        metrics.cell_width
    } else {
        8.0
    };
    let lh = if metrics.line_height.is_finite() && metrics.line_height > 0.0 {
        metrics.line_height
    } else {
        18.0
    };
    let pad = if metrics.padding.is_finite() && metrics.padding >= 0.0 {
        metrics.padding
    } else {
        0.0
    };
    let canvas_w = if metrics.width.is_finite() && metrics.width > 0.0 {
        metrics.width
    } else {
        pad * 2.0 + cw * f32::from(frame.cols)
    };
    let canvas_h = if metrics.height.is_finite() && metrics.height > 0.0 {
        metrics.height
    } else {
        pad * 2.0 + lh * f32::from(frame.rows)
    };

    let visible_rows = frame.rows_data.len().min(usize::from(frame.rows));
    let mut state = PaintState::new(&metrics.font_family, metrics.font_size);

    // 1. Canvas viewport background.
    state.set_fill(frame.bg.to_hsla());
    state.fill_rect(0.0, 0.0, canvas_w, canvas_h);

    // 1b. Kitty Graphics images beneath cell backgrounds.
    if !frame.images.is_empty() {
        paint_image_layer(
            &mut state,
            frame,
            ImageLayerKind::BelowBackground,
            pad,
            cw,
            lh,
        );
    }

    // 2. Batched non-default cell background spans.
    for (row_idx, row) in frame.rows_data[..visible_rows].iter().enumerate() {
        if row.bgs.is_empty() {
            continue;
        }
        let row_y = pad + row_idx as f32 * lh;
        for span in &row.bgs {
            if span.cols == 0 || span.col >= frame.cols {
                continue;
            }
            let clamped_cols = span.cols.min(frame.cols.saturating_sub(span.col));
            if clamped_cols == 0 {
                continue;
            }
            state.set_fill(span.color.to_hsla());
            state.fill_rect(
                pad + f32::from(span.col) * cw,
                row_y,
                f32::from(clamped_cols) * cw,
                lh,
            );
        }
    }

    // 2b. OSC 133 semantic prompt gutter markers on primary prompt rows.
    let prompt_accent = frame.cursor_color.to_hsla_alpha(0.75);
    let gutter_bar_w = 2.5_f32;
    let gutter_bar_x = if pad >= gutter_bar_w + 2.0 {
        (pad - gutter_bar_w) * 0.5
    } else {
        1.0
    };
    let gutter_bar_h = (lh * 0.55).clamp(4.0, lh);
    for (row_idx, row) in frame.rows_data[..visible_rows].iter().enumerate() {
        if row.semantic_prompt == SemanticPromptKind::Prompt {
            let row_y = pad + row_idx as f32 * lh;
            state.set_fill(prompt_accent);
            state.fill_rect(
                gutter_bar_x,
                row_y + (lh - gutter_bar_h) * 0.5,
                gutter_bar_w,
                gutter_bar_h,
            );
        }
    }

    // 3. Search highlights (active match vs regular matches).
    if !frame.search_highlights.is_empty() {
        let match_color = overlay.theme.search_match_bg.to_hsla_alpha(0.68);
        let active_color = overlay.theme.search_active_bg.to_hsla_alpha(0.88);
        for hl in &frame.search_highlights {
            if hl.row >= frame.rows || hl.start_col >= frame.cols {
                continue;
            }
            let end_col = hl.end_col.min(frame.cols.saturating_sub(1));
            if end_col < hl.start_col {
                continue;
            }
            let span_cols = end_col - hl.start_col + 1;
            state.set_fill(if hl.active { active_color } else { match_color });
            state.fill_rect(
                pad + f32::from(hl.start_col) * cw,
                pad + f32::from(hl.row) * lh,
                f32::from(span_cols) * cw,
                lh,
            );
        }
    }

    // 4. Selection highlights.
    let selection_bg = overlay.theme.selection_bg.to_hsla_alpha(0.62);
    for (row_idx, row) in frame.rows_data[..visible_rows].iter().enumerate() {
        let Some((start_col, end_col)) = row.selection else {
            continue;
        };
        if start_col >= frame.cols {
            continue;
        }
        let clamped_end = end_col.min(frame.cols.saturating_sub(1));
        if clamped_end < start_col {
            continue;
        }
        let span_cols = clamped_end - start_col + 1;
        state.set_fill(selection_bg);
        state.fill_rect(
            pad + f32::from(start_col) * cw,
            pad + row_idx as f32 * lh,
            f32::from(span_cols) * cw,
            lh,
        );
    }

    // 4b. Kitty Graphics images above cell backgrounds and beneath text.
    if !frame.images.is_empty() {
        paint_image_layer(&mut state, frame, ImageLayerKind::BelowText, pad, cw, lh);
    }

    // 5. Batched text runs + text decorations (underline / overline / strikethrough).
    let has_text_or_dec = frame.rows_data[..visible_rows]
        .iter()
        .any(|r| !r.runs.is_empty())
        || overlay.composition.is_some_and(|s| !s.is_empty());

    if has_text_or_dec {
        state.painter = std::mem::take(&mut state.painter)
            .text_align(CanvasTextAlign::Left)
            .text_baseline(CanvasTextBaseline::Middle);
    }

    for (row_idx, row) in frame.rows_data[..visible_rows].iter().enumerate() {
        if row.runs.is_empty() {
            continue;
        }
        let row_y = pad + row_idx as f32 * lh;
        let text_y = row_y + lh * 0.5;

        for run in &row.runs {
            if run.cols == 0 || run.col >= frame.cols {
                continue;
            }
            let visible_cols = run.cols.min(frame.cols.saturating_sub(run.col));
            if visible_cols == 0 {
                continue;
            }

            let base_fg = effective_run_fg(run.attrs, frame.fg, frame.bg);
            let fg_rgb = match (overlay.theme.selection_fg, row.selection) {
                (Some(sel_fg), Some((sel_start, sel_end)))
                    if run.col >= sel_start
                        && run.col.saturating_add(visible_cols).saturating_sub(1) <= sel_end =>
                {
                    sel_fg
                }
                _ => base_fg,
            };

            let target_alpha = if run.attrs.faint { 0.55 } else { 1.0 };
            state.set_alpha(target_alpha);

            if !run.attrs.invisible && !run.text.is_empty() && !is_ascii_spaces(&run.text) {
                state.set_font(run.attrs.bold, run.attrs.italic);
                state.set_fill(fg_rgb.to_hsla());

                if !run.has_wide {
                    let x = pad + f32::from(run.col) * cw;
                    state.fill_text(&run.text, x, text_y);
                } else {
                    paint_wide_run(
                        &mut state,
                        &run.text,
                        run.col,
                        run.col.saturating_add(visible_cols),
                        pad,
                        cw,
                        text_y,
                    );
                }
            }

            // Decorations (overline, strikethrough, all 5 underline kinds).
            if !run.attrs.invisible {
                let x0 = pad + f32::from(run.col) * cw;
                let run_w = f32::from(visible_cols) * cw;

                if run.attrs.overline {
                    state.set_fill(fg_rgb.to_hsla());
                    state.fill_rect(x0, row_y + 0.5, run_w, 1.0);
                }

                if run.attrs.strikethrough {
                    state.set_fill(fg_rgb.to_hsla());
                    state.fill_rect(x0, row_y + (lh * 0.5).floor(), run_w, 1.0);
                }

                if run.attrs.underline != UnderlineKind::None {
                    let ul_rgb = run.attrs.underline_color.unwrap_or(fg_rgb);
                    paint_underline(
                        &mut state,
                        run.attrs.underline,
                        ul_rgb.to_hsla(),
                        x0,
                        row_y,
                        run_w,
                        cw,
                        lh,
                    );
                }
            }
        }
    }

    // Restore full opacity before overlays (hovered link, images above text, cursor, IME, scrollbar).
    state.set_alpha(1.0);

    // 5b. Hovered clickable link underline.
    if let Some((hl_row, start_col, end_col)) = overlay.hovered_link
        && hl_row < frame.rows
        && start_col < frame.cols
    {
        let clamped_end = end_col.min(frame.cols.saturating_sub(1));
        if clamped_end >= start_col {
            let x0 = pad + f32::from(start_col) * cw;
            let w = f32::from(clamped_end - start_col + 1) * cw;
            let ul_y = pad + f32::from(hl_row) * lh + (lh - 2.0).max(1.0);
            state.set_fill(overlay.theme.palette[4].to_hsla());
            state.fill_rect(x0, ul_y, w, 1.25);
        }
    }

    // 5c. Kitty Graphics images drawn above terminal text.
    if !frame.images.is_empty() {
        paint_image_layer(&mut state, frame, ImageLayerKind::AboveText, pad, cw, lh);
    }

    // 6. Cursor rendering.
    let cursor_hidden = overlay.composition.is_some()
        || !frame.cursor.visible
        || !frame.cursor.in_viewport
        || (frame.cursor.blinking && !overlay.cursor_blink_on && overlay.focused);

    if !cursor_hidden && frame.cursor.row < frame.rows && frame.cursor.col < frame.cols {
        paint_cursor(
            &mut state,
            frame,
            frame.cursor,
            overlay.focused,
            pad,
            cw,
            lh,
        );
    }

    // 7. IME composition preedit overlay.
    if let Some(preedit) = overlay.composition
        && !preedit.is_empty()
        && frame.cols > 0
        && frame.rows > 0
    {
        paint_composition(&mut state, frame, preedit, pad, cw, lh, canvas_w);
    }

    // 8. Subtle scrollbar thumb when scrolled up into history.
    if frame.scrollbar.total > frame.scrollbar.len && !frame.scrollbar.at_bottom() {
        paint_scrollbar_thumb(&mut state, frame, canvas_w, canvas_h);
    }

    state.finish()
}

fn paint_image_layer(
    state: &mut PaintState,
    frame: &TerminalFrame,
    layer: ImageLayerKind,
    pad: f32,
    cw: f32,
    lh: f32,
) {
    for placement in frame.images.iter().filter(|p| p.layer == layer) {
        let Some(tex) = frame
            .image_textures
            .iter()
            .find(|t| t.id == placement.image_id && t.generation == placement.image_generation)
            .or_else(|| {
                frame
                    .image_textures
                    .iter()
                    .find(|t| t.id == placement.image_id)
            })
        else {
            continue;
        };
        let Some(uri) = cached_image_data_uri(tex) else {
            continue;
        };
        let dest = placement_dest_rect(placement, pad, cw, lh);
        if dest.size.width.0 <= 0.0 || dest.size.height.0 <= 0.0 {
            continue;
        }
        let src_crop = if placement.source_width > 0 && placement.source_height > 0 {
            Some(bounds(
                point(
                    ScaledPixels(placement.source_x as f32),
                    ScaledPixels(placement.source_y as f32),
                ),
                size(
                    ScaledPixels(placement.source_width as f32),
                    ScaledPixels(placement.source_height as f32),
                ),
            ))
        } else {
            None
        };
        state.painter = std::mem::take(&mut state.painter).draw_image_part(&uri, src_crop, dest);
    }
}

fn placement_dest_rect(
    placement: &FrameImagePlacement,
    pad: f32,
    cw: f32,
    lh: f32,
) -> Bounds<Points> {
    let x = pad + placement.viewport_col as f32 * cw + placement.cell_offset_x as f32;
    let y = pad + placement.viewport_row as f32 * lh + placement.cell_offset_y as f32;
    let w = if placement.pixel_width > 0 {
        placement.pixel_width as f32
    } else {
        placement.grid_cols.max(1) as f32 * cw
    };
    let h = if placement.pixel_height > 0 {
        placement.pixel_height as f32
    } else {
        placement.grid_rows.max(1) as f32 * lh
    };
    bounds(point(px(x), px(y)), size(px(w), px(h)))
}

fn cached_image_data_uri(tex: &FrameImageData) -> Option<String> {
    let expected = (tex.width as usize)
        .checked_mul(tex.height as usize)?
        .checked_mul(4)?;
    if tex.width == 0 || tex.height == 0 || tex.rgba.len() < expected {
        return None;
    }
    let key = (tex.id, tex.generation);
    IMAGE_URI_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(uri) = map.get(&key) {
            return Some(uri.clone());
        }
        let png = encode_stored_png(tex.width, tex.height, &tex.rgba[..expected]);
        let mut uri = String::with_capacity(22 + (png.len() * 4) / 3 + 4);
        uri.push_str("data:image/png;base64,");
        encode_base64_into(&png, &mut uri);
        if map.len() >= MAX_CACHED_IMAGE_URIS {
            map.clear();
        }
        map.insert(key, uri.clone());
        Some(uri)
    })
}

/// Encode straight RGBA8 pixels into a valid uncompressed (stored-deflate) PNG
/// with zero external crate dependencies.
fn encode_stored_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(parts: &[&[u8]]) -> u32 {
        static TABLE: std::sync::LazyLock<[u32; 256]> = std::sync::LazyLock::new(|| {
            std::array::from_fn(|n| {
                (0..8).fold(n as u32, |c, _| {
                    if c & 1 == 1 {
                        0xedb8_8320 ^ (c >> 1)
                    } else {
                        c >> 1
                    }
                })
            })
        });
        !parts.iter().flat_map(|p| p.iter()).fold(!0u32, |c, &b| {
            TABLE[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8)
        })
    }

    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
    }

    let row_bytes = width as usize * 4;
    let raw_len = (row_bytes + 1) * height as usize;
    let mut zlib = Vec::with_capacity(raw_len + raw_len / 0xffff * 5 + 16);
    zlib.extend_from_slice(&[0x78, 0x01]);

    let (mut adler_a, mut adler_b) = (1u32, 0u32);
    let mut raw = rgba
        .chunks_exact(row_bytes)
        .flat_map(|r| std::iter::once(&0u8).chain(r.iter()));
    let mut left = raw_len;
    while left > 0 {
        let block = left.min(0xffff);
        left -= block;
        zlib.push(u8::from(left == 0));
        zlib.extend_from_slice(&(block as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(block as u16)).to_le_bytes());
        for &byte in raw.by_ref().take(block) {
            zlib.push(byte);
            adler_a = (adler_a + u32::from(byte)) % 65521;
            adler_b = (adler_b + adler_a) % 65521;
        }
    }
    zlib.extend_from_slice(&((adler_b << 16) | adler_a).to_be_bytes());

    let mut out = Vec::with_capacity(zlib.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8..].copy_from_slice(&[8, 6, 0, 0, 0]);
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &zlib);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

fn encode_base64_into(bytes: &[u8], out: &mut String) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (chunks, remainder) = bytes.as_chunks::<3>();
    for c in chunks {
        let n = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match remainder {
        [b0] => {
            let n = u32::from(*b0) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [b0, b1] => {
            let n = (u32::from(*b0) << 16) | (u32::from(*b1) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
}

#[inline]
fn effective_run_fg(attrs: crate::engine::CellAttrs, default_fg: Rgb, default_bg: Rgb) -> Rgb {
    if attrs.inverse {
        attrs.bg.unwrap_or(default_bg)
    } else {
        attrs.fg.unwrap_or(default_fg)
    }
}

#[inline]
fn is_ascii_spaces(s: &str) -> bool {
    s.bytes().all(|b| b == b' ')
}

/// Split a `has_wide` run into terminal cell clusters (keeping combining marks,
/// variation selectors, skin-tone modifiers, and ZWJ emoji sequences attached to
/// their lead character) and draw each cluster at its exact grid column.
fn paint_wide_run(
    state: &mut PaintState,
    text: &str,
    start_col: u16,
    max_col: u16,
    pad: f32,
    cw: f32,
    text_y: f32,
) {
    let mut cur_col = start_col;
    let mut narrow_start: Option<usize> = None;
    let mut narrow_col = start_col;

    let mut cluster_start = 0usize;
    let mut cluster_width = 0usize;
    let mut prev_was_zwj = false;
    let mut seen_base = false;

    for (idx, ch) in text.char_indices() {
        let w = ch.width().unwrap_or(0);
        let is_zwj = ch == '\u{200D}';
        let is_modifier = is_emoji_modifier(ch);
        let starts_new_cluster = seen_base && !prev_was_zwj && !is_zwj && !is_modifier && w > 0;

        if starts_new_cluster {
            flush_cluster(
                state,
                text,
                cluster_start,
                idx,
                cluster_width,
                &mut cur_col,
                max_col,
                &mut narrow_start,
                &mut narrow_col,
                pad,
                cw,
                text_y,
            );
            cluster_start = idx;
            cluster_width = w;
            seen_base = true;
            prev_was_zwj = false;
        } else {
            if !seen_base {
                cluster_start = idx;
                cluster_width = w;
                seen_base = true;
            } else if (is_emoji_vs16(ch) || prev_was_zwj) && cluster_width < 2 {
                cluster_width = 2;
            }
            prev_was_zwj = is_zwj;
        }
    }

    if seen_base && cluster_start < text.len() {
        flush_cluster(
            state,
            text,
            cluster_start,
            text.len(),
            cluster_width,
            &mut cur_col,
            max_col,
            &mut narrow_start,
            &mut narrow_col,
            pad,
            cw,
            text_y,
        );
    }

    if let Some(ns) = narrow_start {
        let slice = &text[ns..];
        if !slice.is_empty() && !is_ascii_spaces(slice) {
            state.fill_text(slice, pad + f32::from(narrow_col) * cw, text_y);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn flush_cluster(
    state: &mut PaintState,
    full_text: &str,
    start: usize,
    end: usize,
    cluster_width: usize,
    cur_col: &mut u16,
    max_col: u16,
    narrow_start: &mut Option<usize>,
    narrow_col: &mut u16,
    pad: f32,
    cw: f32,
    text_y: f32,
) {
    if *cur_col >= max_col {
        *narrow_start = None;
        return;
    }
    let slice = &full_text[start..end];
    let cell_advance = (cluster_width.clamp(1, 2)) as u16;
    let is_simple_ascii = slice.len() == 1 && slice.is_ascii();

    if is_simple_ascii && cell_advance == 1 {
        if narrow_start.is_none() {
            *narrow_start = Some(start);
            *narrow_col = *cur_col;
        }
        *cur_col = cur_col.saturating_add(1);
        return;
    }

    // Flush any accumulated narrow ASCII prefix before placing this wide/complex cluster.
    if let Some(ns) = narrow_start.take() {
        let prefix = &full_text[ns..start];
        if !prefix.is_empty() && !is_ascii_spaces(prefix) {
            state.fill_text(prefix, pad + f32::from(*narrow_col) * cw, text_y);
        }
    }

    if !slice.is_empty() && !is_ascii_spaces(slice) {
        state.fill_text(slice, pad + f32::from(*cur_col) * cw, text_y);
    }
    *cur_col = cur_col.saturating_add(cell_advance);
}

#[inline]
fn is_emoji_modifier(ch: char) -> bool {
    matches!(ch as u32, 0x1F3FB..=0x1F3FF | 0xFE0E | 0xFE0F)
}

#[inline]
fn is_emoji_vs16(ch: char) -> bool {
    ch == '\u{FE0F}'
}

#[allow(clippy::too_many_arguments)]
fn paint_underline(
    state: &mut PaintState,
    kind: UnderlineKind,
    color: Hsla,
    x0: f32,
    row_y: f32,
    run_w: f32,
    cw: f32,
    lh: f32,
) {
    if run_w <= 0.0 {
        return;
    }
    let ul_y = row_y + (lh - 2.0).max(1.0);
    match kind {
        UnderlineKind::None => {}
        UnderlineKind::Single => {
            state.set_fill(color);
            state.fill_rect(x0, ul_y, run_w, 1.0);
        }
        UnderlineKind::Double => {
            state.set_fill(color);
            let y1 = (ul_y - 1.5).max(row_y);
            let y2 = (ul_y + 1.0).min(row_y + lh - 1.0);
            state.fill_rect(x0, y1, run_w, 1.0);
            state.fill_rect(x0, y2, run_w, 1.0);
        }
        UnderlineKind::Curly => {
            let wave_step = (cw * 0.5).clamp(3.0, 6.0);
            let amp = (lh * 0.12).clamp(1.2, 2.5);
            let base_y = row_y + (lh - amp - 1.0).max(1.0);
            state.set_stroke(color);
            state.set_line_width(1.2);
            let mut p = std::mem::take(&mut state.painter)
                .begin_path()
                .move_to(x0, base_y);
            let mut cx = x0;
            let x_end = x0 + run_w;
            let mut up = true;
            while cx < x_end {
                let next_x = (cx + wave_step).min(x_end);
                let mid_x = (cx + next_x) * 0.5;
                let ctrl_y = if up { base_y - amp } else { base_y + amp };
                p = p.quadratic_curve_to(
                    point(px(mid_x), px(ctrl_y)),
                    point(px(next_x), px(base_y)),
                );
                cx = next_x;
                up = !up;
            }
            state.painter = p.stroke();
        }
        UnderlineKind::Dotted => {
            let y = ul_y + 0.5;
            state.set_stroke(color);
            state.set_line_width(1.2);
            state.painter = std::mem::take(&mut state.painter)
                .line_dash(&[px(1.5), px(2.0)])
                .begin_path()
                .move_to(x0, y)
                .line_to(x0 + run_w, y)
                .stroke()
                .line_dash(&[]);
        }
        UnderlineKind::Dashed => {
            let y = ul_y + 0.5;
            state.set_stroke(color);
            state.set_line_width(1.2);
            state.painter = std::mem::take(&mut state.painter)
                .line_dash(&[px(4.0), px(3.0)])
                .begin_path()
                .move_to(x0, y)
                .line_to(x0 + run_w, y)
                .stroke()
                .line_dash(&[]);
        }
    }
}

fn paint_cursor(
    state: &mut PaintState,
    frame: &TerminalFrame,
    cursor: FrameCursor,
    focused: bool,
    pad: f32,
    cw: f32,
    lh: f32,
) {
    let (draw_col, cell_span) = if cursor.at_wide_tail && cursor.col > 0 {
        (cursor.col - 1, 2u16)
    } else {
        let row_ref = frame.rows_data.get(usize::from(cursor.row));
        let span = row_ref
            .and_then(|r| glyph_at_col(r, cursor.col))
            .map(|g| g.cols)
            .unwrap_or(1);
        (cursor.col, span)
    };

    let clamped_span = cell_span.min(frame.cols.saturating_sub(draw_col)).max(1);
    let cursor_x = pad + f32::from(draw_col) * cw;
    let cursor_y = pad + f32::from(cursor.row) * lh;
    let cursor_w = f32::from(clamped_span) * cw;
    let cursor_hsla = frame.cursor_color.to_hsla();

    let effective_style = if !focused {
        GhosttyCursorStyle::Hollow
    } else {
        cursor.style
    };

    match effective_style {
        GhosttyCursorStyle::Block => {
            state.set_fill(cursor_hsla);
            state.fill_rect(cursor_x, cursor_y, cursor_w, lh);

            // Re-draw the glyph beneath the solid block cursor in inverted color for crisp contrast.
            if let Some(row) = frame.rows_data.get(usize::from(cursor.row))
                && let Some(glyph) = glyph_at_col(row, draw_col)
                && !glyph.text.is_empty()
                && !is_ascii_spaces(&glyph.text)
            {
                state.set_font(glyph.bold, glyph.italic);
                state.set_fill(frame.bg.to_hsla());
                state.fill_text(&glyph.text, cursor_x, cursor_y + lh * 0.5);
            }
        }
        GhosttyCursorStyle::Bar => {
            state.set_fill(cursor_hsla);
            state.fill_rect(cursor_x, cursor_y, 2.0, lh);
        }
        GhosttyCursorStyle::Underline => {
            let bar_h = 2.0_f32.min(lh);
            state.set_fill(cursor_hsla);
            state.fill_rect(cursor_x, cursor_y + lh - bar_h, cursor_w, bar_h);
        }
        GhosttyCursorStyle::Hollow => {
            let stroke_w = 1.5_f32;
            let inset = stroke_w * 0.5;
            state.set_stroke(cursor_hsla);
            state.set_line_width(stroke_w);
            state.painter = std::mem::take(&mut state.painter).stroke_rect(bounds(
                point(px(cursor_x + inset), px(cursor_y + inset)),
                size(
                    px((cursor_w - stroke_w).max(1.0)),
                    px((lh - stroke_w).max(1.0)),
                ),
            ));
        }
    }
}

struct CursorGlyph {
    text: String,
    cols: u16,
    bold: bool,
    italic: bool,
}

fn glyph_at_col(row: &FrameRow, target_col: u16) -> Option<CursorGlyph> {
    for run in &row.runs {
        if run.attrs.invisible {
            continue;
        }
        let end_col = run.col.saturating_add(run.cols);
        if target_col < run.col || target_col >= end_col {
            continue;
        }
        if !run.has_wide {
            let offset = usize::from(target_col - run.col);
            let ch = run.text.chars().nth(offset)?;
            return Some(CursorGlyph {
                text: ch.to_string(),
                cols: 1,
                bold: run.attrs.bold,
                italic: run.attrs.italic,
            });
        }
        // Step cluster-by-cluster for wide / grapheme runs.
        let mut cur_col = run.col;
        let mut cluster_start = 0usize;
        let mut cluster_width = 0usize;
        let mut prev_was_zwj = false;
        let mut seen_base = false;

        for (idx, ch) in run.text.char_indices() {
            let w = ch.width().unwrap_or(0);
            let is_zwj = ch == '\u{200D}';
            let is_mod = is_emoji_modifier(ch);
            let starts_new = seen_base && !prev_was_zwj && !is_zwj && !is_mod && w > 0;
            if starts_new {
                let adv = cluster_width.clamp(1, 2) as u16;
                if target_col >= cur_col && target_col < cur_col.saturating_add(adv) {
                    return Some(CursorGlyph {
                        text: run.text[cluster_start..idx].to_owned(),
                        cols: adv,
                        bold: run.attrs.bold,
                        italic: run.attrs.italic,
                    });
                }
                cur_col = cur_col.saturating_add(adv);
                cluster_start = idx;
                cluster_width = w;
                seen_base = true;
                prev_was_zwj = false;
            } else {
                if !seen_base {
                    cluster_start = idx;
                    cluster_width = w;
                    seen_base = true;
                } else if (is_emoji_vs16(ch) || prev_was_zwj) && cluster_width < 2 {
                    cluster_width = 2;
                }
                prev_was_zwj = is_zwj;
            }
        }
        if seen_base && cluster_start < run.text.len() {
            let adv = cluster_width.clamp(1, 2) as u16;
            if target_col >= cur_col && target_col < cur_col.saturating_add(adv) {
                return Some(CursorGlyph {
                    text: run.text[cluster_start..].to_owned(),
                    cols: adv,
                    bold: run.attrs.bold,
                    italic: run.attrs.italic,
                });
            }
        }
    }
    None
}

fn paint_composition(
    state: &mut PaintState,
    frame: &TerminalFrame,
    preedit: &str,
    pad: f32,
    cw: f32,
    lh: f32,
    canvas_w: f32,
) {
    let comp_col = frame.cursor.col.min(frame.cols.saturating_sub(1));
    let comp_row = frame.cursor.row.min(frame.rows.saturating_sub(1));
    let comp_x = pad + f32::from(comp_col) * cw;
    let comp_y = pad + f32::from(comp_row) * lh;

    let preedit_cols: usize = preedit
        .chars()
        .map(|c| c.width().unwrap_or(0))
        .sum::<usize>()
        .max(1);
    let comp_w = (preedit_cols as f32 * cw).min((canvas_w - comp_x).max(cw));

    // Opaque backing box so preedit text reads cleanly over underlying cells.
    state.set_fill(frame.bg.to_hsla());
    state.fill_rect(comp_x, comp_y, comp_w, lh);

    // Preedit text + underline indicator.
    state.set_font(false, false);
    state.set_fill(frame.fg.to_hsla());
    state.fill_text(preedit, comp_x, comp_y + lh * 0.5);
    state.fill_rect(comp_x, comp_y + (lh - 1.5).max(1.0), comp_w, 1.5);
}

fn paint_scrollbar_thumb(
    state: &mut PaintState,
    frame: &TerminalFrame,
    canvas_w: f32,
    canvas_h: f32,
) {
    let track_h = (canvas_h - SCROLLBAR_MARGIN_Y * 2.0).max(12.0);
    let total = frame.scrollbar.total.max(1) as f32;
    let len = frame.scrollbar.len.min(frame.scrollbar.total) as f32;
    let thumb_h = (track_h * (len / total)).clamp(20.0, track_h);
    let max_offset = frame
        .scrollbar
        .total
        .saturating_sub(frame.scrollbar.len)
        .max(1) as f32;
    let frac = (frame.scrollbar.offset as f32 / max_offset).clamp(0.0, 1.0);
    let thumb_x = (canvas_w - SCROLLBAR_THUMB_W - SCROLLBAR_MARGIN_X).max(0.0);
    let thumb_y = SCROLLBAR_MARGIN_Y + frac * (track_h - thumb_h);

    state.set_fill(frame.fg.to_hsla_alpha(0.32));
    state.painter = std::mem::take(&mut state.painter)
        .begin_path()
        .round_rect(
            bounds(
                point(px(thumb_x), px(thumb_y)),
                size(px(SCROLLBAR_THUMB_W), px(thumb_h)),
            ),
            px(SCROLLBAR_THUMB_W * 0.5),
        )
        .fill();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nsh_core::canvas::{CanvasOp, Num, PathOp};

    use super::*;
    use crate::engine::{BgSpan, CellAttrs, FrameRun, HighlightSpan, ScrollbarInfo};

    fn base_frame(cols: u16, rows: u16) -> TerminalFrame {
        let theme = TerminalTheme::default();
        let rows_data = (0..rows)
            .map(|r| {
                Arc::new(FrameRow {
                    id: [u64::from(r), 1],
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
            revision: 1,
            fg: theme.foreground,
            bg: theme.background,
            cursor_color: theme.cursor,
            rows_data,
            cursor: FrameCursor {
                col: 0,
                row: 0,
                visible: false,
                in_viewport: true,
                blinking: false,
                style: GhosttyCursorStyle::Block,
                at_wide_tail: false,
            },
            scrollbar: ScrollbarInfo {
                total: u64::from(rows),
                offset: 0,
                len: u64::from(rows),
            },
            search_highlights: Vec::new(),
            images: Vec::new(),
            image_textures: Vec::new(),
        }
    }

    #[test]
    fn empty_frame_emits_only_background_fill() {
        let theme = TerminalTheme::default();
        let frame = base_frame(80, 24);
        let metrics = PaintMetrics::default();
        let overlay = PaintOverlay::new(&theme);
        let drawing = paint_frame(&frame, &metrics, &overlay).finish();
        let fill_rects = drawing
            .ops
            .iter()
            .filter(|op| matches!(op, CanvasOp::FillRect(_)))
            .count();
        let fill_texts = drawing
            .ops
            .iter()
            .filter(|op| matches!(op, CanvasOp::FillText { .. }))
            .count();
        assert_eq!(fill_rects, 1, "only viewport background rect");
        assert_eq!(fill_texts, 0, "no text runs");
    }

    #[test]
    fn batched_ascii_run_emits_single_fill_text_and_single_bg_span() {
        let theme = TerminalTheme::default();
        let mut frame = base_frame(120, 40);
        let long_ascii = "A".repeat(120);
        frame.rows_data[0] = Arc::new(FrameRow {
            id: [0, 2],
            wrapped: false,
            selection: None,
            semantic_prompt: SemanticPromptKind::None,
            bgs: vec![BgSpan {
                col: 0,
                cols: 120,
                color: Rgb(20, 40, 80),
            }],
            runs: vec![FrameRun {
                col: 0,
                cols: 120,
                text: long_ascii.clone(),
                attrs: CellAttrs::default(),
                has_wide: false,
            }],
        });

        let metrics = PaintMetrics {
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            width: 976.0,
            height: 736.0,
            ..PaintMetrics::default()
        };
        let overlay = PaintOverlay::new(&theme);
        let drawing = paint_frame(&frame, &metrics, &overlay).finish();
        let fill_rects = drawing
            .ops
            .iter()
            .filter(|op| matches!(op, CanvasOp::FillRect(_)))
            .count();
        let fill_texts: Vec<_> = drawing
            .ops
            .iter()
            .filter_map(|op| match op {
                CanvasOp::FillText { text, x, .. } => Some((text.to_string(), *x)),
                _ => None,
            })
            .collect();

        assert_eq!(fill_rects, 2, "1 viewport bg + 1 merged BgSpan");
        assert_eq!(
            fill_texts.len(),
            1,
            "120-col ASCII run must batch into 1 fill_text"
        );
        assert_eq!(fill_texts[0].0, long_ascii);
        assert_eq!(fill_texts[0].1, Num::Const(8.0));
    }

    #[test]
    fn wide_char_run_places_cjk_and_emoji_at_exact_grid_columns() {
        let theme = TerminalTheme::default();
        let mut frame = base_frame(20, 4);
        frame.rows_data[0] = Arc::new(FrameRow {
            id: [0, 3],
            wrapped: false,
            selection: None,
            semantic_prompt: SemanticPromptKind::None,
            bgs: Vec::new(),
            runs: vec![FrameRun {
                col: 1,
                cols: 8,
                text: "a中b🚀c".to_owned(),
                attrs: CellAttrs::default(),
                has_wide: true,
            }],
        });

        let metrics = PaintMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            padding: 5.0,
            width: 210.0,
            height: 90.0,
            ..PaintMetrics::default()
        };
        let overlay = PaintOverlay::new(&theme);
        let drawing = paint_frame(&frame, &metrics, &overlay).finish();
        let placed: Vec<(String, f32)> = drawing
            .ops
            .iter()
            .filter_map(|op| match op {
                CanvasOp::FillText {
                    text,
                    x: Num::Const(x),
                    ..
                } => Some((text.to_string(), *x)),
                _ => None,
            })
            .collect();

        assert_eq!(
            placed,
            vec![
                ("a".to_owned(), 15.0),
                ("中".to_owned(), 25.0),
                ("b".to_owned(), 45.0),
                ("🚀".to_owned(), 55.0),
                ("c".to_owned(), 75.0),
            ]
        );
    }

    #[test]
    fn all_underline_styles_and_text_attributes_emit_expected_ops() {
        let theme = TerminalTheme::default();
        let mut frame = base_frame(40, 8);
        let mk_run = |col: u16, text: &str, attrs: CellAttrs| FrameRun {
            col,
            cols: text.len() as u16,
            text: text.to_owned(),
            attrs,
            has_wide: false,
        };

        frame.rows_data[0] = Arc::new(FrameRow {
            id: [0, 10],
            wrapped: false,
            selection: None,
            semantic_prompt: SemanticPromptKind::None,
            bgs: Vec::new(),
            runs: vec![
                mk_run(
                    0,
                    "sng",
                    CellAttrs {
                        underline: UnderlineKind::Single,
                        ..Default::default()
                    },
                ),
                mk_run(
                    4,
                    "dbl",
                    CellAttrs {
                        underline: UnderlineKind::Double,
                        ..Default::default()
                    },
                ),
                mk_run(
                    8,
                    "curl",
                    CellAttrs {
                        underline: UnderlineKind::Curly,
                        underline_color: Some(Rgb(255, 0, 0)),
                        ..Default::default()
                    },
                ),
                mk_run(
                    13,
                    "dot",
                    CellAttrs {
                        underline: UnderlineKind::Dotted,
                        ..Default::default()
                    },
                ),
                mk_run(
                    17,
                    "dash",
                    CellAttrs {
                        underline: UnderlineKind::Dashed,
                        ..Default::default()
                    },
                ),
                mk_run(
                    22,
                    "fnt",
                    CellAttrs {
                        faint: true,
                        overline: true,
                        strikethrough: true,
                        ..Default::default()
                    },
                ),
                mk_run(
                    26,
                    "hid",
                    CellAttrs {
                        invisible: true,
                        underline: UnderlineKind::Single,
                        ..Default::default()
                    },
                ),
            ],
        });

        let metrics = PaintMetrics::default();
        let overlay = PaintOverlay::new(&theme);
        let drawing = paint_frame(&frame, &metrics, &overlay).finish();

        assert!(
            !drawing
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::FillText { text, .. } if &**text == "hid"))
        );
        assert!(
            drawing
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::Path(PathOp::QuadTo(_))))
        );
        let dash_ops = drawing
            .ops
            .iter()
            .filter(|op| matches!(op, CanvasOp::LineDash(segs) if !segs.is_empty()))
            .count();
        assert_eq!(dash_ops, 2, "dotted and dashed underlines");
        assert!(drawing.ops.iter().any(
            |op| matches!(op, CanvasOp::GlobalAlpha(Num::Const(a)) if (*a - 0.55).abs() < 0.01)
        ));
        assert!(drawing.ops.iter().any(
            |op| matches!(op, CanvasOp::GlobalAlpha(Num::Const(a)) if (*a - 1.0).abs() < 0.01)
        ));
    }

    #[test]
    fn cursor_shapes_unfocused_hollow_blink_and_ime_composition() {
        let theme = TerminalTheme::default();
        let metrics = PaintMetrics::default();

        let mut frame = base_frame(20, 4);
        frame.rows_data[0] = Arc::new(FrameRow {
            id: [0, 1],
            wrapped: false,
            selection: None,
            semantic_prompt: SemanticPromptKind::None,
            bgs: Vec::new(),
            runs: vec![FrameRun {
                col: 0,
                cols: 3,
                text: "XYZ".to_owned(),
                attrs: CellAttrs::default(),
                has_wide: false,
            }],
        });
        frame.cursor = FrameCursor {
            col: 1,
            row: 0,
            visible: true,
            in_viewport: true,
            blinking: true,
            style: GhosttyCursorStyle::Block,
            at_wide_tail: false,
        };

        let block_drawing = paint_frame(&frame, &metrics, &PaintOverlay::new(&theme)).finish();
        assert!(
            block_drawing
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::FillText { text, .. } if &**text == "Y")),
            "block cursor should redraw covered character 'Y'"
        );

        let unfocused_drawing = paint_frame(
            &frame,
            &metrics,
            &PaintOverlay {
                focused: false,
                composition: None,
                cursor_blink_on: false,
                theme: &theme,
                hovered_link: None,
            },
        )
        .finish();
        assert!(
            unfocused_drawing
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::StrokeRect(_)))
        );

        let blink_off = paint_frame(
            &frame,
            &metrics,
            &PaintOverlay {
                focused: true,
                composition: None,
                cursor_blink_on: false,
                theme: &theme,
                hovered_link: None,
            },
        )
        .finish();
        assert!(
            !blink_off
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::FillText { text, .. } if &**text == "Y"))
        );

        let ime_drawing = paint_frame(
            &frame,
            &metrics,
            &PaintOverlay {
                focused: true,
                composition: Some("你好"),
                cursor_blink_on: true,
                theme: &theme,
                hovered_link: None,
            },
        )
        .finish();
        assert!(
            ime_drawing
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::FillText { text, .. } if &**text == "你好"))
        );
        assert!(
            !ime_drawing
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::StrokeRect(_)))
        );
    }

    #[test]
    fn search_selection_and_scrollbar_thumb_render_accurately() {
        let theme = TerminalTheme::default();
        let mut frame = base_frame(40, 10);
        frame.rows_data[2] = Arc::new(FrameRow {
            id: [2, 1],
            wrapped: false,
            selection: Some((2, 8)),
            semantic_prompt: SemanticPromptKind::None,
            bgs: Vec::new(),
            runs: Vec::new(),
        });
        frame.search_highlights = vec![
            HighlightSpan {
                row: 1,
                start_col: 0,
                end_col: 4,
                active: true,
            },
            HighlightSpan {
                row: 3,
                start_col: 5,
                end_col: 9,
                active: false,
            },
        ];
        frame.scrollbar = ScrollbarInfo {
            total: 100,
            offset: 20,
            len: 10,
        };

        let metrics = PaintMetrics::default();
        let overlay = PaintOverlay::new(&theme);
        let drawing = paint_frame(&frame, &metrics, &overlay).finish();

        let fill_rects = drawing
            .ops
            .iter()
            .filter(|op| matches!(op, CanvasOp::FillRect(_)))
            .count();
        assert_eq!(fill_rects, 4);
        assert!(
            drawing
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::Path(PathOp::RoundRect(_, _))))
        );

        let track = scrollbar_track_rect(&metrics);
        assert!(track.origin.x.0 >= metrics.width - SCROLLBAR_HIT_W - 0.1);
        assert!(track.size.height.0 > 0.0);

        frame.scrollbar.offset = 90;
        let at_bottom = paint_frame(&frame, &metrics, &overlay).finish();
        assert!(
            !at_bottom
                .ops
                .iter()
                .any(|op| matches!(op, CanvasOp::Path(PathOp::RoundRect(_, _))))
        );
    }

    #[test]
    fn osc133_prompt_marker_hovered_link_and_kitty_images_render_in_order() {
        let theme = TerminalTheme::default();
        let mut frame = base_frame(40, 8);
        frame.rows_data[1] = Arc::new(FrameRow {
            id: [1, 1],
            wrapped: false,
            selection: None,
            semantic_prompt: SemanticPromptKind::Prompt,
            bgs: Vec::new(),
            runs: vec![FrameRun {
                col: 0,
                cols: 20,
                text: "https://example.com/".to_owned(),
                attrs: CellAttrs::default(),
                has_wide: false,
            }],
        });

        let rgba: Arc<[u8]> = Arc::from(vec![
            255, 0, 128, 255, 0, 255, 64, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ]);
        frame.image_textures.push(FrameImageData {
            id: 7,
            generation: 1,
            width: 2,
            height: 2,
            rgba,
        });
        frame.images = vec![
            FrameImagePlacement {
                image_id: 7,
                image_generation: 1,
                placement_id: 1,
                layer: ImageLayerKind::BelowBackground,
                z: -1_073_741_824,
                viewport_col: 0,
                viewport_row: 0,
                grid_cols: 4,
                grid_rows: 2,
                cell_offset_x: 0,
                cell_offset_y: 0,
                pixel_width: 0,
                pixel_height: 0,
                source_x: 0,
                source_y: 0,
                source_width: 0,
                source_height: 0,
            },
            FrameImagePlacement {
                image_id: 7,
                image_generation: 1,
                placement_id: 2,
                layer: ImageLayerKind::AboveText,
                z: 1,
                viewport_col: 5,
                viewport_row: 2,
                grid_cols: 4,
                grid_rows: 2,
                cell_offset_x: 0,
                cell_offset_y: 0,
                pixel_width: 32,
                pixel_height: 32,
                source_x: 0,
                source_y: 0,
                source_width: 2,
                source_height: 2,
            },
        ];

        let metrics = PaintMetrics::default();
        let overlay = PaintOverlay {
            hovered_link: Some((1, 0, 19)),
            ..PaintOverlay::new(&theme)
        };
        let drawing = paint_frame(&frame, &metrics, &overlay).finish();

        // 1 viewport bg + 1 OSC 133 prompt gutter marker + 1 hovered link underline = 3 FillRects.
        let fill_rects = drawing
            .ops
            .iter()
            .filter(|op| matches!(op, CanvasOp::FillRect(_)))
            .count();
        assert_eq!(fill_rects, 3);

        // Verify BelowBackground image appears before FillText and AboveText image appears after FillText.
        let img_indices: Vec<usize> = drawing
            .ops
            .iter()
            .enumerate()
            .filter_map(|(i, op)| match op {
                CanvasOp::DrawImage { image, .. } => {
                    assert!(image.uri.starts_with("data:image/png;base64,"));
                    Some(i)
                }
                _ => None,
            })
            .collect();
        let text_idx = drawing
            .ops
            .iter()
            .position(|op| matches!(op, CanvasOp::FillText { .. }))
            .expect("text op present");
        assert_eq!(img_indices.len(), 2);
        assert!(
            img_indices[0] < text_idx,
            "BelowBackground draws before text"
        );
        assert!(img_indices[1] > text_idx, "AboveText draws after text");
    }
}
