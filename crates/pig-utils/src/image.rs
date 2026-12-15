//! Image helpers shared by the engine's ReadMediaFile tool and the GUI's
//! paste/attachment paths: magic-byte sniffing, model-budget-friendly
//! compression (2000px longest edge, PNG/JPEG fallback), TIFF normalization,
//! dimension probing, and a hand-rolled base64.

/// Image magic-byte sniffing (reads the file header, does not trust the extension): returns the mime on a hit, None otherwise.
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Inverse of base64_encode (hand-rolled counterpart; ignores whitespace,
/// errors on other non-alphabet characters). A byte lookup keeps rehydration
/// and PDF estimation linear even for multi-megabyte media.
pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const INVALID: u8 = 0xFF;
    const DECODE: [u8; 256] = {
        let mut table = [INVALID; 256];
        let mut index = 0;
        while index < 64 {
            table[ALPHABET[index] as usize] = index as u8;
            index += 1;
        }
        table
    };
    let mut values = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let byte = match ch {
            '=' | '\n' | '\r' | ' ' => continue,
            _ if ch.is_ascii() => ch as u8,
            _ => {
                return Err(format!("invalid base64 character: {ch:?}"));
            }
        };
        let value = DECODE[byte as usize];
        if value == INVALID {
            return Err(format!("invalid base64 character: {ch:?}"));
        }
        values.push(value as u32);
    }
    if values.len() % 4 == 1 {
        return Err("truncated base64 input".to_string());
    }
    let mut out = Vec::with_capacity(values.len() / 4 * 3);
    for chunk in values.chunks(4) {
        let n = (chunk[0] << 18)
            | ((*chunk.get(1).unwrap_or(&0)) << 12)
            | ((*chunk.get(2).unwrap_or(&0)) << 6)
            | (*chunk.get(3).unwrap_or(&0));
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

/// Standard base64 with padding (hand-rolled: the workspace keeps a zero-dep
/// stance on trivial codecs)
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Convert raw TIFF bytes to PNG without scaling, to normalize the format for the clipboard paste entry point.
/// Dimensions are read before decoding so oversized TIFFs do not hog memory at the decode stage.
/// Error messages are English constants (model channel: they enter context verbatim as tool results / paste-failure notices).
pub fn convert_tiff_to_png(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    if bytes.len() as u64 > MAX_MEDIA_FILE_BYTES {
        return Err(format!(
            "TIFF file exceeds the {}MB limit",
            MAX_MEDIA_FILE_BYTES / 1024 / 1024
        ));
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("Failed to parse TIFF: {e}"))?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|e| format!("Failed to read TIFF dimensions: {e}"))?;
    if width == 0 || height == 0 {
        return Err("Invalid TIFF dimensions".to_string());
    }
    if width as u64 * height as u64 > MAX_MEDIA_PIXELS {
        return Err(format!("TIFF image too large ({width}×{height})"));
    }
    let image = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("Failed to parse TIFF: {e}"))?
        .decode()
        .map_err(|e| format!("Failed to decode TIFF: {e}"))?;
    let mut output = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut output, image::ImageFormat::Png)
        .map_err(|e| format!("Failed to encode TIFF as PNG: {e}"))?;
    Ok((output.into_inner(), width, height))
}

/// Media file size/pixel caps (shared by ReadMediaFile and paste sending)
pub const MAX_MEDIA_FILE_BYTES: u64 = 100 * 1024 * 1024;
/// Total-pixel cap applied before any full decode (memory guard)
pub const MAX_MEDIA_PIXELS: u64 = 100_000_000;
/// Default scaling to a 2000px longest edge (no scaling when full_resolution=true)
const MEDIA_MAX_EDGE: u32 = 2000;
/// PNG output over 1MB without real transparency → fall back to JPEG q85
/// (shared by the scaled and unscaled encoding paths).
pub const MAX_PNG_BYTES: usize = 1024 * 1024;

/// Decode at most `max_decoded_bytes` bytes from the beginning of a base64 string.
/// Used to probe image headers (PNG/GIF/WebP/JPEG dimensions) without allocating
/// and decoding multi-megabyte image payloads on every token-estimate pass.
pub fn base64_decode_prefix(text: &str, max_decoded_bytes: usize) -> Result<Vec<u8>, String> {
    if max_decoded_bytes == 0 {
        return Ok(Vec::new());
    }
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const INVALID: u8 = 0xFF;
    const DECODE: [u8; 256] = {
        let mut table = [INVALID; 256];
        let mut index = 0;
        while index < 64 {
            table[ALPHABET[index] as usize] = index as u8;
            index += 1;
        }
        table
    };
    let mut out = Vec::with_capacity(max_decoded_bytes.min(text.len() / 4 * 3 + 3));
    let mut quad = [0u32; 4];
    let mut qlen = 0usize;
    for ch in text.chars() {
        let byte = match ch {
            '=' | '\n' | '\r' | ' ' => continue,
            _ if ch.is_ascii() => ch as u8,
            _ => return Err(format!("invalid base64 character: {ch:?}")),
        };
        let value = DECODE[byte as usize];
        if value == INVALID {
            return Err(format!("invalid base64 character: {ch:?}"));
        }
        quad[qlen] = value as u32;
        qlen += 1;
        if qlen == 4 {
            let n = (quad[0] << 18) | (quad[1] << 12) | (quad[2] << 6) | quad[3];
            out.push((n >> 16) as u8);
            if out.len() >= max_decoded_bytes {
                return Ok(out);
            }
            out.push((n >> 8) as u8);
            if out.len() >= max_decoded_bytes {
                return Ok(out);
            }
            out.push(n as u8);
            if out.len() >= max_decoded_bytes {
                return Ok(out);
            }
            qlen = 0;
        }
    }
    if qlen == 1 {
        return Err("truncated base64 input".to_string());
    }
    if qlen >= 2 && out.len() < max_decoded_bytes {
        let n = (quad[0] << 18) | (quad[1] << 12) | (if qlen > 2 { quad[2] << 6 } else { 0 });
        out.push((n >> 16) as u8);
        if qlen > 2 && out.len() < max_decoded_bytes {
            out.push((n >> 8) as u8);
        }
    }
    Ok(out)
}

/// Probe image pixel dimensions directly from a base64-encoded payload while
/// decoding only the small header prefix (64B for PNG/GIF/WebP, 32KB for JPEG).
pub fn image_dimensions_from_base64(data_base64: &str) -> Option<(u32, u32)> {
    let head = base64_decode_prefix(data_base64, 64).ok()?;
    if let Some(dims) = image_dimensions(&head) {
        return Some(dims);
    }
    // JPEG SOF markers can appear after EXIF/ICC segments; try a bounded 32KB prefix first.
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        if let Ok(prefix) = base64_decode_prefix(data_base64, 32 * 1024) {
            if let Some(dims) = image_dimensions(&prefix) {
                return Some(dims);
            }
        }
    }
    let full = base64_decode(data_base64).ok()?;
    image_dimensions(&full)
}

/// True only when the image actually contains at least one non-opaque pixel (`alpha < 255`).
/// Opaque RGBA screenshots (very common from OS/browser capture) return `false`.
fn has_real_transparency(image: &image::DynamicImage) -> bool {
    if !image.color().has_alpha() {
        return false;
    }
    image.to_rgba8().pixels().any(|p| p[3] < 255)
}

/// Compression product (the image that enters the model budget)
pub struct CompressedImage {
    pub bytes: Vec<u8>,
    pub media_type: String,
    pub width: u32,
    pub height: u32,
}

/// Budget-friendly encoding of a decoded image: proportional scaling to a 2000px longest edge (small ones untouched);
/// alpha present or source is PNG/GIF/WebP → PNG; otherwise JPEG q85; PNG over 4MB without alpha → JPEG fallback.
/// Shared by ReadMediaFile (after the region crop) and paste sending.
pub fn encode_image_for_model(
    mut image: image::DynamicImage,
    source_mime: &str,
) -> Result<CompressedImage, String> {
    let (mut w, mut h) = (image.width(), image.height());
    if w.max(h) > MEDIA_MAX_EDGE {
        let scale = MEDIA_MAX_EDGE as f32 / w.max(h) as f32;
        let (nw, nh) = (
            (w as f32 * scale).round().max(1.) as u32,
            (h as f32 * scale).round().max(1.) as u32,
        );
        image = image.resize(nw, nh, image::imageops::FilterType::Triangle);
        w = nw;
        h = nh;
    }
    if w as u64 * h as u64 > MAX_MEDIA_PIXELS {
        return Err(format!(
            "Image too large ({w}×{h}); crop a section with the region parameter"
        ));
    }
    let has_alpha = has_real_transparency(&image);
    let prefer_png = has_alpha || matches!(source_mime, "image/png" | "image/gif" | "image/webp");
    let mut media_type = if prefer_png {
        "image/png"
    } else {
        "image/jpeg"
    };
    let mut encoded = if prefer_png {
        let mut buf = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut buf, image::ImageFormat::Png)
            .map_err(|e| format!("Failed to encode image: {e}"))?;
        buf.into_inner()
    } else {
        encode_jpeg(&image)?
    };
    if prefer_png && encoded.len() > MAX_PNG_BYTES && !has_alpha {
        encoded = encode_jpeg(&image)?;
        media_type = "image/jpeg";
    }
    Ok(CompressedImage {
        bytes: encoded,
        media_type: media_type.to_string(),
        width: w,
        height: h,
    })
}

/// Compact encoding for opaque automated screenshots (`Browser` / `Desktop`):
/// scales to `MEDIA_MAX_EDGE` and encodes directly as RGB8 JPEG (quality 82),
/// shrinking payload size ~10x compared to lossless PNG to avoid HTTP 413 limits
/// and cut daemon RAM / rollout replay overhead.
pub fn encode_screenshot_for_model(
    mut image: image::DynamicImage,
) -> Result<CompressedImage, String> {
    let (mut w, mut h) = (image.width(), image.height());
    if w.max(h) > MEDIA_MAX_EDGE {
        let scale = MEDIA_MAX_EDGE as f32 / w.max(h) as f32;
        let (nw, nh) = (
            (w as f32 * scale).round().max(1.) as u32,
            (h as f32 * scale).round().max(1.) as u32,
        );
        image = image.resize(nw, nh, image::imageops::FilterType::Triangle);
        w = nw;
        h = nh;
    }
    if w as u64 * h as u64 > MAX_MEDIA_PIXELS {
        return Err(format!("Image too large ({w}×{h})"));
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 82)
        .encode_image(&image.to_rgb8())
        .map_err(|e| format!("Failed to encode screenshot JPEG: {e}"))?;
    Ok(CompressedImage {
        bytes: buf.into_inner(),
        media_type: "image/jpeg".to_string(),
        width: w,
        height: h,
    })
}

/// Raw bytes → compressed product (paste-send path): magic-byte sniffing when source_mime is an empty string.
/// Dimension precheck (without decoding the full image) → decode → encode_image_for_model.
pub fn compress_image_for_model(
    bytes: &[u8],
    source_mime: &str,
) -> Result<CompressedImage, String> {
    let sniffed = if source_mime.is_empty() {
        sniff_image(bytes)
            .ok_or("Not a recognizable image (PNG/JPEG/GIF/WebP supported)".to_string())?
    } else {
        source_mime
    };
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("Failed to parse image: {e}"))?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| format!("Failed to parse image: {e}"))?;
    if w as u64 * h as u64 > MAX_MEDIA_PIXELS {
        return Err(format!("Image too large ({w}×{h})"));
    }
    let image = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("Failed to parse image: {e}"))?
        .decode()
        .map_err(|e| format!("Failed to decode image: {e}"))?;
    encode_image_for_model(image, sniffed)
}

/// Dimensions without a full decode (header probe)
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// Full decode check: returns dimensions on success. Bad-byte guard before thumbnail rendering (for UI fallback)
pub fn decode_image_check(bytes: &[u8]) -> Option<(u32, u32)> {
    let image = image::load_from_memory(bytes).ok()?;
    Some((image.width(), image.height()))
}

/// JPEG q85 encoding (converted to RGB, alpha dropped)
pub fn encode_jpeg(image: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let mut buf = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 85)
        .encode_image(&image.to_rgb8())
        .map_err(|e| format!("Failed to encode image: {e}"))?;
    Ok(buf.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_encoder_outputs_compact_jpeg_and_prefix_prober_reads_dimensions() {
        let mut rgba = image::RgbaImage::new(320, 180);
        for (x, y, px) in rgba.enumerate_pixels_mut() {
            *px = image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255]);
        }
        let shot = encode_screenshot_for_model(image::DynamicImage::ImageRgba8(rgba)).unwrap();
        assert_eq!(shot.media_type, "image/jpeg");
        assert_eq!((shot.width, shot.height), (320, 180));
        let b64 = base64_encode(&shot.bytes);
        assert_eq!(image_dimensions_from_base64(&b64), Some((320, 180)));
    }

    #[test]
    fn transparent_png_keeps_png_and_prefix_prober_reads_png_dimensions() {
        let mut rgba = image::RgbaImage::new(64, 48);
        rgba.put_pixel(0, 0, image::Rgba([255, 0, 0, 128]));
        let enc = encode_image_for_model(image::DynamicImage::ImageRgba8(rgba), "image/png").unwrap();
        assert_eq!(enc.media_type, "image/png");
        let b64 = base64_encode(&enc.bytes);
        assert_eq!(image_dimensions_from_base64(&b64), Some((64, 48)));
    }
}
