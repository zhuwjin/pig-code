//! Dual-channel CPU-side shelf-packed 2D glyph texture atlas for GPU terminal rendering.
//!
//! Maintains two synchronized shelf-packed textures:
//! 1. **Monochrome Alpha Atlas (`R8Unorm`)**: crisp anti-aliased text, CJK, box-drawing, and
//!    OpenType ligature glyphs tinted by foreground color in `GLYPH_WGSL`.
//! 2. **Color Emoji Atlas (`Rgba8Unorm`)**: full-color RGBA emoji (`🎨🚀🔥`, COLRv0/v1, Apple
//!    `sbix`, HarmonyOS `HMOSColorEmojiCompat`, Noto Color Emoji) rendered untinted!
//!
//! Includes a fast curated HarmonyOS / Android `/system/fonts/` loader (`< 5 ms` startup) plus an
//! embedded crisp 8×16 monochrome + colorful emoji fallback so fontless headless containers NEVER
//! panic and ALWAYS produce legible pixels.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

#[cfg(not(any(target_env = "ohos", target_os = "android")))]
use fontdb::{Database, Family, Query, Style, Weight};
use swash::FontRef;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Format, Transform, Vector};

/// Compact handle identifying one loaded font face inside [`GlyphAtlas`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontId(pub u16);

/// Cache lookup key for a character-rasterized glyph in [`GlyphAtlas`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    /// Unicode scalar value to rasterize.
    pub ch: char,
    /// Bold weight flag.
    pub bold: bool,
    /// Italic style flag.
    pub italic: bool,
    /// Font size in logical pixels quantized in quarter-pixel steps (`round(px * 4.0)`).
    pub font_size_q4: u16,
}

impl GlyphKey {
    /// Quantize a floating-point pixel font size into quarter-pixel units (`q4`).
    #[inline]
    pub fn quantize_size(px: f32) -> u16 {
        (px.clamp(4.0, 256.0) * 4.0).round() as u16
    }

    /// Construct a [`GlyphKey`] from a character, style flags, and pixel font size.
    #[inline]
    pub fn new(ch: char, bold: bool, italic: bool, font_size_px: f32) -> Self {
        Self {
            ch,
            bold,
            italic,
            font_size_q4: Self::quantize_size(font_size_px),
        }
    }

    /// Recover the floating-point pixel font size represented by `font_size_q4`.
    #[inline]
    pub fn font_size_px(self) -> f32 {
        (self.font_size_q4.max(16) as f32) * 0.25
    }
}

/// Cache key for a shaped glyph ID rasterized directly from a specific [`FontId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ShapedGlyphKey {
    font_id: FontId,
    glyph_id: u16,
    synth_bold: bool,
    synth_italic: bool,
    font_size_q4: u16,
}

/// UV coordinates and placement metrics for one cached glyph inside [`GlyphAtlas`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlyphEntry {
    /// Normalized texture atlas UVs `[u0, v0, u1, v1]` in `0.0..=1.0`.
    pub uv: [f32; 4],
    /// Placement offset `[left_px, top_from_baseline_px]` in rasterized pixels
    /// (`top_from_baseline_px` is positive upwards from baseline).
    pub offset: [f32; 2],
    /// Rasterized bitmap dimensions `[width_px, height_px]`.
    pub size: [f32; 2],
    /// Horizontal advance in rasterized pixels.
    pub advance: f32,
    /// `true` when packed into the RGBA color emoji atlas (`Rgba8Unorm`);
    /// `false` when packed into the monochrome alpha atlas (`R8Unorm`).
    pub is_color: bool,
}

/// Axis-aligned dirty rectangle in atlas pixel coordinates pending GPU upload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRegion {
    /// Left pixel coordinate.
    pub x: u32,
    /// Top pixel coordinate.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Returns `true` when `ch` belongs to a Unicode emoji block that should prefer a Color Emoji font.
#[inline]
pub fn is_emoji_scalar(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x231A..=0x231B
            | 0x23E9..=0x23F3
            | 0x23F8..=0x23FA
            | 0x2600..=0x27BF
            | 0x2934..=0x2935
            | 0x2B05..=0x2B07
            | 0x2B1B..=0x2B1C
            | 0x2B50
            | 0x2B55
            | 0x1F004
            | 0x1F0CF
            | 0x1F170..=0x1F251
            | 0x1F300..=0x1FAFF
    )
}

#[derive(Clone)]
struct LoadedFont {
    data: Arc<Vec<u8>>,
    offset: u32,
    key: swash::CacheKey,
    is_emoji: bool,
}

impl LoadedFont {
    fn from_bytes(data: Arc<Vec<u8>>, index: usize, is_emoji: bool) -> Option<Self> {
        let font = FontRef::from_index(&data, index)?;
        Some(Self {
            offset: font.offset,
            key: font.key,
            data,
            is_emoji,
        })
    }

    #[inline]
    fn as_ref(&self) -> FontRef<'_> {
        FontRef {
            data: &self.data,
            offset: self.offset,
            key: self.key,
        }
    }

    #[inline]
    fn has_glyph(&self, ch: char) -> bool {
        self.as_ref().charmap().map(ch) != 0
    }
}

struct FontSet {
    fonts: Vec<LoadedFont>,
    regular: Option<FontId>,
    bold: Option<FontId>,
    italic: Option<FontId>,
    bold_italic: Option<FontId>,
    emoji: Vec<FontId>,
    fallbacks: Vec<FontId>,
}

impl FontSet {
    fn empty() -> Self {
        Self {
            fonts: Vec::new(),
            regular: None,
            bold: None,
            italic: None,
            bold_italic: None,
            emoji: Vec::new(),
            fallbacks: Vec::new(),
        }
    }

    fn push_font(&mut self, font: LoadedFont) -> FontId {
        let id = FontId(self.fonts.len() as u16);
        self.fonts.push(font);
        id
    }

    fn get(&self, id: FontId) -> Option<&LoadedFont> {
        self.fonts.get(id.0 as usize)
    }

    fn load_font_file(path: &str, is_emoji: bool) -> Option<LoadedFont> {
        let p = Path::new(path);
        if !p.is_file() {
            return None;
        }
        let bytes = std::fs::read(p).ok()?;
        LoadedFont::from_bytes(Arc::new(bytes), 0, is_emoji)
    }

    /// Fast curated font loader for HarmonyOS (`/system/fonts/`) and Android.
    fn load_ohos_or_android_fonts() -> Self {
        let mut set = Self::empty();

        let regular_paths = [
            "/system/fonts/NotoSansMono[wdth,wght].ttf",
            "/system/fonts/NotoSansMono-Regular.ttf",
            "/system/fonts/DroidSansMono.ttf",
            "/system/fonts/HarmonyOS_Sans.ttf",
            "/system/fonts/Roboto-Regular.ttf",
        ];
        let bold_paths = [
            "/system/fonts/NotoSansMono-Bold.ttf",
            "/system/fonts/DroidSansMono-Bold.ttf",
        ];
        let italic_paths = [
            "/system/fonts/NotoSansMono-Italic.ttf",
            "/system/fonts/HarmonyOS_Sans_Italic.ttf",
        ];
        let emoji_paths = [
            "/system/fonts/HMOSColorEmojiCompat.ttf",
            "/system/fonts/HMOSColorEmojiFlags.ttf",
            "/system/fonts/NotoColorEmoji.ttf",
        ];
        let fallback_paths = [
            "/system/fonts/HarmonyOS_Sans_SC.ttf",
            "/system/fonts/NotoSansSymbols-Regular.ttf",
            "/system/fonts/NotoSansSymbols2-Regular.ttf",
            "/system/fonts/HarmonyOS_Sans.ttf",
            "/system/fonts/NotoSansCJK-Regular.ttc",
        ];

        if let Some(font) = regular_paths
            .iter()
            .find_map(|p| Self::load_font_file(p, false))
        {
            set.regular = Some(set.push_font(font));
        }
        if let Some(font) = bold_paths
            .iter()
            .find_map(|p| Self::load_font_file(p, false))
        {
            set.bold = Some(set.push_font(font));
        }
        if let Some(font) = italic_paths
            .iter()
            .find_map(|p| Self::load_font_file(p, false))
        {
            set.italic = Some(set.push_font(font));
        }
        for p in emoji_paths {
            if let Some(font) = Self::load_font_file(p, true) {
                let id = set.push_font(font);
                set.emoji.push(id);
            }
        }
        for p in fallback_paths {
            if let Some(font) = Self::load_font_file(p, false) {
                let id = set.push_font(font);
                set.fallbacks.push(id);
            }
        }

        set
    }

    fn load_system_monospace() -> Self {
        #[cfg(any(target_env = "ohos", target_os = "android"))]
        {
            Self::load_ohos_or_android_fonts()
        }

        #[cfg(not(any(target_env = "ohos", target_os = "android")))]
        {
            let mut db = Database::new();
            db.load_system_fonts();

            let mut set = Self::empty();
            let mono_families: &[Family<'_>] = &[
                Family::Name("JetBrains Mono"),
                Family::Name("Fira Code"),
                Family::Name("Cascadia Code"),
                Family::Name("SF Mono"),
                Family::Name("Menlo"),
                Family::Name("Monaco"),
                Family::Name("Cascadia Mono"),
                Family::Name("Consolas"),
                Family::Name("DejaVu Sans Mono"),
                Family::Name("Liberation Mono"),
                Family::Name("Noto Sans Mono"),
                Family::Monospace,
            ];

            let mut id_cache: HashMap<fontdb::ID, Option<FontId>> = HashMap::new();
            let mut load_face =
                |set: &mut FontSet, db_id: fontdb::ID, is_emoji: bool| -> Option<FontId> {
                    if let Some(&cached) = id_cache.get(&db_id) {
                        return cached;
                    }
                    let loaded = db
                        .with_face_data(db_id, |bytes, face_index| {
                            LoadedFont::from_bytes(
                                Arc::new(bytes.to_vec()),
                                face_index as usize,
                                is_emoji,
                            )
                        })
                        .flatten();
                    let font_id = loaded.map(|f| set.push_font(f));
                    id_cache.insert(db_id, font_id);
                    font_id
                };

            let query_style = |weight: Weight, style: Style| -> Option<fontdb::ID> {
                db.query(&Query {
                    families: mono_families,
                    weight,
                    stretch: fontdb::Stretch::Normal,
                    style,
                })
            };

            set.regular = query_style(Weight::NORMAL, Style::Normal)
                .and_then(|id| load_face(&mut set, id, false));
            set.bold = query_style(Weight::BOLD, Style::Normal)
                .and_then(|id| load_face(&mut set, id, false));
            set.italic = query_style(Weight::NORMAL, Style::Italic)
                .and_then(|id| load_face(&mut set, id, false));
            set.bold_italic = query_style(Weight::BOLD, Style::Italic)
                .and_then(|id| load_face(&mut set, id, false));

            // Dedicated Color Emoji faces checked FIRST for emoji scalar ranges
            let emoji_names: &[&str] = &[
                "Apple Color Emoji",
                "Segoe UI Emoji",
                "Noto Color Emoji",
                "Twemoji Mozilla",
            ];
            for name in emoji_names {
                if let Some(db_id) = db.query(&Query {
                    families: &[Family::Name(name)],
                    weight: Weight::NORMAL,
                    stretch: fontdb::Stretch::Normal,
                    style: Style::Normal,
                }) && let Some(fid) = load_face(&mut set, db_id, true)
                    && !set.emoji.contains(&fid)
                {
                    set.emoji.push(fid);
                }
            }

            // CJK and symbol fallback faces
            let fallback_names: &[&str] = &[
                "PingFang SC",
                "HarmonyOS Sans SC",
                "Hiragino Sans",
                "Hiragino Sans GB",
                "Apple SD Gothic Neo",
                "STHeiti",
                "Noto Sans CJK SC",
                "Noto Sans Mono CJK SC",
                "Microsoft YaHei",
                "Apple Symbols",
                "Noto Sans Symbols",
                "Segoe UI Symbol",
                "DejaVu Sans",
                "Arial Unicode MS",
            ];
            for name in fallback_names {
                if let Some(db_id) = db.query(&Query {
                    families: &[Family::Name(name)],
                    weight: Weight::NORMAL,
                    stretch: fontdb::Stretch::Normal,
                    style: Style::Normal,
                }) && let Some(fid) = load_face(&mut set, db_id, false)
                    && !set.fallbacks.contains(&fid)
                {
                    set.fallbacks.push(fid);
                }
            }

            if set.regular.is_none() {
                let ohos = Self::load_ohos_or_android_fonts();
                if ohos.regular.is_some() {
                    return ohos;
                }
            }

            set
        }
    }

    fn resolve_id(&self, ch: char, bold: bool, italic: bool) -> Option<(FontId, bool, bool)> {
        // Prefer full-color emoji faces for Unicode emoji scalars so 🎨🚀🔥 render in RGBA color
        if is_emoji_scalar(ch) {
            for &eid in &self.emoji {
                if let Some(font) = self.get(eid)
                    && font.has_glyph(ch)
                {
                    return Some((eid, false, false));
                }
            }
        }

        let primary = match (bold, italic) {
            (true, true) => self
                .bold_italic
                .or(self.bold)
                .or(self.italic)
                .or(self.regular),
            (true, false) => self.bold.or(self.regular),
            (false, true) => self.italic.or(self.regular),
            (false, false) => self.regular,
        };

        if let Some(fid) = primary
            && let Some(font) = self.get(fid)
            && font.has_glyph(ch)
        {
            let synth_bold = bold && self.bold.is_none() && self.bold_italic.is_none();
            let synth_italic = italic && self.italic.is_none() && self.bold_italic.is_none();
            return Some((fid, synth_bold, synth_italic));
        }

        if let Some(reg_id) = self.regular
            && let Some(reg) = self.get(reg_id)
            && reg.has_glyph(ch)
        {
            return Some((reg_id, bold, italic));
        }

        for &fb_id in &self.fallbacks {
            if let Some(fb) = self.get(fb_id)
                && fb.has_glyph(ch)
            {
                return Some((fb_id, bold, italic));
            }
        }

        for &eid in &self.emoji {
            if let Some(font) = self.get(eid)
                && font.has_glyph(ch)
            {
                return Some((eid, false, false));
            }
        }

        None
    }
}

/// Reusable 2D shelf-packed texture plane (1 byte/pixel for `R8Unorm`, 4 bytes/pixel for `Rgba8Unorm`).
struct AtlasPlane {
    width: u32,
    height: u32,
    max_dim: u32,
    bpp: usize,
    pixels: Vec<u8>,
    cursor_x: u32,
    cursor_y: u32,
    shelf_height: u32,
    dirty: Option<DirtyRegion>,
    generation: u64,
}

impl AtlasPlane {
    const PAD: u32 = 1;

    fn new(width: u32, height: u32, max_dim: u32, bpp: usize) -> Self {
        let w = width.clamp(64, max_dim);
        let h = height.clamp(64, max_dim);
        Self {
            width: w,
            height: h,
            max_dim,
            bpp,
            pixels: vec![0u8; (w as usize) * (h as usize) * bpp],
            cursor_x: Self::PAD,
            cursor_y: Self::PAD,
            shelf_height: 0,
            dirty: Some(DirtyRegion {
                x: 0,
                y: 0,
                width: w,
                height: h,
            }),
            generation: 1,
        }
    }

    /// Allocate a `(x, y)` slot. Returns `((x, y), rescaled_uvs, cleared_cache)` where
    /// `rescaled_uvs` is `Some((scale_u, scale_v))` if the plane grew, and `cleared_cache` is
    /// `true` if the plane wrapped/reset at `max_dim`.
    fn allocate(&mut self, w: u32, h: u32) -> ((u32, u32), Option<(f32, f32)>, bool) {
        let need_w = w + Self::PAD;
        let need_h = h + Self::PAD;
        let mut rescaled = None;
        let mut cleared = false;

        if self.cursor_x + need_w > self.width {
            self.cursor_x = Self::PAD;
            self.cursor_y = self.cursor_y.saturating_add(self.shelf_height + Self::PAD);
            self.shelf_height = 0;
        }

        if self.cursor_y + need_h > self.height {
            if self.width < self.max_dim || self.height < self.max_dim {
                let new_w = (self.width * 2).min(self.max_dim).max(w + Self::PAD * 2);
                let new_h = (self.height * 2).min(self.max_dim).max(h + Self::PAD * 2);
                let scale_u = (self.width as f32) / (new_w as f32);
                let scale_v = (self.height as f32) / (new_h as f32);
                self.grow(new_w, new_h);
                rescaled = Some((scale_u, scale_v));
            } else {
                self.clear();
                cleared = true;
            }
        }

        let x = self.cursor_x;
        let y = self.cursor_y;
        self.cursor_x = self.cursor_x.saturating_add(need_w);
        self.shelf_height = self.shelf_height.max(h);
        ((x, y), rescaled, cleared)
    }

    fn grow(&mut self, new_w: u32, new_h: u32) {
        let mut next_pixels = vec![0u8; (new_w as usize) * (new_h as usize) * self.bpp];
        let old_row_bytes = (self.width as usize) * self.bpp;
        let new_row_bytes = (new_w as usize) * self.bpp;
        for row in 0..(self.height as usize) {
            let src_start = row * old_row_bytes;
            let dst_start = row * new_row_bytes;
            next_pixels[dst_start..dst_start + old_row_bytes]
                .copy_from_slice(&self.pixels[src_start..src_start + old_row_bytes]);
        }
        self.width = new_w;
        self.height = new_h;
        self.pixels = next_pixels;
        self.generation = self.generation.saturating_add(1);
        self.dirty = Some(DirtyRegion {
            x: 0,
            y: 0,
            width: new_w,
            height: new_h,
        });
    }

    fn clear(&mut self) {
        self.pixels.fill(0);
        self.cursor_x = Self::PAD;
        self.cursor_y = Self::PAD;
        self.shelf_height = 0;
        self.generation = self.generation.saturating_add(1);
        self.dirty = Some(DirtyRegion {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        });
    }

    fn blit(&mut self, dst_x: u32, dst_y: u32, w: u32, h: u32, data: &[u8]) {
        let row_bytes = (w as usize) * self.bpp;
        let atlas_row_bytes = (self.width as usize) * self.bpp;
        let dx_bytes = (dst_x as usize) * self.bpp;
        let dy = dst_y as usize;

        for row in 0..(h as usize) {
            let dst_row = (dy + row) * atlas_row_bytes + dx_bytes;
            let src_row = row * row_bytes;
            if dst_row + row_bytes <= self.pixels.len() && src_row + row_bytes <= data.len() {
                self.pixels[dst_row..dst_row + row_bytes]
                    .copy_from_slice(&data[src_row..src_row + row_bytes]);
            }
        }
        self.mark_dirty(dst_x, dst_y, w, h);
    }

    fn mark_dirty(&mut self, x: u32, y: u32, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        let region = DirtyRegion {
            x,
            y,
            width: w,
            height: h,
        };
        self.dirty = Some(match self.dirty {
            None => region,
            Some(prev) => {
                let min_x = prev.x.min(region.x);
                let min_y = prev.y.min(region.y);
                let max_x = (prev.x + prev.width).max(region.x + region.width);
                let max_y = (prev.y + prev.height).max(region.y + region.height);
                DirtyRegion {
                    x: min_x,
                    y: min_y,
                    width: max_x - min_x,
                    height: max_y - min_y,
                }
            }
        });
    }
}

/// Dual-channel glyph atlas: `R8Unorm` monochrome alpha atlas + `Rgba8Unorm` Color Emoji atlas.
pub struct GlyphAtlas {
    alpha: AtlasPlane,
    color: AtlasPlane,
    entries: HashMap<GlyphKey, GlyphEntry>,
    shaped_entries: HashMap<ShapedGlyphKey, GlyphEntry>,
    fonts: FontSet,
    scaler: ScaleContext,
}

impl std::fmt::Debug for GlyphAtlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphAtlas")
            .field("alpha_size", &(self.alpha.width, self.alpha.height))
            .field("color_size", &(self.color.width, self.color.height))
            .field("cached_glyphs", &self.entries.len())
            .field("cached_shaped", &self.shaped_entries.len())
            .field("alpha_gen", &self.alpha.generation)
            .field("color_gen", &self.color.generation)
            .finish()
    }
}

impl GlyphAtlas {
    /// Default initial monochrome alpha atlas dimension (1024×1024 = 1 MiB `R8Unorm`).
    pub const DEFAULT_SIZE: u32 = 1024;
    /// Default initial color emoji atlas dimension (512×512 = 1 MiB `Rgba8Unorm`).
    pub const DEFAULT_COLOR_SIZE: u32 = 512;
    /// Maximum alpha atlas dimension before resetting the shelf cache (4096×4096).
    pub const MAX_SIZE: u32 = 4096;
    /// Maximum color emoji atlas dimension before resetting the shelf cache (2048×2048).
    pub const MAX_COLOR_SIZE: u32 = 2048;

    /// Create a [`GlyphAtlas`] backed only by the embedded crisp 8×16 bitmap + color emoji
    /// fallback (instant startup, zero filesystem scan — ideal for deterministic tests).
    pub fn new(width: u32, height: u32) -> Self {
        let color_w = (width / 2).clamp(64, Self::MAX_COLOR_SIZE);
        let color_h = (height / 2).clamp(64, Self::MAX_COLOR_SIZE);
        Self {
            alpha: AtlasPlane::new(width, height, Self::MAX_SIZE, 1),
            color: AtlasPlane::new(color_w, color_h, Self::MAX_COLOR_SIZE, 4),
            entries: HashMap::new(),
            shaped_entries: HashMap::new(),
            fonts: FontSet::empty(),
            scaler: ScaleContext::new(),
        }
    }

    /// Create a [`GlyphAtlas`] loaded with system monospace, CJK, and Color Emoji fonts.
    pub fn with_system_fonts() -> Self {
        Self {
            alpha: AtlasPlane::new(Self::DEFAULT_SIZE, Self::DEFAULT_SIZE, Self::MAX_SIZE, 1),
            color: AtlasPlane::new(
                Self::DEFAULT_COLOR_SIZE,
                Self::DEFAULT_COLOR_SIZE,
                Self::MAX_COLOR_SIZE,
                4,
            ),
            entries: HashMap::new(),
            shaped_entries: HashMap::new(),
            fonts: FontSet::load_system_monospace(),
            scaler: ScaleContext::new(),
        }
    }

    /// Current monochrome alpha atlas width in texels.
    #[inline]
    pub fn width(&self) -> u32 {
        self.alpha.width
    }

    /// Current monochrome alpha atlas height in texels.
    #[inline]
    pub fn height(&self) -> u32 {
        self.alpha.height
    }

    /// Raw single-channel `R8Unorm` alpha pixel buffer (`width * height` bytes, row-major).
    #[inline]
    pub fn pixels(&self) -> &[u8] {
        &self.alpha.pixels
    }

    /// Monotonic generation counter for the monochrome alpha plane.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.alpha.generation
    }

    /// Current color emoji atlas width in texels.
    #[inline]
    pub fn color_width(&self) -> u32 {
        self.color.width
    }

    /// Current color emoji atlas height in texels.
    #[inline]
    pub fn color_height(&self) -> u32 {
        self.color.height
    }

    /// Raw `Rgba8Unorm` color emoji pixel buffer (`color_width * color_height * 4` bytes).
    #[inline]
    pub fn color_pixels(&self) -> &[u8] {
        &self.color.pixels
    }

    /// Monotonic generation counter for the RGBA color emoji plane.
    #[inline]
    pub fn color_generation(&self) -> u64 {
        self.color.generation
    }

    /// Number of currently cached character glyphs.
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len() + self.shaped_entries.len()
    }

    /// Returns `true` when no glyphs have been rasterized yet.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.shaped_entries.is_empty()
    }

    /// Take and clear the pending dirty upload rectangle for the monochrome `R8Unorm` atlas.
    pub fn take_dirty_region(&mut self) -> Option<DirtyRegion> {
        self.alpha.dirty.take()
    }

    /// Take and clear the pending dirty upload rectangle for the `Rgba8Unorm` Color Emoji atlas.
    pub fn take_color_dirty_region(&mut self) -> Option<DirtyRegion> {
        self.color.dirty.take()
    }

    /// Look up a loaded [`FontRef`] by [`FontId`] (used by [`TextShaper`](super::shaper::TextShaper)).
    pub fn font_ref(&self, font_id: FontId) -> Option<FontRef<'_>> {
        self.fonts.get(font_id).map(LoadedFont::as_ref)
    }

    /// Resolve the best loaded font for `(ch, bold, italic)` returning `(font_id, synth_bold, synth_italic)`.
    pub fn resolve_font_id(
        &self,
        ch: char,
        bold: bool,
        italic: bool,
    ) -> Option<(FontId, bool, bool)> {
        self.fonts.resolve_id(ch, bold, italic)
    }

    /// Return `true` when `font_id` is a dedicated Color Emoji face.
    pub fn is_emoji_font(&self, font_id: FontId) -> bool {
        self.fonts.get(font_id).is_some_and(|f| f.is_emoji)
    }

    /// Rasterize and pack a shaped OpenType `glyph_id` directly from `font_id`.
    pub fn rasterize_glyph_id(
        &mut self,
        font_id: FontId,
        glyph_id: u16,
        synth_bold: bool,
        synth_italic: bool,
        font_size_px: f32,
    ) -> GlyphEntry {
        let font_size_q4 = GlyphKey::quantize_size(font_size_px);
        let skey = ShapedGlyphKey {
            font_id,
            glyph_id,
            synth_bold,
            synth_italic,
            font_size_q4,
        };
        if let Some(&entry) = self.shaped_entries.get(&skey) {
            return entry;
        }
        let size_px = (font_size_q4.max(16) as f32) * 0.25;
        let raster = self
            .rasterize_swash_glyph(font_id, glyph_id, synth_bold, synth_italic, size_px)
            .unwrap_or_else(|| RasterGlyph {
                width: 0,
                height: 0,
                left: 0,
                top: 0,
                advance: size_px * 0.6,
                pixels: RasterPixels::Alpha(Vec::new()),
            });
        let entry = self.pack_raster(raster);
        self.shaped_entries.insert(skey, entry);
        entry
    }

    /// Return the cached [`GlyphEntry`] for `key`, rasterizing and packing it into the alpha or
    /// color atlas on miss.
    pub fn rasterize(&mut self, key: GlyphKey) -> GlyphEntry {
        if let Some(&entry) = self.entries.get(&key) {
            return entry;
        }

        if key.ch == ' ' || key.ch == '\t' || key.ch.is_control() {
            let entry = GlyphEntry {
                uv: [0.0; 4],
                offset: [0.0, 0.0],
                size: [0.0, 0.0],
                advance: (key.font_size_px() * 0.6).max(1.0),
                is_color: false,
            };
            self.entries.insert(key, entry);
            return entry;
        }

        let raster = self
            .rasterize_swash_char(key)
            .unwrap_or_else(|| rasterize_bitmap_fallback(key));

        let entry = self.pack_raster(raster);
        self.entries.insert(key, entry);
        entry
    }

    fn pack_raster(&mut self, raster: RasterGlyph) -> GlyphEntry {
        if raster.width == 0 || raster.height == 0 {
            return GlyphEntry {
                uv: [0.0; 4],
                offset: [raster.left as f32, raster.top as f32],
                size: [0.0, 0.0],
                advance: raster.advance,
                is_color: matches!(raster.pixels, RasterPixels::Rgba(_)),
            };
        }

        match raster.pixels {
            RasterPixels::Alpha(alpha_bytes) => {
                let ((px_x, px_y), rescaled, cleared) =
                    self.alpha.allocate(raster.width, raster.height);
                if let Some((su, sv)) = rescaled {
                    self.rescale_cached_uvs(false, su, sv);
                }
                if cleared {
                    self.retain_cached_plane(false);
                }
                self.alpha
                    .blit(px_x, px_y, raster.width, raster.height, &alpha_bytes);
                let inv_w = 1.0 / (self.alpha.width as f32);
                let inv_h = 1.0 / (self.alpha.height as f32);
                GlyphEntry {
                    uv: [
                        (px_x as f32) * inv_w,
                        (px_y as f32) * inv_h,
                        ((px_x + raster.width) as f32) * inv_w,
                        ((px_y + raster.height) as f32) * inv_h,
                    ],
                    offset: [raster.left as f32, raster.top as f32],
                    size: [raster.width as f32, raster.height as f32],
                    advance: raster.advance,
                    is_color: false,
                }
            }
            RasterPixels::Rgba(rgba_bytes) => {
                let ((px_x, px_y), rescaled, cleared) =
                    self.color.allocate(raster.width, raster.height);
                if let Some((su, sv)) = rescaled {
                    self.rescale_cached_uvs(true, su, sv);
                }
                if cleared {
                    self.retain_cached_plane(true);
                }
                self.color
                    .blit(px_x, px_y, raster.width, raster.height, &rgba_bytes);
                let inv_w = 1.0 / (self.color.width as f32);
                let inv_h = 1.0 / (self.color.height as f32);
                GlyphEntry {
                    uv: [
                        (px_x as f32) * inv_w,
                        (px_y as f32) * inv_h,
                        ((px_x + raster.width) as f32) * inv_w,
                        ((px_y + raster.height) as f32) * inv_h,
                    ],
                    offset: [raster.left as f32, raster.top as f32],
                    size: [raster.width as f32, raster.height as f32],
                    advance: raster.advance,
                    is_color: true,
                }
            }
        }
    }

    fn rescale_cached_uvs(&mut self, is_color: bool, su: f32, sv: f32) {
        for entry in self.entries.values_mut() {
            if entry.is_color == is_color {
                entry.uv[0] *= su;
                entry.uv[2] *= su;
                entry.uv[1] *= sv;
                entry.uv[3] *= sv;
            }
        }
        for entry in self.shaped_entries.values_mut() {
            if entry.is_color == is_color {
                entry.uv[0] *= su;
                entry.uv[2] *= su;
                entry.uv[1] *= sv;
                entry.uv[3] *= sv;
            }
        }
    }

    fn retain_cached_plane(&mut self, cleared_color: bool) {
        self.entries.retain(|_, e| e.is_color != cleared_color);
        self.shaped_entries
            .retain(|_, e| e.is_color != cleared_color);
    }

    fn rasterize_swash_char(&mut self, key: GlyphKey) -> Option<RasterGlyph> {
        let size_px = key.font_size_px();
        let (font_id, synth_bold, synth_italic) =
            self.fonts.resolve_id(key.ch, key.bold, key.italic)?;
        let glyph_id = self.fonts.get(font_id)?.as_ref().charmap().map(key.ch);
        if glyph_id == 0 {
            return None;
        }
        self.rasterize_swash_glyph(font_id, glyph_id, synth_bold, synth_italic, size_px)
    }

    fn rasterize_swash_glyph(
        &mut self,
        font_id: FontId,
        glyph_id: u16,
        synth_bold: bool,
        synth_italic: bool,
        size_px: f32,
    ) -> Option<RasterGlyph> {
        let loaded = self.fonts.get(font_id)?;
        let font_ref = loaded.as_ref();
        let is_emoji_face = loaded.is_emoji;

        let advance = font_ref
            .glyph_metrics(&[])
            .scale(size_px)
            .advance_width(glyph_id);

        let has_wght_axis = synth_bold
            && font_ref
                .variations()
                .find_by_tag(swash::tag_from_str_lossy("wght"))
                .is_some();

        let mut builder = self.scaler.builder(font_ref).size(size_px).hint(true);
        if has_wght_axis {
            builder = builder.variations(&[("wght", 700.0)]);
        }
        let mut scaler = builder.build();

        // Check color sources FIRST for Color Emoji faces (sbix/COLR/CBDT) and outline first for text faces.
        let sources: &[Source] = if is_emoji_face {
            &[
                Source::ColorOutline(0),
                Source::ColorBitmap(StrikeWith::BestFit),
                Source::Outline,
                Source::Bitmap(StrikeWith::BestFit),
            ]
        } else {
            &[
                Source::Outline,
                Source::ColorOutline(0),
                Source::ColorBitmap(StrikeWith::BestFit),
                Source::Bitmap(StrikeWith::BestFit),
            ]
        };

        let mut renderer = Render::new(sources);
        renderer.format(Format::Alpha).offset(Vector::new(0.0, 0.0));
        if synth_bold && !has_wght_axis && !is_emoji_face {
            renderer.embolden((size_px * 0.035).clamp(0.35, 1.5));
        }
        if synth_italic && !is_emoji_face {
            renderer.transform(Some(Transform::skew(
                swash::zeno::Angle::from_degrees(-12.0),
                swash::zeno::Angle::from_degrees(0.0),
            )));
        }

        let image = renderer.render(&mut scaler, glyph_id)?;
        let w = image.placement.width;
        let h = image.placement.height;
        if w == 0 || h == 0 {
            return Some(RasterGlyph {
                width: 0,
                height: 0,
                left: image.placement.left,
                top: image.placement.top,
                advance: if advance > 0.0 {
                    advance
                } else {
                    size_px * 0.6
                },
                pixels: RasterPixels::Alpha(Vec::new()),
            });
        }

        let expected = (w as usize) * (h as usize);
        match image.content {
            swash::scale::image::Content::Color => {
                if image.data.len() < expected * 4 {
                    return None;
                }
                let raw_rgba = &image.data[..expected * 4];
                // Bitmap color emoji strikes (e.g. Apple sbix 160x160 or CBDT 128x128) can be
                // much larger than `size_px`; downsample cleanly with bilinear filtering so they
                // fit crisp inside the terminal cell height.
                let max_dim = (size_px * 1.25).round().clamp(10.0, 128.0) as u32;
                let (dst_w, dst_h, rgba, left, top) = if w > max_dim || h > max_dim {
                    let scale = (max_dim as f32) / (w.max(h) as f32);
                    let nw = ((w as f32) * scale).round().max(1.0) as u32;
                    let nh = ((h as f32) * scale).round().max(1.0) as u32;
                    let resized = downsample_rgba_bilinear(raw_rgba, w, h, nw, nh);
                    (nw, nh, resized, 0, (nh as f32 * 0.85).round() as i32)
                } else {
                    let top = if image.placement.top > 0 {
                        image.placement.top
                    } else {
                        (h as f32 * 0.85).round() as i32
                    };
                    (w, h, raw_rgba.to_vec(), image.placement.left.max(0), top)
                };
                Some(RasterGlyph {
                    width: dst_w,
                    height: dst_h,
                    left,
                    top,
                    advance: if advance > 0.0 { advance } else { dst_w as f32 },
                    pixels: RasterPixels::Rgba(rgba),
                })
            }
            swash::scale::image::Content::Mask => {
                if image.data.len() < expected {
                    return None;
                }
                Some(RasterGlyph {
                    width: w,
                    height: h,
                    left: image.placement.left,
                    top: image.placement.top,
                    advance: if advance > 0.0 {
                        advance
                    } else {
                        size_px * 0.6
                    },
                    pixels: RasterPixels::Alpha(image.data[..expected].to_vec()),
                })
            }
            swash::scale::image::Content::SubpixelMask => {
                if image.data.len() < expected * 4 {
                    return None;
                }
                let alpha = image
                    .data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .take(expected)
                    .map(|px| ((px[0] as u16 + px[1] as u16 + px[2] as u16) / 3) as u8)
                    .collect();
                Some(RasterGlyph {
                    width: w,
                    height: h,
                    left: image.placement.left,
                    top: image.placement.top,
                    advance: if advance > 0.0 {
                        advance
                    } else {
                        size_px * 0.6
                    },
                    pixels: RasterPixels::Alpha(alpha),
                })
            }
        }
    }
}

enum RasterPixels {
    Alpha(Vec<u8>),
    Rgba(Vec<u8>),
}

struct RasterGlyph {
    width: u32,
    height: u32,
    left: i32,
    top: i32,
    advance: f32,
    pixels: RasterPixels,
}

fn downsample_rgba_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let sw = src_w as f32;
    let sh = src_h as f32;
    let dw = dst_w as f32;
    let dh = dst_h as f32;

    for dy in 0..dst_h {
        let fy = ((dy as f32 + 0.5) * sh / dh - 0.5).clamp(0.0, (src_h - 1) as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = fy - (y0 as f32);

        for dx in 0..dst_w {
            let fx = ((dx as f32 + 0.5) * sw / dw - 0.5).clamp(0.0, (src_w - 1) as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = fx - (x0 as f32);

            let idx = |x: u32, y: u32| -> usize { ((y * src_w + x) * 4) as usize };
            let i00 = idx(x0, y0);
            let i10 = idx(x1, y0);
            let i01 = idx(x0, y1);
            let i11 = idx(x1, y1);

            let dst_i = ((dy * dst_w + dx) * 4) as usize;
            for c in 0..4 {
                let v00 = src[i00 + c] as f32;
                let v10 = src[i10 + c] as f32;
                let v01 = src[i01 + c] as f32;
                let v11 = src[i11 + c] as f32;
                let top = v00 + (v10 - v00) * wx;
                let bot = v01 + (v11 - v01) * wx;
                out[dst_i + c] = (top + (bot - top) * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Crisp embedded 8×16 bitmap fallback rasterizer (scaled cleanly to `key.font_size_px()`).
///
/// For emoji scalars when no system Color Emoji font is installed, renders a colorful RGBA emblem
/// into the Color Emoji plane so headless containers still exercise the dual-channel RGBA path.
fn rasterize_bitmap_fallback(key: GlyphKey) -> RasterGlyph {
    let size_px = key.font_size_px();

    if is_emoji_scalar(key.ch) {
        let dim = size_px.round().clamp(10.0, 64.0) as u32;
        let mut rgba = vec![0u8; (dim as usize) * (dim as usize) * 4];
        let seed = key.ch as u32;
        let r0 = (((seed.wrapping_mul(73)) % 156) + 90) as u8;
        let g0 = (((seed.wrapping_mul(151)) % 156) + 80) as u8;
        let b0 = (((seed.wrapping_mul(211)) % 156) + 70) as u8;
        let half = (dim as f32) * 0.5;
        let radius = half * 0.85;
        for y in 0..dim {
            for x in 0..dim {
                let dx = (x as f32 + 0.5) - half;
                let dy = (y as f32 + 0.5) - half;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist <= radius {
                    let i = ((y * dim + x) * 4) as usize;
                    let shade = (1.0 - (dist / radius) * 0.25).clamp(0.6, 1.0);
                    rgba[i] = ((r0 as f32) * shade) as u8;
                    rgba[i + 1] = ((g0 as f32) * shade) as u8;
                    rgba[i + 2] = ((b0 as f32) * shade) as u8;
                    rgba[i + 3] = 255;
                }
            }
        }
        return RasterGlyph {
            width: dim,
            height: dim,
            left: 0,
            top: (dim as f32 * 0.84).round() as i32,
            advance: dim as f32,
            pixels: RasterPixels::Rgba(rgba),
        };
    }

    let is_wide = unicode_width::UnicodeWidthChar::width(key.ch).unwrap_or(1) > 1;
    let base_rows = fallback_bitmap_8x16(key.ch, is_wide);

    let target_h = size_px.round().clamp(8.0, 96.0) as u32;
    let target_w = (size_px * if is_wide { 1.0 } else { 0.55 })
        .round()
        .clamp(5.0, 96.0) as u32;

    let mut alpha = vec![0u8; (target_w as usize) * (target_h as usize)];
    for ty in 0..target_h {
        let sy = ((ty as f32 + 0.5) * 16.0 / (target_h as f32)).floor() as usize;
        let row_bits = base_rows[sy.min(15)];
        for tx in 0..target_w {
            let italic_shift = if key.italic {
                ((target_h - 1 - ty) as f32) * 0.12
            } else {
                0.0
            };
            let fx = (tx as f32 - italic_shift) * 8.0 / (target_w as f32);
            let sx = fx.floor() as i32;
            let hit = if (0..8).contains(&sx) {
                ((row_bits >> (7 - sx)) & 1) != 0
            } else {
                false
            };
            let bold_hit = if key.bold && sx > 0 && sx <= 8 {
                ((row_bits >> (8 - sx)) & 1) != 0
            } else {
                false
            };
            if hit || bold_hit {
                alpha[(ty * target_w + tx) as usize] = 255;
            }
        }
    }

    RasterGlyph {
        width: target_w,
        height: target_h,
        left: 0,
        top: (target_h as f32 * 0.82).round() as i32,
        advance: target_w as f32,
        pixels: RasterPixels::Alpha(alpha),
    }
}

/// 8×16 bitmaps (1 bit per pixel, MSB = left) for printable ASCII, box-drawing, and fallback boxes.
fn fallback_bitmap_8x16(ch: char, is_wide: bool) -> [u8; 16] {
    match ch {
        '─' | '━' => return [0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0],
        '│' | '┃' => return [0x18; 16],
        '┌' | '┏' => {
            return [
                0, 0, 0, 0, 0, 0, 0, 0x1F, 0x1F, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18,
            ];
        }
        '┐' | '┓' => {
            return [
                0, 0, 0, 0, 0, 0, 0, 0xF8, 0xF8, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18,
            ];
        }
        '└' | '┗' => {
            return [
                0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x1F, 0x1F, 0, 0, 0, 0, 0, 0, 0,
            ];
        }
        '┘' | '┛' => {
            return [
                0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0xF8, 0xF8, 0, 0, 0, 0, 0, 0, 0,
            ];
        }
        '█' => return [0xFF; 16],
        '▀' => {
            return [
                0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0,
            ];
        }
        '▄' => {
            return [
                0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            ];
        }
        _ => {}
    }

    if ch.is_ascii() && (0x21..=0x7E).contains(&(ch as u32)) {
        let g = ascii_5x7(ch as u8);
        let mut rows = [0u8; 16];
        for (i, &bits) in g.iter().enumerate() {
            let shifted = bits << 1;
            let dst = 2 + i * 2;
            if dst < 15 {
                rows[dst] = shifted;
                rows[dst + 1] = shifted;
            }
        }
        return rows;
    }

    if is_wide {
        [
            0x00, 0x7E, 0x42, 0x5A, 0x5A, 0x42, 0x7E, 0x42, 0x5A, 0x5A, 0x42, 0x7E, 0x00, 0x00,
            0x00, 0x00,
        ]
    } else {
        [
            0x00, 0x00, 0x7E, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x7E, 0x00, 0x00,
            0x00, 0x00,
        ]
    }
}

/// Compact 5×7 uppercase/lowercase/digit/punctuation glyph table.
fn ascii_5x7(byte: u8) -> [u8; 7] {
    match byte {
        b'!' => [0x08, 0x08, 0x08, 0x08, 0x08, 0x00, 0x08],
        b'"' => [0x14, 0x14, 0x14, 0x00, 0x00, 0x00, 0x00],
        b'#' => [0x14, 0x3E, 0x14, 0x14, 0x3E, 0x14, 0x00],
        b'$' => [0x08, 0x1E, 0x28, 0x1C, 0x0A, 0x3C, 0x08],
        b'%' => [0x32, 0x34, 0x08, 0x10, 0x2C, 0x0C, 0x00],
        b'&' => [0x18, 0x24, 0x18, 0x2A, 0x24, 0x1A, 0x00],
        b'\'' => [0x08, 0x08, 0x10, 0x00, 0x00, 0x00, 0x00],
        b'(' => [0x04, 0x08, 0x10, 0x10, 0x10, 0x08, 0x04],
        b')' => [0x10, 0x08, 0x04, 0x04, 0x04, 0x08, 0x10],
        b'*' => [0x08, 0x2A, 0x1C, 0x2A, 0x08, 0x00, 0x00],
        b'+' => [0x00, 0x08, 0x08, 0x3E, 0x08, 0x08, 0x00],
        b',' => [0x00, 0x00, 0x00, 0x00, 0x08, 0x08, 0x10],
        b'-' => [0x00, 0x00, 0x00, 0x3E, 0x00, 0x00, 0x00],
        b'.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18],
        b'/' => [0x02, 0x04, 0x08, 0x10, 0x20, 0x00, 0x00],
        b'0' => [0x1C, 0x22, 0x26, 0x2A, 0x32, 0x22, 0x1C],
        b'1' => [0x08, 0x18, 0x08, 0x08, 0x08, 0x08, 0x1C],
        b'2' => [0x1C, 0x22, 0x02, 0x0C, 0x10, 0x20, 0x3E],
        b'3' => [0x3E, 0x04, 0x08, 0x04, 0x02, 0x22, 0x1C],
        b'4' => [0x04, 0x0C, 0x14, 0x24, 0x3E, 0x04, 0x04],
        b'5' => [0x3E, 0x20, 0x3C, 0x02, 0x02, 0x22, 0x1C],
        b'6' => [0x0C, 0x10, 0x20, 0x3C, 0x22, 0x22, 0x1C],
        b'7' => [0x3E, 0x02, 0x04, 0x08, 0x10, 0x10, 0x10],
        b'8' => [0x1C, 0x22, 0x22, 0x1C, 0x22, 0x22, 0x1C],
        b'9' => [0x1C, 0x22, 0x22, 0x1E, 0x02, 0x04, 0x18],
        b':' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00],
        b';' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x08, 0x10],
        b'<' => [0x04, 0x08, 0x10, 0x20, 0x10, 0x08, 0x04],
        b'=' => [0x00, 0x00, 0x3E, 0x00, 0x3E, 0x00, 0x00],
        b'>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        b'?' => [0x1C, 0x22, 0x02, 0x0C, 0x08, 0x00, 0x08],
        b'@' => [0x1C, 0x22, 0x2E, 0x2A, 0x2E, 0x20, 0x1E],
        b'A' => [0x1C, 0x22, 0x22, 0x3E, 0x22, 0x22, 0x22],
        b'B' => [0x3C, 0x22, 0x22, 0x3C, 0x22, 0x22, 0x3C],
        b'C' => [0x1C, 0x22, 0x20, 0x20, 0x20, 0x22, 0x1C],
        b'D' => [0x38, 0x24, 0x22, 0x22, 0x22, 0x24, 0x38],
        b'E' => [0x3E, 0x20, 0x20, 0x3C, 0x20, 0x20, 0x3E],
        b'F' => [0x3E, 0x20, 0x20, 0x3C, 0x20, 0x20, 0x20],
        b'G' => [0x1C, 0x22, 0x20, 0x2E, 0x22, 0x22, 0x1E],
        b'H' => [0x22, 0x22, 0x22, 0x3E, 0x22, 0x22, 0x22],
        b'I' => [0x1C, 0x08, 0x08, 0x08, 0x08, 0x08, 0x1C],
        b'J' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x24, 0x18],
        b'K' => [0x22, 0x24, 0x28, 0x30, 0x28, 0x24, 0x22],
        b'L' => [0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0x3E],
        b'M' => [0x22, 0x36, 0x2A, 0x2A, 0x22, 0x22, 0x22],
        b'N' => [0x22, 0x32, 0x2A, 0x26, 0x22, 0x22, 0x22],
        b'O' => [0x1C, 0x22, 0x22, 0x22, 0x22, 0x22, 0x1C],
        b'P' => [0x3C, 0x22, 0x22, 0x3C, 0x20, 0x20, 0x20],
        b'Q' => [0x1C, 0x22, 0x22, 0x22, 0x2A, 0x24, 0x1A],
        b'R' => [0x3C, 0x22, 0x22, 0x3C, 0x28, 0x24, 0x22],
        b'S' => [0x1E, 0x20, 0x20, 0x1C, 0x02, 0x02, 0x3C],
        b'T' => [0x3E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x08],
        b'U' => [0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x1C],
        b'V' => [0x22, 0x22, 0x22, 0x22, 0x14, 0x14, 0x08],
        b'W' => [0x22, 0x22, 0x22, 0x2A, 0x2A, 0x36, 0x22],
        b'X' => [0x22, 0x22, 0x14, 0x08, 0x14, 0x22, 0x22],
        b'Y' => [0x22, 0x22, 0x14, 0x08, 0x08, 0x08, 0x08],
        b'Z' => [0x3E, 0x02, 0x04, 0x08, 0x10, 0x20, 0x3E],
        b'[' => [0x1C, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1C],
        b'\\' => [0x20, 0x10, 0x08, 0x04, 0x02, 0x00, 0x00],
        b']' => [0x1C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x1C],
        b'^' => [0x08, 0x14, 0x22, 0x00, 0x00, 0x00, 0x00],
        b'_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3E],
        b'`' => [0x10, 0x08, 0x04, 0x00, 0x00, 0x00, 0x00],
        b'a' => [0x00, 0x00, 0x1C, 0x02, 0x1E, 0x22, 0x1E],
        b'b' => [0x20, 0x20, 0x3C, 0x22, 0x22, 0x22, 0x3C],
        b'c' => [0x00, 0x00, 0x1C, 0x20, 0x20, 0x22, 0x1C],
        b'd' => [0x02, 0x02, 0x1E, 0x22, 0x22, 0x22, 0x1E],
        b'e' => [0x00, 0x00, 0x1C, 0x22, 0x3E, 0x20, 0x1C],
        b'f' => [0x0C, 0x12, 0x10, 0x3C, 0x10, 0x10, 0x10],
        b'g' => [0x00, 0x1E, 0x22, 0x22, 0x1E, 0x02, 0x1C],
        b'h' => [0x20, 0x20, 0x3C, 0x22, 0x22, 0x22, 0x22],
        b'i' => [0x08, 0x00, 0x18, 0x08, 0x08, 0x08, 0x1C],
        b'j' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x24, 0x18],
        b'k' => [0x20, 0x20, 0x24, 0x28, 0x30, 0x28, 0x24],
        b'l' => [0x18, 0x08, 0x08, 0x08, 0x08, 0x08, 0x1C],
        b'm' => [0x00, 0x00, 0x36, 0x2A, 0x2A, 0x2A, 0x22],
        b'n' => [0x00, 0x00, 0x3C, 0x22, 0x22, 0x22, 0x22],
        b'o' => [0x00, 0x00, 0x1C, 0x22, 0x22, 0x22, 0x1C],
        b'p' => [0x00, 0x3C, 0x22, 0x22, 0x3C, 0x20, 0x20],
        b'q' => [0x00, 0x1E, 0x22, 0x22, 0x1E, 0x02, 0x02],
        b'r' => [0x00, 0x00, 0x2C, 0x32, 0x20, 0x20, 0x20],
        b's' => [0x00, 0x00, 0x1E, 0x20, 0x1C, 0x02, 0x3C],
        b't' => [0x10, 0x10, 0x3C, 0x10, 0x10, 0x12, 0x0C],
        b'u' => [0x00, 0x00, 0x22, 0x22, 0x22, 0x26, 0x1A],
        b'v' => [0x00, 0x00, 0x22, 0x22, 0x22, 0x14, 0x08],
        b'w' => [0x00, 0x00, 0x22, 0x22, 0x2A, 0x2A, 0x14],
        b'x' => [0x00, 0x00, 0x22, 0x14, 0x08, 0x14, 0x22],
        b'y' => [0x00, 0x22, 0x22, 0x22, 0x1E, 0x02, 0x1C],
        b'z' => [0x00, 0x00, 0x3E, 0x04, 0x08, 0x10, 0x3E],
        b'{' => [0x06, 0x08, 0x08, 0x30, 0x08, 0x08, 0x06],
        b'|' => [0x08, 0x08, 0x08, 0x08, 0x08, 0x08, 0x08],
        b'}' => [0x30, 0x08, 0x08, 0x06, 0x08, 0x08, 0x30],
        b'~' => [0x00, 0x00, 0x14, 0x2A, 0x00, 0x00, 0x00],
        _ => [0x3E, 0x22, 0x22, 0x22, 0x22, 0x22, 0x3E],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_bitmap_atlas_rasterizes_and_tracks_dirty_region() {
        let mut atlas = GlyphAtlas::new(128, 128);
        let initial_dirty = atlas.take_dirty_region();
        assert!(initial_dirty.is_some());
        assert!(atlas.take_dirty_region().is_none());

        let key_a = GlyphKey::new('A', false, false, 14.0);
        let entry_a = atlas.rasterize(key_a);
        assert!(!entry_a.is_color);
        assert!(entry_a.size[0] > 0.0 && entry_a.size[1] > 0.0);
        assert!(entry_a.uv[2] > entry_a.uv[0] && entry_a.uv[3] > entry_a.uv[1]);

        let dirty = atlas.take_dirty_region().expect("dirty region recorded");
        assert!(dirty.width > 0 && dirty.height > 0);

        // Cache hit does not dirty the atlas
        let entry_a2 = atlas.rasterize(key_a);
        assert_eq!(entry_a, entry_a2);
        assert!(atlas.take_dirty_region().is_none());

        // Non-zero alpha pixels were actually written
        assert!(atlas.pixels().iter().any(|&b| b > 0));
    }

    #[test]
    fn atlas_grows_cleanly_when_full() {
        let mut atlas = GlyphAtlas::new(64, 64);
        let initial_gen = atlas.generation();
        for ch in '!'..='~' {
            let entry = atlas.rasterize(GlyphKey::new(ch, false, false, 16.0));
            assert!(entry.size[0] > 0.0);
        }
        assert!(atlas.width() > 64 || atlas.height() > 64);
        assert!(atlas.generation() > initial_gen);
        assert!(atlas.len() >= 90);
    }

    #[test]
    fn system_font_atlas_rasterizes_ascii_cjk_and_color_emoji() {
        let mut atlas = GlyphAtlas::with_system_fonts();
        let entry_h = atlas.rasterize(GlyphKey::new('H', false, false, 14.0));
        let entry_bold = atlas.rasterize(GlyphKey::new('H', true, false, 14.0));
        let entry_cjk = atlas.rasterize(GlyphKey::new('中', false, false, 14.0));
        let entry_rocket = atlas.rasterize(GlyphKey::new('🚀', false, false, 16.0));
        let entry_palette = atlas.rasterize(GlyphKey::new('🎨', false, false, 16.0));
        assert!(!entry_h.is_color);
        assert!(entry_h.size[0] > 0.0 && entry_h.size[1] > 0.0);
        assert!(entry_bold.size[0] > 0.0 && entry_bold.size[1] > 0.0);
        assert!(entry_cjk.size[0] > 0.0 && entry_cjk.size[1] > 0.0);
        assert!(entry_rocket.is_color, "expected Color Emoji plane for 🚀");
        assert!(entry_palette.is_color, "expected Color Emoji plane for 🎨");
        assert!(entry_rocket.size[0] > 0.0 && entry_rocket.size[1] <= 24.0);
        assert!(atlas.pixels().iter().any(|&b| b > 128));
        // Verify non-gray multi-channel color pixels in RGBA emoji atlas
        let has_chromatic = atlas
            .color_pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] > 128 && (px[0] != px[1] || px[1] != px[2]));
        assert!(
            has_chromatic,
            "expected chromatic RGBA pixels in color emoji atlas"
        );
    }
}
