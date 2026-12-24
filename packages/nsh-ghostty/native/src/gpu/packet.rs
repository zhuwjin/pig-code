//! Zero-JSON compact binary wire protocol (`GHFR` v2) for [`GpuScene`] frames.
//!
//! Designed for zero-copy GPU instance upload across Rust `wgpu`, HarmonyOS C-API / ArkTS GLES 3,
//! and JavaScript / Mini-Program WebGL 2 (`src/gpu/packet.ts`).
//!
//! ## Wire Layout (Little-Endian, Version 2)
//!
//! - **Header (64 bytes)**:
//!   - `0..4`   `magic`: `b"GHFR"`
//!   - `4..6`   `version`: `u16` (`2`)
//!   - `6..8`   `flags`: `u16` (`PACKET_FLAG_LIGATURES`, `PACKET_FLAG_HAS_IMAGES`, `PACKET_FLAG_HAS_POST_PROCESS`)
//!   - `8..16`  `revision`: `u64`
//!   - `16..18` `cols`: `u16`
//!   - `18..20` `rows`: `u16`
//!   - `20..24` `width`: `f32`
//!   - `24..28` `height`: `f32`
//!   - `28..32` `cell_width`: `f32`
//!   - `32..36` `line_height`: `f32`
//!   - `36..40` `padding`: `f32`
//!   - `40..56` `clear_color`: `[f32; 4]`
//!   - `56..60` `quad_count`: `u32`
//!   - `60..64` `glyph_run_count`: `u32`
//! - **Packed Quads (`quad_count * 48` bytes, starting at offset 64)**:
//!   - Matches [`QuadInstance`] byte-for-byte (`rect`, `color`, `kind`, `params`).
//! - **Packed Glyph Runs (`glyph_run_count` entries)**:
//!   - `col: u16`, `row: u16`, `x: f32`, `y: f32`, `color: [f32; 4]`, `flags: u32`,
//!     `text_byte_len: u32`, followed by `text_byte_len` UTF-8 bytes.
//! - **Optional Image Section (present iff `flags & PACKET_FLAG_HAS_IMAGES != 0`)**:
//!   - `texture_count: u32`, `placement_count: u32`
//!   - `texture_count` textures: `id: u32`, `generation: u64`, `width: u32`, `height: u32`,
//!     `rgba_len: u32` (`== width * height * 4`), followed by `rgba_len` RGBA8 bytes.
//!   - `placement_count` placements (52 bytes each): `image_id: u32`, `image_generation: u64`,
//!     `rect: [f32; 4]`, `uv_rect: [f32; 4]`, `layer: u8`, `pad: [u8; 3]`, `z_index: i32`.
//! - **Optional Post-Process Section (present iff `flags & PACKET_FLAG_HAS_POST_PROCESS != 0`)**:
//!   - `wgsl_byte_len: u32`, followed by `wgsl_byte_len` UTF-8 WGSL snippet bytes.

use std::sync::Arc;

use super::scene::{
    GpuGlyphRun, GpuImageLayer, GpuImagePlacement, GpuImageTexture, GpuScene, QuadInstance,
};

/// Four-byte magic prefix identifying a Ghostty GPU frame packet.
pub const PACKET_MAGIC: [u8; 4] = *b"GHFR";

/// Binary wire protocol version (`2`, supporting Kitty Graphics images, ligatures flag, and
/// optional post-process shader payload while staying zero-overhead for text-only frames).
pub const PACKET_VERSION: u16 = 2;

/// Header flag bit 0: OpenType programming ligatures enabled for text shaping.
pub const PACKET_FLAG_LIGATURES: u16 = 1 << 0;

/// Header flag bit 1: Packet contains an inline Kitty Graphics image section after glyph runs.
pub const PACKET_FLAG_HAS_IMAGES: u16 = 1 << 1;

/// Header flag bit 2: Packet contains an optional custom post-process WGSL snippet.
pub const PACKET_FLAG_HAS_POST_PROCESS: u16 = 1 << 2;

/// Fixed byte length of the `GHFR` packet header.
pub const PACKET_HEADER_LEN: usize = 64;

/// Fixed byte header per serialized [`GpuGlyphRun`] entry before its UTF-8 text payload.
pub const GLYPH_RUN_HEADER_LEN: usize = 36;

/// Fixed byte header per serialized [`GpuImageTexture`] entry before its RGBA8 payload.
pub const IMAGE_TEXTURE_HEADER_LEN: usize = 24;

/// Fixed byte length per serialized [`GpuImagePlacement`] entry.
pub const IMAGE_PLACEMENT_LEN: usize = 52;

/// Safety cap per decoded image texture payload (64 MiB) preventing forged-packet OOM.
const MAX_IMAGE_RGBA_BYTES: usize = 64 * 1024 * 1024;

/// Safety cap on decoded post-process shader source length (256 KiB).
const MAX_POST_PROCESS_WGSL_BYTES: usize = 256 * 1024;

/// Encode a [`GpuScene`] into a compact little-endian `GHFR` v2 binary packet.
///
/// Text-only frames without Kitty Graphics images or custom post-processing emit zero extra
/// trailing sections to keep 120Hz frame wire size minimal.
pub fn encode_packet(scene: &GpuScene) -> Vec<u8> {
    let has_images = !scene.images.is_empty() || !scene.image_textures.is_empty();
    let post_wgsl = scene
        .post_process_wgsl
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut flags: u16 = 0;
    if scene.ligatures {
        flags |= PACKET_FLAG_LIGATURES;
    }
    if has_images {
        flags |= PACKET_FLAG_HAS_IMAGES;
    }
    if post_wgsl.is_some() {
        flags |= PACKET_FLAG_HAS_POST_PROCESS;
    }

    let quad_bytes = scene.quads.len().saturating_mul(QuadInstance::BYTE_LEN);
    let glyph_bytes: usize = scene
        .glyph_runs
        .iter()
        .map(|run| GLYPH_RUN_HEADER_LEN.saturating_add(run.text.len()))
        .fold(0usize, usize::saturating_add);
    let image_bytes: usize = if has_images {
        let tex_bytes: usize = scene
            .image_textures
            .iter()
            .map(|t| IMAGE_TEXTURE_HEADER_LEN.saturating_add(t.rgba.len()))
            .fold(0usize, usize::saturating_add);
        let place_bytes = scene.images.len().saturating_mul(IMAGE_PLACEMENT_LEN);
        8usize.saturating_add(tex_bytes).saturating_add(place_bytes)
    } else {
        0
    };
    let post_bytes: usize = post_wgsl.map_or(0, |s| 4usize.saturating_add(s.len()));

    let total_len = PACKET_HEADER_LEN
        .saturating_add(quad_bytes)
        .saturating_add(glyph_bytes)
        .saturating_add(image_bytes)
        .saturating_add(post_bytes);
    let mut out = Vec::with_capacity(total_len);

    // 64-byte header
    out.extend_from_slice(&PACKET_MAGIC);
    out.extend_from_slice(&PACKET_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&scene.revision.to_le_bytes());
    out.extend_from_slice(&scene.cols.to_le_bytes());
    out.extend_from_slice(&scene.rows.to_le_bytes());
    out.extend_from_slice(&scene.width.to_le_bytes());
    out.extend_from_slice(&scene.height.to_le_bytes());
    out.extend_from_slice(&scene.cell_width.to_le_bytes());
    out.extend_from_slice(&scene.line_height.to_le_bytes());
    out.extend_from_slice(&scene.padding.to_le_bytes());
    for c in scene.clear_color {
        out.extend_from_slice(&c.to_le_bytes());
    }
    let quad_count = u32::try_from(scene.quads.len()).unwrap_or(u32::MAX);
    let run_count = u32::try_from(scene.glyph_runs.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&quad_count.to_le_bytes());
    out.extend_from_slice(&run_count.to_le_bytes());
    debug_assert_eq!(out.len(), PACKET_HEADER_LEN);

    // Packed 48-byte QuadInstance array
    for quad in scene.quads.iter().take(quad_count as usize) {
        out.extend_from_slice(&quad.to_le_bytes());
    }

    // Packed GpuGlyphRun entries
    for run in scene.glyph_runs.iter().take(run_count as usize) {
        let text_bytes = run.text.as_bytes();
        let text_len = u32::try_from(text_bytes.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&run.col.to_le_bytes());
        out.extend_from_slice(&run.row.to_le_bytes());
        out.extend_from_slice(&run.x.to_le_bytes());
        out.extend_from_slice(&run.y.to_le_bytes());
        for c in run.color {
            out.extend_from_slice(&c.to_le_bytes());
        }
        out.extend_from_slice(&run.flags.to_le_bytes());
        out.extend_from_slice(&text_len.to_le_bytes());
        out.extend_from_slice(&text_bytes[..text_len as usize]);
    }

    // Optional Kitty Graphics image section (v2)
    if has_images {
        let tex_count = u32::try_from(scene.image_textures.len()).unwrap_or(u32::MAX);
        let place_count = u32::try_from(scene.images.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&tex_count.to_le_bytes());
        out.extend_from_slice(&place_count.to_le_bytes());

        for tex in scene.image_textures.iter().take(tex_count as usize) {
            let rgba_len = u32::try_from(tex.rgba.len()).unwrap_or(u32::MAX);
            out.extend_from_slice(&tex.id.to_le_bytes());
            out.extend_from_slice(&tex.generation.to_le_bytes());
            out.extend_from_slice(&tex.width.to_le_bytes());
            out.extend_from_slice(&tex.height.to_le_bytes());
            out.extend_from_slice(&rgba_len.to_le_bytes());
            out.extend_from_slice(&tex.rgba[..rgba_len as usize]);
        }

        for p in scene.images.iter().take(place_count as usize) {
            out.extend_from_slice(&p.image_id.to_le_bytes());
            out.extend_from_slice(&p.image_generation.to_le_bytes());
            for v in p.rect {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for v in p.uv_rect {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.push(p.layer.as_u8());
            out.extend_from_slice(&[0u8; 3]);
            out.extend_from_slice(&p.z_index.to_le_bytes());
        }
    }

    // Optional custom post-process WGSL snippet (v2)
    if let Some(wgsl) = post_wgsl {
        let wgsl_bytes = wgsl.as_bytes();
        let wgsl_len = u32::try_from(wgsl_bytes.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&wgsl_len.to_le_bytes());
        out.extend_from_slice(&wgsl_bytes[..wgsl_len as usize]);
    }

    out
}

/// Decode a little-endian `GHFR` v2 binary packet back into a [`GpuScene`].
///
/// Fully bounds-checked and allocation-safe: malformed, truncated, or fuzzed inputs always return
/// `Err(...)` and never panic or over-allocate.
pub fn decode_packet(bytes: &[u8]) -> Result<GpuScene, String> {
    if bytes.len() < PACKET_HEADER_LEN {
        return Err(format!(
            "packet too short: got {} bytes, need at least {PACKET_HEADER_LEN}",
            bytes.len()
        ));
    }

    if bytes[0..4] != PACKET_MAGIC {
        return Err("invalid GHFR packet magic".to_string());
    }

    let version = read_u16(bytes, 4)?;
    if version != PACKET_VERSION {
        return Err(format!(
            "unsupported GHFR packet version {version} (expected {PACKET_VERSION})"
        ));
    }
    let flags = read_u16(bytes, 6)?;
    let revision = read_u64(bytes, 8)?;
    let cols = read_u16(bytes, 16)?;
    let rows = read_u16(bytes, 18)?;
    let width = read_f32(bytes, 20)?;
    let height = read_f32(bytes, 24)?;
    let cell_width = read_f32(bytes, 28)?;
    let line_height = read_f32(bytes, 32)?;
    let padding = read_f32(bytes, 36)?;
    let clear_color = [
        read_f32(bytes, 40)?,
        read_f32(bytes, 44)?,
        read_f32(bytes, 48)?,
        read_f32(bytes, 52)?,
    ];
    let quad_count = read_u32(bytes, 56)? as usize;
    let glyph_run_count = read_u32(bytes, 60)? as usize;

    let mut offset = PACKET_HEADER_LEN;

    let quad_bytes_needed = quad_count
        .checked_mul(QuadInstance::BYTE_LEN)
        .ok_or_else(|| "quad_count overflow".to_string())?;
    let remaining_after_header = bytes.len() - offset;
    if quad_bytes_needed > remaining_after_header {
        return Err(format!(
            "truncated quad section: need {quad_bytes_needed} bytes, only {remaining_after_header} left"
        ));
    }

    let mut quads = Vec::with_capacity(quad_count);
    for _ in 0..quad_count {
        let slice = &bytes[offset..offset + QuadInstance::BYTE_LEN];
        let arr: [u8; QuadInstance::BYTE_LEN] = slice
            .try_into()
            .map_err(|_| "failed to slice QuadInstance".to_string())?;
        quads.push(QuadInstance::from_le_bytes(arr));
        offset += QuadInstance::BYTE_LEN;
    }

    let remaining_for_runs = bytes.len() - offset;
    let min_run_bytes = glyph_run_count
        .checked_mul(GLYPH_RUN_HEADER_LEN)
        .ok_or_else(|| "glyph_run_count overflow".to_string())?;
    if min_run_bytes > remaining_for_runs {
        return Err(format!(
            "truncated glyph run section: need at least {min_run_bytes} bytes, only {remaining_for_runs} left"
        ));
    }

    let mut glyph_runs = Vec::with_capacity(glyph_run_count);
    for idx in 0..glyph_run_count {
        let end_header = offset
            .checked_add(GLYPH_RUN_HEADER_LEN)
            .ok_or_else(|| "glyph run header offset overflow".to_string())?;
        if end_header > bytes.len() {
            return Err(format!("truncated glyph run #{idx} header"));
        }

        let col = read_u16(bytes, offset)?;
        let row = read_u16(bytes, offset + 2)?;
        let x = read_f32(bytes, offset + 4)?;
        let y = read_f32(bytes, offset + 8)?;
        let color = [
            read_f32(bytes, offset + 12)?,
            read_f32(bytes, offset + 16)?,
            read_f32(bytes, offset + 20)?,
            read_f32(bytes, offset + 24)?,
        ];
        let run_flags = read_u32(bytes, offset + 28)?;
        let text_len = read_u32(bytes, offset + 32)? as usize;
        offset = end_header;

        let text_end = offset
            .checked_add(text_len)
            .ok_or_else(|| format!("glyph run #{idx} text length overflow"))?;
        if text_end > bytes.len() {
            return Err(format!(
                "truncated glyph run #{idx} text: need {text_len} bytes, only {} left",
                bytes.len() - offset
            ));
        }

        let text_str = std::str::from_utf8(&bytes[offset..text_end])
            .map_err(|e| format!("invalid UTF-8 in glyph run #{idx}: {e}"))?;
        offset = text_end;

        glyph_runs.push(GpuGlyphRun {
            col,
            row,
            x,
            y,
            color,
            flags: run_flags,
            text: text_str.to_owned(),
        });
    }

    let ligatures = (flags & PACKET_FLAG_LIGATURES) != 0;

    let mut image_textures = Vec::new();
    let mut images = Vec::new();
    if (flags & PACKET_FLAG_HAS_IMAGES) != 0 {
        let header_end = offset
            .checked_add(8)
            .ok_or_else(|| "image section header offset overflow".to_string())?;
        if header_end > bytes.len() {
            return Err("truncated GHFR v2 image section header".to_string());
        }
        let tex_count = read_u32(bytes, offset)? as usize;
        let place_count = read_u32(bytes, offset + 4)? as usize;
        offset = header_end;

        let min_tex_bytes = tex_count
            .checked_mul(IMAGE_TEXTURE_HEADER_LEN)
            .ok_or_else(|| "image texture count overflow".to_string())?;
        let min_place_bytes = place_count
            .checked_mul(IMAGE_PLACEMENT_LEN)
            .ok_or_else(|| "image placement count overflow".to_string())?;
        let min_total_image_bytes = min_tex_bytes
            .checked_add(min_place_bytes)
            .ok_or_else(|| "image section byte size overflow".to_string())?;
        if min_total_image_bytes > bytes.len() - offset {
            return Err(format!(
                "truncated GHFR v2 image section: need at least {min_total_image_bytes} bytes, only {} left",
                bytes.len() - offset
            ));
        }

        image_textures.reserve(tex_count);
        for idx in 0..tex_count {
            let end_hdr = offset
                .checked_add(IMAGE_TEXTURE_HEADER_LEN)
                .ok_or_else(|| "image texture header offset overflow".to_string())?;
            if end_hdr > bytes.len() {
                return Err(format!("truncated image texture #{idx} header"));
            }
            let id = read_u32(bytes, offset)?;
            let generation = read_u64(bytes, offset + 4)?;
            let tex_w = read_u32(bytes, offset + 12)?;
            let tex_h = read_u32(bytes, offset + 16)?;
            let rgba_len = read_u32(bytes, offset + 20)? as usize;
            offset = end_hdr;

            let expected_rgba = (tex_w as usize)
                .checked_mul(tex_h as usize)
                .and_then(|px| px.checked_mul(4))
                .ok_or_else(|| format!("image texture #{idx} dimensions overflow"))?;
            if tex_w == 0 || tex_h == 0 || rgba_len != expected_rgba {
                return Err(format!(
                    "invalid image texture #{idx}: dims {tex_w}x{tex_h} do not match rgba_len {rgba_len}"
                ));
            }
            if rgba_len > MAX_IMAGE_RGBA_BYTES {
                return Err(format!(
                    "image texture #{idx} exceeds max size ({rgba_len} > {MAX_IMAGE_RGBA_BYTES})"
                ));
            }
            let rgba_end = offset
                .checked_add(rgba_len)
                .ok_or_else(|| format!("image texture #{idx} payload offset overflow"))?;
            if rgba_end > bytes.len() {
                return Err(format!(
                    "truncated image texture #{idx} pixels: need {rgba_len} bytes, only {} left",
                    bytes.len() - offset
                ));
            }
            let rgba: Arc<[u8]> = Arc::from(&bytes[offset..rgba_end]);
            offset = rgba_end;

            image_textures.push(GpuImageTexture {
                id,
                generation,
                width: tex_w,
                height: tex_h,
                rgba,
            });
        }

        let place_bytes_needed = place_count
            .checked_mul(IMAGE_PLACEMENT_LEN)
            .ok_or_else(|| "image placement byte length overflow".to_string())?;
        if place_bytes_needed > bytes.len() - offset {
            return Err(format!(
                "truncated image placements: need {place_bytes_needed} bytes, only {} left",
                bytes.len() - offset
            ));
        }

        images.reserve(place_count);
        for idx in 0..place_count {
            let image_id = read_u32(bytes, offset)?;
            let image_generation = read_u64(bytes, offset + 4)?;
            let rect = [
                read_f32(bytes, offset + 12)?,
                read_f32(bytes, offset + 16)?,
                read_f32(bytes, offset + 20)?,
                read_f32(bytes, offset + 24)?,
            ];
            let uv_rect = [
                read_f32(bytes, offset + 28)?,
                read_f32(bytes, offset + 32)?,
                read_f32(bytes, offset + 36)?,
                read_f32(bytes, offset + 40)?,
            ];
            let layer_raw = bytes[offset + 44];
            let layer = GpuImageLayer::from_u8(layer_raw).ok_or_else(|| {
                format!("invalid image layer discriminant {layer_raw} in placement #{idx}")
            })?;
            let z_index = read_i32(bytes, offset + 48)?;
            offset += IMAGE_PLACEMENT_LEN;

            images.push(GpuImagePlacement {
                image_id,
                image_generation,
                rect,
                uv_rect,
                layer,
                z_index,
            });
        }
    }

    let mut post_process_wgsl = None;
    if (flags & PACKET_FLAG_HAS_POST_PROCESS) != 0 {
        let len_end = offset
            .checked_add(4)
            .ok_or_else(|| "post-process length offset overflow".to_string())?;
        if len_end > bytes.len() {
            return Err("truncated GHFR v2 post-process WGSL length".to_string());
        }
        let wgsl_len = read_u32(bytes, offset)? as usize;
        offset = len_end;
        if wgsl_len > MAX_POST_PROCESS_WGSL_BYTES {
            return Err(format!(
                "post-process WGSL exceeds max size ({wgsl_len} > {MAX_POST_PROCESS_WGSL_BYTES})"
            ));
        }
        let wgsl_end = offset
            .checked_add(wgsl_len)
            .ok_or_else(|| "post-process WGSL offset overflow".to_string())?;
        if wgsl_end > bytes.len() {
            return Err(format!(
                "truncated GHFR v2 post-process WGSL: need {wgsl_len} bytes, only {} left",
                bytes.len() - offset
            ));
        }
        let wgsl_str = std::str::from_utf8(&bytes[offset..wgsl_end])
            .map_err(|e| format!("invalid UTF-8 in post-process WGSL: {e}"))?;
        offset = wgsl_end;
        if !wgsl_str.is_empty() {
            post_process_wgsl = Some(wgsl_str.to_owned());
        }
    }

    if offset != bytes.len() {
        return Err(format!(
            "unexpected trailing bytes in GHFR packet: {} extra bytes",
            bytes.len() - offset
        ));
    }

    Ok(GpuScene {
        revision,
        cols,
        rows,
        width,
        height,
        cell_width,
        line_height,
        padding,
        clear_color,
        quads,
        glyph_runs,
        ligatures,
        images,
        image_textures,
        post_process_wgsl,
    })
}

#[inline]
fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| format!("unexpected EOF reading u16 at {offset}"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| format!("unexpected EOF reading u32 at {offset}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| format!("unexpected EOF reading i32 at {offset}"))?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, String> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| format!("unexpected EOF reading u64 at {offset}"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[inline]
fn read_f32(bytes: &[u8], offset: usize) -> Result<f32, String> {
    Ok(f32::from_bits(read_u32(bytes, offset)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::scene::{
        GLYPH_FLAG_BOLD, GLYPH_FLAG_WIDE, QUAD_KIND_CURLY_UNDERLINE, QUAD_KIND_HOLLOW_BORDER,
        QUAD_KIND_ROUNDED_PILL, QUAD_KIND_SOLID_RECT,
    };

    #[test]
    fn roundtrip_complex_v2_scene_with_unicode_images_and_post_process() {
        let rgba: Arc<[u8]> = Arc::from(vec![
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 200,
        ]);
        let scene = GpuScene {
            revision: 42,
            cols: 120,
            rows: 40,
            width: 976.0,
            height: 736.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            clear_color: [0.086, 0.098, 0.133, 1.0],
            quads: vec![
                QuadInstance {
                    rect: [8.0, 8.0, 96.0, 18.0],
                    color: [0.2, 0.3, 0.5, 1.0],
                    kind: QUAD_KIND_SOLID_RECT,
                    params: [0.0, 0.0, 0.0],
                },
                QuadInstance {
                    rect: [8.0, 24.0, 64.0, 3.0],
                    color: [0.95, 0.2, 0.25, 1.0],
                    kind: QUAD_KIND_CURLY_UNDERLINE,
                    params: [1.2, 6.0, 0.0],
                },
                QuadInstance {
                    rect: [16.0, 26.0, 8.0, 18.0],
                    color: [0.53, 0.75, 0.82, 1.0],
                    kind: QUAD_KIND_HOLLOW_BORDER,
                    params: [1.5, 0.0, 0.0],
                },
                QuadInstance {
                    rect: [968.0, 40.0, 4.0, 80.0],
                    color: [1.0, 1.0, 1.0, 0.35],
                    kind: QUAD_KIND_ROUNDED_PILL,
                    params: [2.0, 0.0, 0.0],
                },
            ],
            glyph_runs: vec![
                GpuGlyphRun {
                    col: 0,
                    row: 0,
                    x: 8.0,
                    y: 8.0,
                    color: [0.85, 0.87, 0.91, 1.0],
                    flags: GLYPH_FLAG_BOLD,
                    text: "Hello -> => !== GPU!".to_string(),
                },
                GpuGlyphRun {
                    col: 0,
                    row: 1,
                    x: 8.0,
                    y: 26.0,
                    color: [0.6, 0.9, 0.6, 1.0],
                    flags: GLYPH_FLAG_WIDE,
                    text: "中文🚀🎨日本語".to_string(),
                },
            ],
            ligatures: true,
            images: vec![
                GpuImagePlacement {
                    image_id: 9,
                    image_generation: 3,
                    rect: [16.0, 48.0, 64.0, 36.0],
                    uv_rect: [0.0, 0.0, 1.0, 1.0],
                    layer: GpuImageLayer::BelowText,
                    z_index: -5,
                },
                GpuImagePlacement {
                    image_id: 9,
                    image_generation: 3,
                    rect: [96.0, 48.0, 32.0, 32.0],
                    uv_rect: [0.25, 0.25, 0.75, 0.75],
                    layer: GpuImageLayer::AboveText,
                    z_index: 12,
                },
            ],
            image_textures: vec![GpuImageTexture {
                id: 9,
                generation: 3,
                width: 2,
                height: 2,
                rgba,
            }],
            post_process_wgsl: Some("crt".to_string()),
        };

        let bytes = encode_packet(&scene);
        assert_eq!(&bytes[0..4], b"GHFR");
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), PACKET_VERSION);
        let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
        assert_ne!(flags & PACKET_FLAG_LIGATURES, 0);
        assert_ne!(flags & PACKET_FLAG_HAS_IMAGES, 0);
        assert_ne!(flags & PACKET_FLAG_HAS_POST_PROCESS, 0);

        let decoded = decode_packet(&bytes).expect("v2 roundtrip decode succeeds");
        assert_eq!(decoded, scene);
    }

    #[test]
    fn decode_rejects_obsolete_v1_packets() {
        let base_scene = GpuScene {
            revision: 11,
            cols: 80,
            rows: 24,
            width: 656.0,
            height: 448.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 8.0,
            clear_color: [0.1, 0.1, 0.12, 1.0],
            quads: vec![QuadInstance {
                rect: [8.0, 8.0, 80.0, 18.0],
                color: [0.3, 0.4, 0.5, 1.0],
                kind: QUAD_KIND_SOLID_RECT,
                params: [0.0; 3],
            }],
            glyph_runs: vec![GpuGlyphRun {
                col: 0,
                row: 0,
                x: 8.0,
                y: 8.0,
                color: [1.0, 1.0, 1.0, 1.0],
                flags: 0,
                text: "obsolete v1 frame".to_string(),
            }],
            ..Default::default()
        };

        // Construct an obsolete GHFR v1 wire packet (version = 1, flags = 0)
        let mut v1_bytes = encode_packet(&base_scene);
        v1_bytes[4..6].copy_from_slice(&1u16.to_le_bytes());
        v1_bytes[6..8].copy_from_slice(&0u16.to_le_bytes());

        let err = decode_packet(&v1_bytes).expect_err("obsolete GHFR v1 packet must be rejected");
        assert!(
            err.contains("unsupported GHFR packet version 1 (expected 2)"),
            "unexpected error message: {err}"
        );
    }

    #[test]
    fn malformed_and_forged_v2_packets_return_err_never_panic() {
        // Empty and short packets
        assert!(decode_packet(&[]).is_err());
        assert!(decode_packet(b"GHFR").is_err());
        assert!(decode_packet(&[0u8; 63]).is_err());

        // Wrong magic
        let mut bad_magic = vec![0u8; 64];
        bad_magic[0..4].copy_from_slice(b"NOPE");
        assert!(decode_packet(&bad_magic).is_err());

        // Unsupported versions (0, obsolete 1, future 99)
        for bad_version in [0u16, 1, 99] {
            let mut bad_ver = vec![0u8; 64];
            bad_ver[0..4].copy_from_slice(b"GHFR");
            bad_ver[4..6].copy_from_slice(&bad_version.to_le_bytes());
            assert!(decode_packet(&bad_ver).is_err());
        }

        // Forged u32::MAX quad count (must not OOM!)
        let mut oom_quads = vec![0u8; 64];
        oom_quads[0..4].copy_from_slice(b"GHFR");
        oom_quads[4..6].copy_from_slice(&2u16.to_le_bytes());
        oom_quads[56..60].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_packet(&oom_quads).is_err());

        // Forged u32::MAX glyph run count (must not OOM!)
        let mut oom_runs = vec![0u8; 64];
        oom_runs[0..4].copy_from_slice(b"GHFR");
        oom_runs[4..6].copy_from_slice(&2u16.to_le_bytes());
        oom_runs[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_packet(&oom_runs).is_err());

        // Forged v2 image count (must not OOM!)
        let mut oom_imgs = vec![0u8; 72];
        oom_imgs[0..4].copy_from_slice(b"GHFR");
        oom_imgs[4..6].copy_from_slice(&2u16.to_le_bytes());
        oom_imgs[6..8].copy_from_slice(&PACKET_FLAG_HAS_IMAGES.to_le_bytes());
        oom_imgs[64..68].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_packet(&oom_imgs).is_err());

        // Valid v2 scene with image + post-process: test truncation at EVERY byte prefix
        let valid = encode_packet(&GpuScene {
            revision: 1,
            cols: 10,
            rows: 2,
            width: 80.0,
            height: 36.0,
            cell_width: 8.0,
            line_height: 18.0,
            padding: 0.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            quads: Vec::new(),
            glyph_runs: vec![GpuGlyphRun {
                col: 0,
                row: 0,
                x: 0.0,
                y: 0.0,
                color: [1.0, 1.0, 1.0, 1.0],
                flags: 0,
                text: "AB".to_string(),
            }],
            ligatures: false,
            images: vec![GpuImagePlacement {
                image_id: 1,
                image_generation: 1,
                rect: [0.0, 0.0, 8.0, 8.0],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                layer: GpuImageLayer::AboveText,
                z_index: 0,
            }],
            image_textures: vec![GpuImageTexture {
                id: 1,
                generation: 1,
                width: 1,
                height: 1,
                rgba: Arc::from([255u8, 0, 0, 255]),
            }],
            post_process_wgsl: Some("crt".to_string()),
        });

        for cut in 0..valid.len() {
            assert!(
                decode_packet(&valid[..cut]).is_err(),
                "prefix len {cut} should fail decode"
            );
        }

        // Trailing garbage rejected
        let mut trailing = valid.clone();
        trailing.push(0x42);
        assert!(decode_packet(&trailing).is_err());

        // Corrupt UTF-8 in post-process payload
        let mut bad_utf8 = valid.clone();
        let n = bad_utf8.len();
        bad_utf8[n - 2] = 0xff;
        bad_utf8[n - 1] = 0xfe;
        assert!(decode_packet(&bad_utf8).is_err());
    }
}
