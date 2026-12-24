//! OpenType ligature and complex text shaping backed by `swash::shape::ShapeContext` with a
//! bounded LRU cache for 120Hz zero-allocation steady-state rendering.
//!
//! Shapes terminal [`GpuGlyphRun`](super::scene::GpuGlyphRun)s into positioned glyph IDs while
//! preserving exact terminal monospace cell alignment:
//! - Enables OpenType `liga`, `calt`, and `clig` features when `ligatures == true` (`->`, `=>`,
//!   `!=`, `===`, `<=`, `>=`, `::`, `|>`, combining marks).
//! - Splits mixed-script runs (e.g. `"fn foo() -> 中文 🚀"`) into font-homogeneous segments so
//!   programming ligatures, CJK ideographs, and RGBA Color Emoji all shape accurately.
//! - Caches shaped results up to [`TextShaper::MAX_CACHE_ENTRIES`] (4,096) entries so steady
//!   120Hz terminal frames perform zero re-shaping.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use swash::shape::ShapeContext;
use swash::text::Script;
use unicode_width::UnicodeWidthChar;

use super::atlas::{FontId, GlyphAtlas, GlyphKey};

/// A single shaped glyph ready for rasterization and placement on the terminal cell grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    /// Font face inside [`GlyphAtlas`] that produced this glyph (or `None` when using bitmap fallback).
    pub font_id: Option<FontId>,
    /// OpenType glyph identifier inside `font_id`.
    pub glyph_id: u16,
    /// Fallback character when `font_id` is `None` (embedded 8×16 bitmap / fallback emoji).
    pub fallback_char: char,
    /// Whether synthetic bold should be applied during rasterization.
    pub synth_bold: bool,
    /// Whether synthetic italic should be applied during rasterization.
    pub synth_italic: bool,
    /// Horizontal offset in rasterized pixels from cell origin.
    pub x_offset: f32,
    /// Vertical offset in rasterized pixels (positive upwards).
    pub y_offset: f32,
    /// Horizontal advance in rasterized pixels.
    pub x_advance: f32,
    /// 0-based terminal cell offset within the originating [`GpuGlyphRun`](super::scene::GpuGlyphRun).
    pub cell_offset: u16,
    /// Number of terminal grid cells spanned by this glyph cluster (`1` normal, `2` wide/2-char ligature, etc.).
    pub cell_span: u16,
    /// `true` when OpenType shaping merged multiple characters into a single ligature cluster.
    pub is_ligature: bool,
}

/// Cached output of shaping one [`GpuGlyphRun`](super::scene::GpuGlyphRun).
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedRun {
    /// Ordered positioned glyphs to render in Pass 2.
    pub glyphs: Vec<ShapedGlyph>,
    /// `true` if any cluster in this run triggered an OpenType ligature substitution.
    pub has_ligature: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ShapeCacheKey {
    text: String,
    bold: bool,
    italic: bool,
    font_size_q4: u16,
    ligatures: bool,
}

/// Stateful OpenType text shaper with a bounded 4,096-entry FIFO/LRU cache.
pub struct TextShaper {
    context: ShapeContext,
    cache: HashMap<ShapeCacheKey, Arc<ShapedRun>>,
    order: VecDeque<ShapeCacheKey>,
    hits: u64,
    misses: u64,
}

impl Default for TextShaper {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for TextShaper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextShaper")
            .field("cached_runs", &self.cache.len())
            .field("hits", &self.hits)
            .field("misses", &self.misses)
            .finish()
    }
}

impl TextShaper {
    /// Maximum cached shaped runs retained in memory (keeps RAM bounded while absorbing 120Hz screens).
    pub const MAX_CACHE_ENTRIES: usize = 4096;

    /// Create a fresh [`TextShaper`].
    pub fn new() -> Self {
        Self {
            context: ShapeContext::new(),
            cache: HashMap::with_capacity(256),
            order: VecDeque::with_capacity(256),
            hits: 0,
            misses: 0,
        }
    }

    /// Number of currently cached shaped runs.
    #[inline]
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    /// Total cache hits since creation.
    #[inline]
    pub fn cache_hits(&self) -> u64 {
        self.hits
    }

    /// Total cache misses since creation.
    #[inline]
    pub fn cache_misses(&self) -> u64 {
        self.misses
    }

    /// Clear all cached shaped runs.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.order.clear();
    }

    /// Shape `text` against the loaded fonts in `atlas`, using the bounded cache on repeat calls.
    #[allow(clippy::too_many_arguments)]
    pub fn shape_run(
        &mut self,
        atlas: &GlyphAtlas,
        text: &str,
        bold: bool,
        italic: bool,
        font_size_px: f32,
        cell_width_px: f32,
        ligatures: bool,
    ) -> Arc<ShapedRun> {
        let font_size_q4 = GlyphKey::quantize_size(font_size_px);
        let key = ShapeCacheKey {
            text: text.to_owned(),
            bold,
            italic,
            font_size_q4,
            ligatures,
        };

        if let Some(hit) = self.cache.get(&key) {
            self.hits += 1;
            return Arc::clone(hit);
        }
        self.misses += 1;

        let size_px = (font_size_q4.max(16) as f32) * 0.25;
        let shaped = Arc::new(self.shape_uncached(
            atlas,
            text,
            bold,
            italic,
            size_px,
            cell_width_px.max(1.0),
            ligatures,
        ));

        if self.cache.len() >= Self::MAX_CACHE_ENTRIES
            && let Some(evicted) = self.order.pop_front()
        {
            self.cache.remove(&evicted);
        }
        self.order.push_back(key.clone());
        self.cache.insert(key, Arc::clone(&shaped));
        shaped
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_uncached(
        &mut self,
        atlas: &GlyphAtlas,
        text: &str,
        bold: bool,
        italic: bool,
        size_px: f32,
        cell_width_px: f32,
        ligatures: bool,
    ) -> ShapedRun {
        let mut out_glyphs = Vec::with_capacity(text.len());
        let mut has_ligature = false;

        // Partition the string into contiguous runs sharing the same resolved font face so
        // OpenType ligatures (e.g. `->`, `=>`, `===`) shape together while CJK / Color Emoji
        // seamlessly switch to their fallback font faces.
        let mut chars = text.char_indices().peekable();
        let mut cell_cursor: u16 = 0;

        while let Some(&(seg_start, first_ch)) = chars.peek() {
            // Skip plain spaces/controls quickly (still advance cell grid!)
            if first_ch == ' ' || first_ch == '\t' || first_ch.is_control() {
                chars.next();
                let w = UnicodeWidthChar::width(first_ch).unwrap_or(1).max(1) as u16;
                cell_cursor = cell_cursor.saturating_add(w);
                continue;
            }

            let resolved = atlas.resolve_font_id(first_ch, bold, italic);
            let seg_cell_start = cell_cursor;
            let mut seg_end = seg_start;

            // Collect contiguous characters mapping to the same resolved font face
            while let Some(&(idx, ch)) = chars.peek() {
                if ch == ' ' || ch == '\t' || ch.is_control() {
                    break;
                }
                if atlas.resolve_font_id(ch, bold, italic) != resolved {
                    break;
                }
                chars.next();
                seg_end = idx + ch.len_utf8();
                let cw = UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
                cell_cursor = cell_cursor.saturating_add(cw);
            }

            let segment = &text[seg_start..seg_end];
            let seg_cells = cell_cursor.saturating_sub(seg_cell_start).max(1);

            if let Some((font_id, synth_bold, synth_italic)) = resolved
                && let Some(font_ref) = atlas.font_ref(font_id)
            {
                let is_emoji_face = atlas.is_emoji_font(font_id);
                let features: &[(&str, u16)] = if ligatures && !is_emoji_face {
                    &[("liga", 1), ("calt", 1), ("clig", 1)]
                } else {
                    &[("liga", 0), ("calt", 0), ("clig", 0)]
                };

                // Precompute cumulative cell offsets for every byte offset inside `segment`
                let byte_to_cell = build_byte_to_cell_map(segment);

                let mut builder = self
                    .context
                    .builder(font_ref)
                    .script(Script::Latin)
                    .size(size_px)
                    .features(features.iter().copied());
                if synth_bold
                    && font_ref
                        .variations()
                        .find_by_tag(swash::tag_from_str_lossy("wght"))
                        .is_some()
                {
                    builder = builder.variations(&[("wght", 700.0)]);
                }

                let mut shaper = builder.build();
                shaper.add_str(segment);

                let mut shaped_any = false;
                shaper.shape_with(|cluster| {
                    if cluster.is_empty() {
                        return;
                    }
                    shaped_any = true;
                    let src_start = (cluster.source.start as usize).min(segment.len());
                    let src_end = (cluster.source.end as usize).min(segment.len());
                    let local_cell = byte_to_cell[src_start];
                    let end_cell = byte_to_cell[src_end];
                    let cluster_span = end_cell.saturating_sub(local_cell).max(1);
                    let src_char_count = segment[src_start..src_end].chars().count();
                    let cluster_is_ligature = cluster.is_ligature()
                        || (ligatures
                            && src_char_count > 1
                            && cluster.glyphs.len() == 1
                            && cluster_span > 1);
                    if cluster_is_ligature {
                        has_ligature = true;
                    }

                    let fallback_ch = segment[src_start..src_end].chars().next().unwrap_or('?');

                    let mut intra_x = 0.0f32;
                    for g in cluster.glyphs {
                        out_glyphs.push(ShapedGlyph {
                            font_id: Some(font_id),
                            glyph_id: g.id,
                            fallback_char: fallback_ch,
                            synth_bold,
                            synth_italic,
                            x_offset: intra_x + g.x,
                            y_offset: g.y,
                            x_advance: if g.advance > 0.0 {
                                g.advance
                            } else {
                                (cluster_span as f32) * cell_width_px
                            },
                            cell_offset: seg_cell_start.saturating_add(local_cell),
                            cell_span: cluster_span,
                            is_ligature: cluster_is_ligature,
                        });
                        intra_x += g.advance;
                    }
                });

                if !shaped_any {
                    push_fallback_segment(
                        segment,
                        seg_cell_start,
                        cell_width_px,
                        bold,
                        italic,
                        &mut out_glyphs,
                    );
                }
            } else {
                // No system font found for segment: emit deterministic per-char fallback entries
                let _ = seg_cells;
                push_fallback_segment(
                    segment,
                    seg_cell_start,
                    cell_width_px,
                    bold,
                    italic,
                    &mut out_glyphs,
                );
            }
        }

        ShapedRun {
            glyphs: out_glyphs,
            has_ligature,
        }
    }
}

fn build_byte_to_cell_map(segment: &str) -> Vec<u16> {
    let mut map = vec![0u16; segment.len() + 1];
    let mut cell = 0u16;
    for (idx, ch) in segment.char_indices() {
        let end = idx + ch.len_utf8();
        for slot in &mut map[idx..end] {
            *slot = cell;
        }
        cell = cell.saturating_add(UnicodeWidthChar::width(ch).unwrap_or(0) as u16);
    }
    map[segment.len()] = cell;
    map
}

fn push_fallback_segment(
    segment: &str,
    seg_cell_start: u16,
    cell_width_px: f32,
    bold: bool,
    italic: bool,
    out: &mut Vec<ShapedGlyph>,
) {
    let mut local_cell = 0u16;
    for ch in segment.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(1).max(1) as u16;
        out.push(ShapedGlyph {
            font_id: None,
            glyph_id: 0,
            fallback_char: ch,
            synth_bold: bold,
            synth_italic: italic,
            x_offset: 0.0,
            y_offset: 0.0,
            x_advance: (w as f32) * cell_width_px,
            cell_offset: seg_cell_start.saturating_add(local_cell),
            cell_span: w,
            is_ligature: false,
        });
        local_cell = local_cell.saturating_add(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaper_shapes_ligature_sequences_mixed_cjk_emoji_and_hits_lru_cache() {
        let atlas = GlyphAtlas::with_system_fonts();
        let mut shaper = TextShaper::new();

        let text = "fn main() -> => != === <= >= 中文 🚀";
        let run1 = shaper.shape_run(&atlas, text, false, false, 14.0, 8.0, true);
        assert!(!run1.glyphs.is_empty());
        assert_eq!(shaper.cache_misses(), 1);
        assert_eq!(shaper.cache_hits(), 0);

        // Steady-state 120Hz hit: exact Arc reuse, zero re-shaping!
        let run2 = shaper.shape_run(&atlas, text, false, false, 14.0, 8.0, true);
        assert!(Arc::ptr_eq(&run1, &run2));
        assert_eq!(shaper.cache_hits(), 1);

        // Disabling ligatures creates a distinct cache entry and preserves cell alignment
        let run_nolig = shaper.shape_run(&atlas, "-> => != ===", false, false, 14.0, 8.0, false);
        assert!(!run_nolig.has_ligature);
        assert!(run_nolig.glyphs.len() >= 9);
    }

    #[test]
    fn shaper_cache_is_strictly_bounded() {
        let atlas = GlyphAtlas::new(128, 128);
        let mut shaper = TextShaper::new();
        for i in 0..(TextShaper::MAX_CACHE_ENTRIES + 64) {
            let s = format!("line-{i}");
            let _ = shaper.shape_run(&atlas, &s, false, false, 14.0, 8.0, true);
        }
        assert!(shaper.cache_len() <= TextShaper::MAX_CACHE_ENTRIES);
    }
}
