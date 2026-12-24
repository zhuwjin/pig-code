//! Platform-agnostic GPU scene intermediate representation (`GpuScene`) compiled from
//! [`TerminalFrame`].
//!
//! Always compiled across every target (including `wasm32` and `--no-default-features`), so the
//! exact same instanced quads, glyph runs, Kitty Graphics inline images, and post-process shader
//! metadata feed:
//! - native `wgpu` Metal / Vulkan / Direct3D 12 / OpenGL ES (`wgpu_renderer.rs`)
//! - HarmonyOS `XComponent` OpenGL ES 3.0 / Vulkan (`cabi.rs` + `registry.rs`)
//! - Browser & Mini-Program WebGL 2 (`src/gpu/packet.ts`, `webgl2.ts`, `miniprogram.ts`)

use std::sync::Arc;

use nsh_core::prelude::PropEnum;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::engine::{
    GhosttyCursorStyle, ImageLayerKind, SemanticPromptKind, TerminalFrame, UnderlineKind,
};
use crate::theme::{Rgb, TerminalTheme};

/// Terminal rendering backend selection mode exposed to both Rust and TSX props.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PropEnum)]
pub enum TerminalRendererMode {
    /// Automatically mount the native GPU surface (`"nsh-ghostty.surface"`) when registered by
    /// the host platform, falling back transparently to NSH's Canvas `Painter`.
    #[default]
    Auto,
    /// Prefer the native GPU surface (`"nsh-ghostty.surface"`).
    Gpu,
    /// Force the portable NSH Canvas `Painter` renderer.
    Canvas,
}

/// Z-order rendering layer for a [`GpuImagePlacement`].
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GpuImageLayer {
    /// Drawn beneath terminal cell backgrounds (`z < i32::MIN / 2`).
    BelowBackground = 0,
    /// Drawn above cell backgrounds and beneath terminal text (`i32::MIN / 2 <= z < 0`).
    BelowText = 1,
    /// Drawn above terminal text (`z >= 0`).
    #[default]
    AboveText = 2,
}

impl GpuImageLayer {
    /// Decode a `u8` wire discriminant into a [`GpuImageLayer`].
    #[inline]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::BelowBackground),
            1 => Some(Self::BelowText),
            2 => Some(Self::AboveText),
            _ => None,
        }
    }

    /// Encode this layer as its `u8` wire discriminant (`0`, `1`, or `2`).
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

impl From<ImageLayerKind> for GpuImageLayer {
    #[inline]
    fn from(kind: ImageLayerKind) -> Self {
        match kind {
            ImageLayerKind::BelowBackground => Self::BelowBackground,
            ImageLayerKind::BelowText => Self::BelowText,
            ImageLayerKind::AboveText => Self::AboveText,
        }
    }
}

/// Decoded straight-alpha RGBA8 image texture referenced by one or more [`GpuImagePlacement`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuImageTexture {
    /// Image identifier matching [`GpuImagePlacement::image_id`].
    pub id: u32,
    /// Monotonic generation stamp for GPU texture cache invalidation.
    pub generation: u64,
    /// Texture width in pixels.
    pub width: u32,
    /// Texture height in pixels.
    pub height: u32,
    /// Straight-alpha RGBA8 pixel bytes (`width * height * 4`).
    pub rgba: Arc<[u8]>,
}

/// Positioned inline Kitty Graphics image placement in logical terminal coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuImagePlacement {
    /// Image identifier matching a [`GpuImageTexture::id`].
    pub image_id: u32,
    /// Generation stamp matching [`GpuImageTexture::generation`].
    pub image_generation: u64,
    /// Destination logical bounds `[x, y, width, height]` in points.
    pub rect: [f32; 4],
    /// Normalized source crop UVs `[u0, v0, u1, v1]` in `0.0..=1.0`.
    pub uv_rect: [f32; 4],
    /// Z-order rendering layer relative to backgrounds and glyphs.
    pub layer: GpuImageLayer,
    /// Fine Z-index ordering within [`Self::layer`] (lower draws first).
    pub z_index: i32,
}

/// Solid axis-aligned filled rectangle (`QuadInstance::kind`).
pub const QUAD_KIND_SOLID_RECT: u32 = 0;
/// Crisp hollow rectangular outline, e.g. unfocused or hollow block cursor (`params[0] = thickness`).
pub const QUAD_KIND_HOLLOW_BORDER: u32 = 1;
/// Single anti-aliased horizontal underline (`params[0] = thickness`).
pub const QUAD_KIND_SINGLE_UNDERLINE: u32 = 2;
/// Double parallel horizontal underline (`params[0] = thickness`).
pub const QUAD_KIND_DOUBLE_UNDERLINE: u32 = 3;
/// Analytic anti-aliased GPU sine-wave curly underline (`params[0] = thickness`, `params[1] = wavelength`).
pub const QUAD_KIND_CURLY_UNDERLINE: u32 = 4;
/// Dotted underline (`params[0] = dot diameter`, `params[1] = period`).
pub const QUAD_KIND_DOTTED_UNDERLINE: u32 = 5;
/// Dashed underline (`params[0] = thickness`, `params[1] = period`, `params[2] = duty`).
pub const QUAD_KIND_DASHED_UNDERLINE: u32 = 6;
/// Smooth anti-aliased rounded pill rectangle (`params[0] = corner radius`, e.g. scrollbar thumb).
pub const QUAD_KIND_ROUNDED_PILL: u32 = 7;

/// Glyph run flag: bold font weight (bit 0).
pub const GLYPH_FLAG_BOLD: u32 = 1 << 0;
/// Glyph run flag: italic slant (bit 1).
pub const GLYPH_FLAG_ITALIC: u32 = 1 << 1;
/// Glyph run flag: faint/dimmed alpha (bit 2).
pub const GLYPH_FLAG_FAINT: u32 = 1 << 2;
/// Glyph run flag: contains wide CJK / emoji / multi-codepoint graphemes (bit 3).
pub const GLYPH_FLAG_WIDE: u32 = 1 << 3;
/// Glyph run flag: glyph re-drawn inverted atop a solid block cursor (bit 4).
pub const GLYPH_FLAG_CURSOR_INVERTED: u32 = 1 << 4;

/// Packed 48-byte GPU instanced quad matching both `QUAD_WGSL` and `QUAD_VERT_GLES3` verbatim.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QuadInstance {
    /// Logical bounds `[x, y, width, height]` in points.
    pub rect: [f32; 4],
    /// Straight sRGB RGBA color `[r, g, b, a]` in `0.0..=1.0`.
    pub color: [f32; 4],
    /// Quad rendering mode (`QUAD_KIND_*`, `0..=7`).
    pub kind: u32,
    /// Kind-specific shader parameters (`[thickness, wavelength_or_period, duty_or_radius]`).
    pub params: [f32; 3],
}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
unsafe impl bytemuck::Zeroable for QuadInstance {}

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
unsafe impl bytemuck::Pod for QuadInstance {}

impl QuadInstance {
    /// Fixed serialized byte size of one `QuadInstance` (48 bytes).
    pub const BYTE_LEN: usize = 48;

    /// Serialize this quad into 48 little-endian bytes matching the `GHFR` wire format and GPU VBO layout.
    pub fn to_le_bytes(&self) -> [u8; Self::BYTE_LEN] {
        let mut out = [0u8; Self::BYTE_LEN];
        out[0..4].copy_from_slice(&self.rect[0].to_le_bytes());
        out[4..8].copy_from_slice(&self.rect[1].to_le_bytes());
        out[8..12].copy_from_slice(&self.rect[2].to_le_bytes());
        out[12..16].copy_from_slice(&self.rect[3].to_le_bytes());
        out[16..20].copy_from_slice(&self.color[0].to_le_bytes());
        out[20..24].copy_from_slice(&self.color[1].to_le_bytes());
        out[24..28].copy_from_slice(&self.color[2].to_le_bytes());
        out[28..32].copy_from_slice(&self.color[3].to_le_bytes());
        out[32..36].copy_from_slice(&self.kind.to_le_bytes());
        out[36..40].copy_from_slice(&self.params[0].to_le_bytes());
        out[40..44].copy_from_slice(&self.params[1].to_le_bytes());
        out[44..48].copy_from_slice(&self.params[2].to_le_bytes());
        out
    }

    /// Deserialize 48 little-endian bytes back into a [`QuadInstance`].
    pub fn from_le_bytes(bytes: [u8; Self::BYTE_LEN]) -> Self {
        let f = |start: usize| -> f32 {
            f32::from_le_bytes([
                bytes[start],
                bytes[start + 1],
                bytes[start + 2],
                bytes[start + 3],
            ])
        };
        let kind = u32::from_le_bytes([bytes[32], bytes[33], bytes[34], bytes[35]]);
        Self {
            rect: [f(0), f(4), f(8), f(12)],
            color: [f(16), f(20), f(24), f(28)],
            kind,
            params: [f(36), f(40), f(44)],
        }
    }
}

/// A styled contiguous text run ready for glyph-atlas expansion on any GPU backend.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuGlyphRun {
    /// Starting 0-based grid column.
    pub col: u16,
    /// Starting 0-based grid row.
    pub row: u16,
    /// Logical origin X in points.
    pub x: f32,
    /// Logical origin Y (top of row) in points.
    pub y: f32,
    /// Straight sRGB RGBA foreground color in `0.0..=1.0`.
    pub color: [f32; 4],
    /// Bitmask of `GLYPH_FLAG_*` style bits.
    pub flags: u32,
    /// UTF-8 text of the run.
    pub text: String,
}

/// Layout and typography metrics used to project a [`TerminalFrame`] into logical GPU coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuMetrics {
    /// Monospace cell advance width in logical points.
    pub cell_width: f32,
    /// Row height in logical points.
    pub line_height: f32,
    /// Monospace font family name.
    pub font_family: String,
    /// Font size in logical points.
    pub font_size: f32,
    /// Inner padding around the cell grid in logical points.
    pub padding: f32,
    /// Total logical viewport width in points.
    pub width: f32,
    /// Total logical viewport height in points.
    pub height: f32,
}

impl Default for GpuMetrics {
    fn default() -> Self {
        Self {
            cell_width: 8.0,
            line_height: 18.0,
            font_family: "monospace".to_string(),
            font_size: 13.0,
            padding: 8.0,
            width: 656.0,
            height: 448.0,
        }
    }
}

/// Interactive overlay state merged onto a [`TerminalFrame`] when compiling a [`GpuScene`].
#[derive(Clone, Copy, Debug)]
pub struct GpuOverlay<'a> {
    /// Whether the terminal surface currently holds keyboard focus.
    pub focused: bool,
    /// Active IME preedit composition string, if any.
    pub composition: Option<&'a str>,
    /// Current cursor blink phase (`true` = visible).
    pub cursor_blink_on: bool,
    /// Resolved terminal color theme (supplies selection & search highlight colors).
    pub theme: &'a TerminalTheme,
    /// Enable OpenType programming ligatures (`liga`/`calt`/`clig`) in GPU text shaping.
    pub ligatures: bool,
    /// Optional hovered link span `(row, start_col, end_col)` to underline.
    pub hovered_link: Option<(u16, u16, u16)>,
    /// Optional custom WGSL post-processing snippet (or `"crt"` preset) attached to the scene.
    pub post_process_wgsl: Option<&'a str>,
}

impl<'a> GpuOverlay<'a> {
    /// Construct a focused default [`GpuOverlay`] with ligatures enabled and no active IME/link/shader.
    pub const fn new(theme: &'a TerminalTheme) -> Self {
        Self {
            focused: true,
            composition: None,
            cursor_blink_on: true,
            theme,
            ligatures: true,
            hovered_link: None,
            post_process_wgsl: None,
        }
    }
}

/// Complete platform-agnostic GPU scene ready for `wgpu`, WebGL 2, GLES 3, or `GHFR` serialization.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuScene {
    /// Monotonic frame revision counter.
    pub revision: u64,
    /// Terminal grid column count.
    pub cols: u16,
    /// Terminal grid row count.
    pub rows: u16,
    /// Logical surface width in points.
    pub width: f32,
    /// Logical surface height in points.
    pub height: f32,
    /// Monospace cell advance width in points.
    pub cell_width: f32,
    /// Row height in points.
    pub line_height: f32,
    /// Inner surface padding in points.
    pub padding: f32,
    /// Background clear color `[r, g, b, a]` in straight sRGB `0.0..=1.0`.
    pub clear_color: [f32; 4],
    /// Batched instanced quads (Pass 1).
    pub quads: Vec<QuadInstance>,
    /// Styled glyph runs expanded against the dual-channel glyph atlas (Pass 2).
    pub glyph_runs: Vec<GpuGlyphRun>,
    /// Enable OpenType ligatures (`liga`/`calt`/`clig`) during Pass 2 text shaping.
    pub ligatures: bool,
    /// Visible Kitty Graphics inline image placements sorted by `(layer, z_index)` (Pass 3).
    pub images: Vec<GpuImagePlacement>,
    /// Decoded straight-alpha RGBA8 textures referenced by [`Self::images`].
    pub image_textures: Vec<GpuImageTexture>,
    /// Optional custom WGSL post-process snippet (or `"crt"` preset) for Pass 4.
    pub post_process_wgsl: Option<String>,
}

impl Default for GpuScene {
    fn default() -> Self {
        Self {
            revision: 0,
            cols: 0,
            rows: 0,
            width: 1.0,
            height: 1.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            quads: Vec::new(),
            glyph_runs: Vec::new(),
            ligatures: true,
            images: Vec::new(),
            image_textures: Vec::new(),
            post_process_wgsl: None,
        }
    }
}

/// Compile a [`TerminalFrame`] into a minimal batched [`GpuScene`] in strictly
/// `O(viewport_rows * cols)` time — never iterating off-screen scrollback!
pub fn build_gpu_scene(
    frame: &TerminalFrame,
    metrics: &GpuMetrics,
    overlay: &GpuOverlay<'_>,
) -> GpuScene {
    let cell_w = metrics.cell_width.max(1.0);
    let line_h = metrics.line_height.max(1.0);
    let pad = metrics.padding.max(0.0);
    let cols = frame.cols;
    let rows = frame.rows;
    let width = metrics
        .width
        .max((cols as f32) * cell_w + pad * 2.0)
        .max(1.0);
    let height = metrics
        .height
        .max((rows as f32) * line_h + pad * 2.0)
        .max(1.0);

    let visible_rows = frame.rows_data.len().min(rows as usize);
    let mut quads = Vec::with_capacity(visible_rows * 3 + 8);
    let mut glyph_runs = Vec::with_capacity(visible_rows * 2 + 2);

    // Layer 1: Batched cell backgrounds + subtle OSC 133 semantic prompt gutter markers
    for (row_idx, row) in frame.rows_data.iter().take(visible_rows).enumerate() {
        let row_y = pad + (row_idx as f32) * line_h;
        if row_y >= height {
            break;
        }
        for bg in &row.bgs {
            if bg.col >= cols || bg.cols == 0 {
                continue;
            }
            let span_cols = bg.cols.min(cols - bg.col);
            quads.push(QuadInstance {
                rect: [
                    pad + (bg.col as f32) * cell_w,
                    row_y,
                    (span_cols as f32) * cell_w,
                    line_h,
                ],
                color: rgb_rgba(bg.color, 1.0),
                kind: QUAD_KIND_SOLID_RECT,
                params: [0.0; 3],
            });
        }

        // Subtle left-margin accent pill for OSC 133 shell prompt rows
        match row.semantic_prompt {
            SemanticPromptKind::Prompt => {
                let gx = (pad - 4.5).max(1.0);
                let gh = (line_h - 4.0).max(2.0);
                quads.push(QuadInstance {
                    rect: [gx, row_y + 2.0, 2.5, gh],
                    color: rgb_rgba(frame.cursor_color, 0.6),
                    kind: QUAD_KIND_ROUNDED_PILL,
                    params: [1.25, 0.0, 0.0],
                });
            }
            SemanticPromptKind::Continuation => {
                let gx = (pad - 4.5).max(1.0);
                let gh = (line_h - 6.0).max(2.0);
                quads.push(QuadInstance {
                    rect: [gx, row_y + 3.0, 2.0, gh],
                    color: rgb_rgba(frame.cursor_color, 0.28),
                    kind: QUAD_KIND_ROUNDED_PILL,
                    params: [1.0, 0.0, 0.0],
                });
            }
            SemanticPromptKind::None => {}
        }
    }

    // Layer 2: Search match highlights (clamped to visible viewport)
    for span in &frame.search_highlights {
        if span.row >= rows || span.start_col >= cols {
            continue;
        }
        let end_col = span.end_col.min(cols - 1);
        if end_col < span.start_col {
            continue;
        }
        let span_cols = (end_col - span.start_col + 1) as f32;
        let color = if span.active {
            rgb_rgba(overlay.theme.search_active_bg, 0.85)
        } else {
            rgb_rgba(overlay.theme.search_match_bg, 0.65)
        };
        quads.push(QuadInstance {
            rect: [
                pad + (span.start_col as f32) * cell_w,
                pad + (span.row as f32) * line_h,
                span_cols * cell_w,
                line_h,
            ],
            color,
            kind: QUAD_KIND_SOLID_RECT,
            params: [0.0; 3],
        });
    }

    // Layer 3: Selection highlights per visible row
    let selection_rgba = rgb_rgba(overlay.theme.selection_bg, 0.72);
    for (row_idx, row) in frame.rows_data.iter().take(visible_rows).enumerate() {
        let Some((start_col, end_col)) = row.selection else {
            continue;
        };
        if start_col >= cols {
            continue;
        }
        let end_col = end_col.min(cols - 1);
        if end_col < start_col {
            continue;
        }
        let row_y = pad + (row_idx as f32) * line_h;
        if row_y >= height {
            break;
        }
        quads.push(QuadInstance {
            rect: [
                pad + (start_col as f32) * cell_w,
                row_y,
                ((end_col - start_col + 1) as f32) * cell_w,
                line_h,
            ],
            color: selection_rgba,
            kind: QUAD_KIND_SOLID_RECT,
            params: [0.0; 3],
        });
    }

    // Layer 4: Text runs + underline / overline / strikethrough quads
    for (row_idx, row) in frame.rows_data.iter().take(visible_rows).enumerate() {
        let row_y = pad + (row_idx as f32) * line_h;
        if row_y >= height {
            break;
        }
        for run in &row.runs {
            if run.col >= cols || run.cols == 0 || run.attrs.invisible {
                continue;
            }
            let span_cols = run.cols.min(cols - run.col);
            let run_x = pad + (run.col as f32) * cell_w;
            let run_w = (span_cols as f32) * cell_w;

            let effective_fg = if run.attrs.inverse {
                run.attrs.bg.unwrap_or(frame.bg)
            } else {
                run.attrs.fg.unwrap_or(frame.fg)
            };
            let alpha = if run.attrs.faint { 0.55 } else { 1.0 };
            let decor_color = rgb_rgba(run.attrs.underline_color.unwrap_or(effective_fg), alpha);

            // Underlines (analytic GPU shaders for all 5 SGR 4:x styles)
            match run.attrs.underline {
                UnderlineKind::None => {}
                UnderlineKind::Single => quads.push(QuadInstance {
                    rect: [run_x, row_y + line_h - 2.5, run_w, 2.0],
                    color: decor_color,
                    kind: QUAD_KIND_SINGLE_UNDERLINE,
                    params: [1.25, 0.0, 0.0],
                }),
                UnderlineKind::Double => quads.push(QuadInstance {
                    rect: [run_x, row_y + line_h - 3.6, run_w, 3.6],
                    color: decor_color,
                    kind: QUAD_KIND_DOUBLE_UNDERLINE,
                    params: [1.0, 0.0, 0.0],
                }),
                UnderlineKind::Curly => quads.push(QuadInstance {
                    rect: [run_x, row_y + line_h - 4.0, run_w, 4.0],
                    color: decor_color,
                    kind: QUAD_KIND_CURLY_UNDERLINE,
                    params: [1.2, (cell_w * 0.85).clamp(5.0, 10.0), 0.0],
                }),
                UnderlineKind::Dotted => quads.push(QuadInstance {
                    rect: [run_x, row_y + line_h - 3.0, run_w, 2.6],
                    color: decor_color,
                    kind: QUAD_KIND_DOTTED_UNDERLINE,
                    params: [1.4, 3.5, 0.0],
                }),
                UnderlineKind::Dashed => quads.push(QuadInstance {
                    rect: [run_x, row_y + line_h - 3.0, run_w, 2.6],
                    color: decor_color,
                    kind: QUAD_KIND_DASHED_UNDERLINE,
                    params: [1.25, 6.0, 0.58],
                }),
            }

            if run.attrs.overline {
                quads.push(QuadInstance {
                    rect: [run_x, row_y + 0.5, run_w, 1.2],
                    color: rgb_rgba(effective_fg, alpha),
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0; 3],
                });
            }

            if run.attrs.strikethrough {
                quads.push(QuadInstance {
                    rect: [run_x, row_y + line_h * 0.5 - 0.6, run_w, 1.2],
                    color: rgb_rgba(effective_fg, alpha),
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0; 3],
                });
            }

            if !run.text.is_empty() && run.text.chars().any(|c| c != ' ') {
                let mut flags = 0u32;
                if run.attrs.bold {
                    flags |= GLYPH_FLAG_BOLD;
                }
                if run.attrs.italic {
                    flags |= GLYPH_FLAG_ITALIC;
                }
                if run.attrs.faint {
                    flags |= GLYPH_FLAG_FAINT;
                }
                if run.has_wide {
                    flags |= GLYPH_FLAG_WIDE;
                }
                glyph_runs.push(GpuGlyphRun {
                    col: run.col,
                    row: row_idx as u16,
                    x: run_x,
                    y: row_y,
                    color: rgb_rgba(effective_fg, 1.0),
                    flags,
                    text: run.text.clone(),
                });
            }
        }
    }

    // Layer 4b: Hovered OSC 8 / auto-detected link underline
    if let Some((link_row, start_col, end_col)) = overlay.hovered_link
        && link_row < rows
        && start_col < cols
    {
        let clamped_end = end_col.min(cols - 1);
        if clamped_end >= start_col {
            let lx = pad + (start_col as f32) * cell_w;
            let ly = pad + (link_row as f32) * line_h + line_h - 2.2;
            let lw = ((clamped_end - start_col + 1) as f32) * cell_w;
            quads.push(QuadInstance {
                rect: [lx, ly, lw, 2.0],
                color: rgb_rgba(frame.cursor_color, 0.95),
                kind: QUAD_KIND_SINGLE_UNDERLINE,
                params: [1.35, 0.0, 0.0],
            });
        }
    }

    // Layer 5: Cursor (hidden while IME composition is active or blink is off)
    let has_composition = overlay.composition.is_some_and(|s| !s.is_empty());
    let cursor = frame.cursor;
    let cursor_visible = !has_composition
        && cursor.visible
        && cursor.in_viewport
        && cursor.row < rows
        && cursor.col < cols
        && !(cursor.blinking && !overlay.cursor_blink_on && overlay.focused);

    if cursor_visible {
        let (cursor_col, cursor_cells) = if cursor.at_wide_tail && cursor.col > 0 {
            (cursor.col - 1, 2u16.min(cols - (cursor.col - 1)))
        } else {
            (cursor.col, 1u16)
        };
        let cx = pad + (cursor_col as f32) * cell_w;
        let cy = pad + (cursor.row as f32) * line_h;
        let cw = (cursor_cells as f32) * cell_w;
        let cursor_rgba = rgb_rgba(frame.cursor_color, 1.0);

        let effective_style = if !overlay.focused {
            GhosttyCursorStyle::Hollow
        } else {
            cursor.style
        };

        match effective_style {
            GhosttyCursorStyle::Block => {
                quads.push(QuadInstance {
                    rect: [cx, cy, cw, line_h],
                    color: cursor_rgba,
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0; 3],
                });
                // Re-draw character directly beneath block cursor in inverted background color
                if let Some((ch, flags)) = char_at_cell(frame, cursor.row as usize, cursor_col)
                    && ch != ' '
                {
                    glyph_runs.push(GpuGlyphRun {
                        col: cursor_col,
                        row: cursor.row,
                        x: cx,
                        y: cy,
                        color: rgb_rgba(frame.bg, 1.0),
                        flags: flags | GLYPH_FLAG_CURSOR_INVERTED,
                        text: ch.to_string(),
                    });
                }
            }
            GhosttyCursorStyle::Hollow => {
                quads.push(QuadInstance {
                    rect: [cx, cy, cw, line_h],
                    color: cursor_rgba,
                    kind: QUAD_KIND_HOLLOW_BORDER,
                    params: [1.5, 0.0, 0.0],
                });
            }
            GhosttyCursorStyle::Bar => {
                quads.push(QuadInstance {
                    rect: [cx, cy, 2.0, line_h],
                    color: cursor_rgba,
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0; 3],
                });
            }
            GhosttyCursorStyle::Underline => {
                quads.push(QuadInstance {
                    rect: [cx, cy + line_h - 2.0, cw, 2.0],
                    color: cursor_rgba,
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0; 3],
                });
            }
        }
    }

    // Layer 6: IME composition preedit overlay at cursor
    if let Some(preedit) = overlay.composition
        && !preedit.is_empty()
        && rows > 0
        && cols > 0
    {
        let crow = cursor.row.min(rows - 1);
        let ccol = cursor.col.min(cols - 1);
        let preedit_cells = UnicodeWidthStr::width(preedit).max(1) as f32;
        let px = pad + (ccol as f32) * cell_w;
        let py = pad + (crow as f32) * line_h;
        let pw = (preedit_cells * cell_w).min((width - px - pad).max(cell_w));

        quads.push(QuadInstance {
            rect: [px, py, pw, line_h],
            color: rgb_rgba(frame.bg, 1.0),
            kind: QUAD_KIND_SOLID_RECT,
            params: [0.0; 3],
        });
        quads.push(QuadInstance {
            rect: [px, py + line_h - 2.0, pw, 2.0],
            color: rgb_rgba(frame.cursor_color, 1.0),
            kind: QUAD_KIND_SINGLE_UNDERLINE,
            params: [1.5, 0.0, 0.0],
        });
        let has_wide = preedit
            .chars()
            .any(|c| UnicodeWidthChar::width(c).unwrap_or(1) > 1);
        glyph_runs.push(GpuGlyphRun {
            col: ccol,
            row: crow,
            x: px,
            y: py,
            color: rgb_rgba(frame.fg, 1.0),
            flags: if has_wide { GLYPH_FLAG_WIDE } else { 0 },
            text: preedit.to_owned(),
        });
    }

    // Layer 7: Subtle rounded scrollbar thumb pill when scrolled up in history
    if frame.scrollbar.total > frame.scrollbar.len && !frame.scrollbar.at_bottom() {
        let track_top = pad.max(4.0);
        let track_h = (height - track_top * 2.0).max(24.0);
        let total = frame.scrollbar.total as f32;
        let len = frame.scrollbar.len as f32;
        let offset = frame
            .scrollbar
            .offset
            .min(frame.scrollbar.total - frame.scrollbar.len) as f32;
        let thumb_h = ((len / total) * track_h).clamp(24.0, track_h);
        let max_scroll = (total - len).max(1.0);
        let thumb_y = track_top + (offset / max_scroll) * (track_h - thumb_h);
        let thumb_w = 5.0;
        let thumb_x = (width - thumb_w - 3.0).max(0.0);

        quads.push(QuadInstance {
            rect: [thumb_x, thumb_y, thumb_w, thumb_h],
            color: rgb_rgba(frame.fg, 0.38),
            kind: QUAD_KIND_ROUNDED_PILL,
            params: [thumb_w * 0.5, 0.0, 0.0],
        });
    }

    // Layer 8: Kitty Graphics inline image textures & Z-ordered placements
    let mut image_textures = Vec::with_capacity(frame.image_textures.len());
    for tex in &frame.image_textures {
        let expected = (tex.width as usize)
            .checked_mul(tex.height as usize)
            .and_then(|px| px.checked_mul(4));
        if tex.width > 0 && tex.height > 0 && expected == Some(tex.rgba.len()) {
            image_textures.push(GpuImageTexture {
                id: tex.id,
                generation: tex.generation,
                width: tex.width,
                height: tex.height,
                rgba: Arc::clone(&tex.rgba),
            });
        }
    }

    let mut images = Vec::with_capacity(frame.images.len());
    for p in &frame.images {
        let Some(tex) = image_textures
            .iter()
            .find(|t| t.id == p.image_id && t.generation == p.image_generation)
        else {
            continue;
        };

        let dst_x = pad + (p.viewport_col as f32) * cell_w + (p.cell_offset_x as f32);
        let dst_y = pad + (p.viewport_row as f32) * line_h + (p.cell_offset_y as f32);
        let dst_w = if p.pixel_width > 0 {
            p.pixel_width as f32
        } else {
            (p.grid_cols.max(1) as f32) * cell_w
        };
        let dst_h = if p.pixel_height > 0 {
            p.pixel_height as f32
        } else {
            (p.grid_rows.max(1) as f32) * line_h
        };
        if dst_w <= 0.0 || dst_h <= 0.0 {
            continue;
        }
        // Cull placements completely outside the logical viewport
        if dst_x + dst_w <= 0.0 || dst_y + dst_h <= 0.0 || dst_x >= width || dst_y >= height {
            continue;
        }

        let tw = (tex.width as f32).max(1.0);
        let th = (tex.height as f32).max(1.0);
        let sx = (p.source_x as f32).clamp(0.0, tw);
        let sy = (p.source_y as f32).clamp(0.0, th);
        let sw = if p.source_width > 0 {
            (p.source_width as f32).min(tw - sx)
        } else {
            tw - sx
        };
        let sh = if p.source_height > 0 {
            (p.source_height as f32).min(th - sy)
        } else {
            th - sy
        };
        if sw <= 0.0 || sh <= 0.0 {
            continue;
        }

        let uv_rect = [sx / tw, sy / th, (sx + sw) / tw, (sy + sh) / th];
        images.push(GpuImagePlacement {
            image_id: p.image_id,
            image_generation: p.image_generation,
            rect: [dst_x, dst_y, dst_w, dst_h],
            uv_rect,
            layer: p.layer.into(),
            z_index: p.z,
        });
    }
    images.sort_by_key(|img| (img.layer, img.z_index));

    let post_process_wgsl = overlay
        .post_process_wgsl
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    GpuScene {
        revision: frame.revision,
        cols,
        rows,
        width,
        height,
        cell_width: cell_w,
        line_height: line_h,
        padding: pad,
        clear_color: rgb_rgba(frame.bg, 1.0),
        quads,
        glyph_runs,
        ligatures: overlay.ligatures,
        images,
        image_textures,
        post_process_wgsl,
    }
}

/// Convenience helper compiling a [`TerminalFrame`] with default 8×18 logical metrics and a
/// focused overlay — used by headless `GhosttySession::gpu_packet()`.
pub fn build_default_gpu_scene(frame: &TerminalFrame, theme: &TerminalTheme) -> GpuScene {
    let cell_w = 8.0;
    let line_h = 18.0;
    let pad = 8.0;
    let metrics = GpuMetrics {
        cell_width: cell_w,
        line_height: line_h,
        font_family: "monospace".to_string(),
        font_size: 13.0,
        padding: pad,
        width: (frame.cols as f32) * cell_w + pad * 2.0,
        height: (frame.rows as f32) * line_h + pad * 2.0,
    };
    let overlay = GpuOverlay::new(theme);
    build_gpu_scene(frame, &metrics, &overlay)
}

#[inline]
fn rgb_rgba(rgb: Rgb, alpha: f32) -> [f32; 4] {
    [
        (rgb.0 as f32) / 255.0,
        (rgb.1 as f32) / 255.0,
        (rgb.2 as f32) / 255.0,
        alpha.clamp(0.0, 1.0),
    ]
}

fn char_at_cell(frame: &TerminalFrame, row_idx: usize, target_col: u16) -> Option<(char, u32)> {
    let row = frame.rows_data.get(row_idx)?;
    for run in &row.runs {
        if run.attrs.invisible
            || target_col < run.col
            || target_col >= run.col.saturating_add(run.cols)
        {
            continue;
        }
        let mut col = run.col;
        for ch in run.text.chars() {
            let w = UnicodeWidthChar::width(ch).unwrap_or(1).max(1) as u16;
            if target_col >= col && target_col < col.saturating_add(w) {
                let mut flags = 0u32;
                if run.attrs.bold {
                    flags |= GLYPH_FLAG_BOLD;
                }
                if run.attrs.italic {
                    flags |= GLYPH_FLAG_ITALIC;
                }
                if w > 1 {
                    flags |= GLYPH_FLAG_WIDE;
                }
                return Some((ch, flags));
            }
            col = col.saturating_add(w);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::engine::{
        BgSpan, CellAttrs, FrameCursor, FrameImageData, FrameImagePlacement, FrameRow, FrameRun,
        HighlightSpan, ScrollbarInfo,
    };
    use crate::theme::TerminalThemeName;

    #[test]
    fn renderer_mode_prop_enum_names() {
        use nsh_core::element::PropEnum;
        assert_eq!(TerminalRendererMode::Auto.js_name(), "auto");
        assert_eq!(TerminalRendererMode::Gpu.js_name(), "gpu");
        assert_eq!(TerminalRendererMode::Canvas.js_name(), "canvas");
    }

    #[test]
    fn quad_instance_size_and_le_roundtrip() {
        assert_eq!(std::mem::size_of::<QuadInstance>(), QuadInstance::BYTE_LEN);
        let q = QuadInstance {
            rect: [12.5, 24.0, 96.25, 4.0],
            color: [0.9, 0.2, 0.3, 0.85],
            kind: QUAD_KIND_CURLY_UNDERLINE,
            params: [1.2, 6.5, 0.0],
        };
        let bytes = q.to_le_bytes();
        assert_eq!(QuadInstance::from_le_bytes(bytes), q);
    }

    #[test]
    fn build_gpu_scene_emits_all_layers_images_prompts_and_hover_links() {
        let theme = TerminalTheme::from_name(TerminalThemeName::TokyoNight, true);
        let row0 = Arc::new(FrameRow {
            id: [1, 0],
            wrapped: false,
            selection: Some((0, 4)),
            semantic_prompt: SemanticPromptKind::Prompt,
            bgs: vec![BgSpan {
                col: 0,
                cols: 5,
                color: Rgb(40, 80, 120),
            }],
            runs: vec![
                FrameRun {
                    col: 0,
                    cols: 5,
                    text: "Hello".to_string(),
                    attrs: CellAttrs {
                        fg: Some(Rgb(255, 255, 255)),
                        underline: UnderlineKind::Curly,
                        underline_color: Some(Rgb(255, 64, 64)),
                        bold: true,
                        strikethrough: true,
                        overline: true,
                        ..Default::default()
                    },
                    has_wide: false,
                },
                FrameRun {
                    col: 6,
                    cols: 4,
                    text: "中文".to_string(),
                    attrs: CellAttrs {
                        underline: UnderlineKind::Double,
                        ..Default::default()
                    },
                    has_wide: true,
                },
            ],
        });

        let rgba: Arc<[u8]> = Arc::from(vec![
            255u8, 0, 128, 255, 0, 255, 128, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ]);
        let frame = TerminalFrame {
            cols: 40,
            rows: 4,
            revision: 9,
            fg: theme.foreground,
            bg: theme.background,
            cursor_color: theme.cursor,
            rows_data: vec![row0],
            cursor: FrameCursor {
                col: 0,
                row: 0,
                visible: true,
                in_viewport: true,
                blinking: false,
                style: GhosttyCursorStyle::Block,
                at_wide_tail: false,
            },
            scrollbar: ScrollbarInfo {
                total: 500,
                offset: 100,
                len: 4,
            },
            search_highlights: vec![HighlightSpan {
                row: 0,
                start_col: 0,
                end_col: 4,
                active: true,
            }],
            images: vec![
                FrameImagePlacement {
                    image_id: 7,
                    image_generation: 1,
                    placement_id: 2,
                    layer: ImageLayerKind::AboveText,
                    z: 5,
                    viewport_col: 12,
                    viewport_row: 0,
                    grid_cols: 4,
                    grid_rows: 2,
                    cell_offset_x: 0,
                    cell_offset_y: 0,
                    pixel_width: 0,
                    pixel_height: 0,
                    source_x: 0,
                    source_y: 0,
                    source_width: 2,
                    source_height: 2,
                },
                FrameImagePlacement {
                    image_id: 7,
                    image_generation: 1,
                    placement_id: 1,
                    layer: ImageLayerKind::BelowBackground,
                    z: -10,
                    viewport_col: 2,
                    viewport_row: 0,
                    grid_cols: 2,
                    grid_rows: 1,
                    cell_offset_x: 0,
                    cell_offset_y: 0,
                    pixel_width: 16,
                    pixel_height: 18,
                    source_x: 0,
                    source_y: 0,
                    source_width: 0,
                    source_height: 0,
                },
            ],
            image_textures: vec![FrameImageData {
                id: 7,
                generation: 1,
                width: 2,
                height: 2,
                rgba,
            }],
        };

        let metrics = GpuMetrics {
            cell_width: 8.0,
            line_height: 18.0,
            font_family: "Menlo".to_string(),
            font_size: 13.0,
            padding: 8.0,
            width: 336.0,
            height: 88.0,
        };
        let overlay = GpuOverlay {
            hovered_link: Some((0, 0, 4)),
            post_process_wgsl: Some("crt"),
            ..GpuOverlay::new(&theme)
        };

        let scene = build_gpu_scene(&frame, &metrics, &overlay);
        assert_eq!(scene.revision, 9);
        assert!(scene.ligatures);
        assert_eq!(scene.post_process_wgsl.as_deref(), Some("crt"));
        assert_eq!(scene.image_textures.len(), 1);
        assert_eq!(scene.images.len(), 2);
        // Sorted by (layer, z_index): BelowBackground before AboveText
        assert_eq!(scene.images[0].layer, GpuImageLayer::BelowBackground);
        assert_eq!(scene.images[1].layer, GpuImageLayer::AboveText);
        assert!(
            scene
                .quads
                .iter()
                .any(|q| q.kind == QUAD_KIND_CURLY_UNDERLINE)
        );
        assert!(
            scene
                .quads
                .iter()
                .any(|q| q.kind == QUAD_KIND_DOUBLE_UNDERLINE)
        );
        assert!(
            scene
                .quads
                .iter()
                .any(|q| q.kind == QUAD_KIND_SINGLE_UNDERLINE)
        );
        // Both prompt gutter pill + scrollbar pill present
        assert!(
            scene
                .quads
                .iter()
                .filter(|q| q.kind == QUAD_KIND_ROUNDED_PILL)
                .count()
                >= 2
        );
        // Inverted glyph re-drawn atop block cursor at (0,0)
        assert!(
            scene
                .glyph_runs
                .iter()
                .any(|g| (g.flags & GLYPH_FLAG_CURSOR_INVERTED) != 0 && g.text == "H")
        );

        // Unfocused switches cursor to hollow border
        let unfocused = build_gpu_scene(
            &frame,
            &metrics,
            &GpuOverlay {
                focused: false,
                ..GpuOverlay::new(&theme)
            },
        );
        assert!(
            unfocused
                .quads
                .iter()
                .any(|q| q.kind == QUAD_KIND_HOLLOW_BORDER)
        );

        // Active IME composition hides cursor and emits preedit text + underline
        let ime = build_gpu_scene(
            &frame,
            &metrics,
            &GpuOverlay {
                composition: Some("你好"),
                ..GpuOverlay::new(&theme)
            },
        );
        assert!(ime.glyph_runs.iter().any(|g| g.text == "你好"));
        assert!(
            ime.quads
                .iter()
                .any(|q| q.kind == QUAD_KIND_SINGLE_UNDERLINE)
        );
    }

    #[test]
    fn ultra_long_buffer_scene_strictly_bounded_to_viewport_rows() {
        let theme = TerminalTheme::default();
        let make_row = |i: u64| {
            Arc::new(FrameRow {
                id: [i, 0],
                wrapped: true,
                selection: None,
                semantic_prompt: SemanticPromptKind::None,
                bgs: vec![BgSpan {
                    col: 0,
                    cols: 80,
                    color: Rgb(30, 40, 50),
                }],
                runs: vec![FrameRun {
                    col: 0,
                    cols: 80,
                    text: "X".repeat(80),
                    attrs: CellAttrs::default(),
                    has_wide: false,
                }],
            })
        };
        let frame = TerminalFrame {
            cols: 80,
            rows: 24,
            revision: 1,
            fg: theme.foreground,
            bg: theme.background,
            cursor_color: theme.cursor,
            rows_data: (0..200).map(make_row).collect(),
            cursor: FrameCursor::default(),
            scrollbar: ScrollbarInfo {
                total: 50_000,
                offset: 25_000,
                len: 24,
            },
            search_highlights: vec![],
            images: vec![],
            image_textures: vec![],
        };
        let scene = build_default_gpu_scene(&frame, &theme);
        assert_eq!(scene.glyph_runs.len(), 24);
        // 24 row bgs + 1 scrollbar pill
        assert_eq!(scene.quads.len(), 25);
    }
}
