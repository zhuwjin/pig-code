//! Desktop (Windows / macOS / Linux) image saver for local preview and testing.

use std::path::{Path, PathBuf};

use crate::SaveImageResult;

fn default_pictures_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("PIG_MEDIA_SAVE_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    if let Some(home) = home {
        return home.join("Pictures").join("PigCode");
    }
    std::env::temp_dir().join("pigcode-images")
}

pub fn save_image(bytes: &[u8], filename: &str) -> SaveImageResult {
    let dir = default_pictures_dir();
    save_image_in_dir(&dir, bytes, filename)
}

pub fn save_image_in_dir(dir: &Path, bytes: &[u8], filename: &str) -> SaveImageResult {
    if let Err(err) = std::fs::create_dir_all(dir) {
        return SaveImageResult::err(format!("Failed to create directory {}: {err}", dir.display()));
    }
    let mut dest = dir.join(filename);
    if dest.exists() {
        let stem = dest
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("image")
            .to_string();
        let ext = dest
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("png")
            .to_string();
        for idx in 1..1000u32 {
            let candidate = dir.join(format!("{stem}-{idx}.{ext}"));
            if !candidate.exists() {
                dest = candidate;
                break;
            }
        }
    }
    match std::fs::write(&dest, bytes) {
        Ok(()) => SaveImageResult::ok(dest.to_string_lossy().into_owned()),
        Err(err) => SaveImageResult::err(format!("Failed to write {}: {err}", dest.display())),
    }
}
