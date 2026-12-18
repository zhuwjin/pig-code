//! Native image saver (`nshm`) for Pig Code Mobile.
//!
//! Exports `MediaSaver`:
//! - `available(): Promise<boolean>`
//! - `saveImage(bytes: Uint8Array, mimeType: string, filename?: string | null): Promise<SaveImageResult>`
//! - `saveDataUrl(dataUrl: string, filename?: string | null): Promise<SaveImageResult>`
//!
//! Platform behavior:
//! - Android: inserts directly into `MediaStore.Images.Media` (`Pictures/PigCode`, zero permissions on API 29+).
//! - iOS: saves into the user's photo library via `UIImageWriteToSavedPhotosAlbum`.
//! - Desktop (Windows/macOS/Linux preview): writes into `~/Pictures/PigCode`.

#[cfg(target_os = "android")]
mod android;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod desktop;
#[cfg(target_os = "ios")]
mod ios;

use std::time::{SystemTime, UNIX_EPOCH};

use nsh_core::prelude::*;

/// Result returned by `MediaSaver.saveImage` and `MediaSaver.saveDataUrl`.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct SaveImageResult {
    /// Whether the image was written successfully.
    pub saved: bool,
    /// Display path or album destination when saved.
    pub path: Option<String>,
    /// Failure reason when `saved` is `false`.
    pub error: Option<String>,
}

impl SaveImageResult {
    pub(crate) fn ok(path: impl Into<String>) -> Self {
        Self {
            saved: true,
            path: Some(path.into()),
            error: None,
        }
    }

    pub(crate) fn err(error: impl Into<String>) -> Self {
        Self {
            saved: false,
            path: None,
            error: Some(error.into()),
        }
    }
}

#[native_module("pig-media")]
fn native_exports(registry: &mut Registry) {
    registry.module::<MediaSaver>();
}

/// Static helpers for saving images to the device gallery or local pictures folder.
#[module]
pub struct MediaSaver;

#[module]
impl MediaSaver {
    /// Returns `true` when saving images is supported on this platform.
    pub async fn available() -> bool {
        true
    }

    /// Saves raw image bytes to the device photo gallery (or Pictures/PigCode on desktop).
    pub async fn save_image(
        bytes: Vec<u8>,
        mime_type: String,
        filename: Option<String>,
    ) -> SaveImageResult {
        if bytes.is_empty() {
            return SaveImageResult::err("Image data is empty");
        }
        let mime = normalize_mime(&mime_type, &bytes);
        let name = build_filename(filename.as_deref(), &mime);
        save_platform(bytes, mime, name).await
    }

    /// Decodes a `data:image/...;base64,...` URL in Rust and saves it to the device gallery.
    pub async fn save_data_url(data_url: String, filename: Option<String>) -> SaveImageResult {
        let (mime, bytes) = match parse_data_url(&data_url) {
            Ok(parsed) => parsed,
            Err(err) => return SaveImageResult::err(err),
        };
        if bytes.is_empty() {
            return SaveImageResult::err("Image data is empty");
        }
        let mime = normalize_mime(&mime, &bytes);
        let name = build_filename(filename.as_deref(), &mime);
        save_platform(bytes, mime, name).await
    }
}

async fn save_platform(bytes: Vec<u8>, mime: String, filename: String) -> SaveImageResult {
    #[cfg(target_os = "android")]
    {
        android::save_image(bytes, &mime, &filename)
    }
    #[cfg(target_os = "ios")]
    {
        ios::save_image(bytes, &filename).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = &mime;
        desktop::save_image(&bytes, &filename)
    }
}

/// Sniff MIME type from magic bytes when caller metadata is missing or generic.
pub(crate) fn normalize_mime(declared: &str, bytes: &[u8]) -> String {
    let trimmed = declared.trim().to_ascii_lowercase();
    if trimmed.starts_with("image/") && trimmed != "image/*" {
        return trimmed;
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return "image/png".to_string();
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg".to_string();
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp".to_string();
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "image/gif".to_string();
    }
    "image/png".to_string()
}

pub(crate) fn extension_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/svg+xml" => "svg",
        _ => "png",
    }
}

pub(crate) fn build_filename(requested: Option<&str>, mime: &str) -> String {
    let ext = extension_for_mime(mime);
    let sanitized = requested
        .map(sanitize_stem)
        .filter(|stem| !stem.is_empty());
    let stem = sanitized.unwrap_or_else(|| {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        format!("pigcode-{secs}")
    });
    let lower = stem.to_ascii_lowercase();
    if lower.ends_with(&format!(".{ext}"))
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".gif")
    {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

fn sanitize_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.trim().chars() {
        if out.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else if ch.is_whitespace() && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches(|c| c == '.' || c == '-' || c == '_')
        .to_string()
}

/// Parses `data:[<mediatype>][;base64],<data>` into `(mime, bytes)`.
pub(crate) fn parse_data_url(url: &str) -> Result<(String, Vec<u8>), String> {
    let rest = url
        .strip_prefix("data:")
        .ok_or_else(|| "Expected a data: URL".to_string())?;
    let (meta, payload) = rest
        .split_once(',')
        .ok_or_else(|| "Malformed data: URL (missing comma)".to_string())?;
    let mut is_base64 = false;
    let mut mime = String::new();
    for part in meta.split(';') {
        let trimmed = part.trim();
        if trimmed.eq_ignore_ascii_case("base64") {
            is_base64 = true;
        } else if mime.is_empty() && !trimmed.is_empty() && !trimmed.contains('=') {
            mime = trimmed.to_ascii_lowercase();
        }
    }
    if !is_base64 {
        return Err("Only base64-encoded data: URLs are supported".to_string());
    }
    let bytes = decode_base64(payload)?;
    Ok((mime, bytes))
}

/// Minimal RFC 4648 base64 decoder (standard + URL-safe alphabets, ignores ASCII whitespace).
pub(crate) fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    let mut saw_pad = false;

    for byte in input.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            saw_pad = true;
            continue;
        }
        if saw_pad {
            return Err("Invalid base64 padding".to_string());
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err(format!("Invalid base64 byte: 0x{byte:02x}")),
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_png_data_url_and_decodes_bytes() {
        // 1x1 transparent PNG
        let data_url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let (mime, bytes) = parse_data_url(data_url).expect("parse data url");
        assert_eq!(mime, "image/png");
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn builds_safe_filename_with_extension() {
        assert_eq!(build_filename(Some("Desktop Shot 1"), "image/png"), "Desktop-Shot-1.png");
        assert_eq!(build_filename(Some("photo.jpg"), "image/jpeg"), "photo.jpg");
        assert!(build_filename(None, "image/webp").ends_with(".webp"));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn desktop_save_writes_file_into_target_directory() {
        let dir = std::env::temp_dir().join(format!("pig-media-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let result = desktop::save_image_in_dir(&dir, b"\x89PNG\r\n\x1a\ntest", "shot.png");
        assert!(result.saved, "{:?}", result.error);
        let saved_path = result.path.expect("saved path");
        assert_eq!(std::fs::read(&saved_path).expect("read back"), b"\x89PNG\r\n\x1a\ntest");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
