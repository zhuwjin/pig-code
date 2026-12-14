use std::io::Cursor;

use image::{ImageFormat, RgbaImage, imageops::FilterType};
use serde::{Deserialize, Serialize};

use crate::platform::{MonitorInfo, Rect, WindowInfo};

/// Coordinate mapping between a captured (and possibly downscaled) screenshot image
/// and the host OS screen coordinate space used by input injection and accessibility bounds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptureTransform {
    pub origin_x: f64,
    pub origin_y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub image_width: u32,
    pub image_height: u32,
    pub screen_width: f64,
    pub screen_height: f64,
}

impl CaptureTransform {
    pub fn from_screen_rect(rect: Rect, image_width: u32, image_height: u32) -> Self {
        let w = image_width.max(1);
        let h = image_height.max(1);
        let sw = rect.width.max(1) as f64;
        let sh = rect.height.max(1) as f64;
        Self {
            origin_x: rect.x as f64,
            origin_y: rect.y as f64,
            scale_x: sw / (w as f64),
            scale_y: sh / (h as f64),
            image_width: w,
            image_height: h,
            screen_width: sw,
            screen_height: sh,
        }
    }

    /// Map `(x, y)` in image pixel coordinates to OS screen coordinates.
    pub fn image_to_screen(&self, x: f64, y: f64) -> (i32, i32) {
        let sx = self.origin_x + x * self.scale_x;
        let sy = self.origin_y + y * self.scale_y;
        (sx.round() as i32, sy.round() as i32)
    }

    /// Map `(x, y)` in OS screen coordinates to image pixel coordinates.
    pub fn screen_to_image(&self, x: i32, y: i32) -> (i32, i32) {
        let ix = if self.scale_x > 0.0 {
            (x as f64 - self.origin_x) / self.scale_x
        } else {
            0.0
        };
        let iy = if self.scale_y > 0.0 {
            (y as f64 - self.origin_y) / self.scale_y
        } else {
            0.0
        };
        (ix.round() as i32, iy.round() as i32)
    }
}

/// What to capture when taking a desktop screenshot.
#[derive(Clone, Debug, Default)]
pub enum CaptureTarget {
    #[default]
    PrimaryMonitor,
    Monitor(usize),
    Window(String),
    Region(Rect),
}

pub(crate) struct RawCapture {
    pub image: RgbaImage,
    pub transform: CaptureTransform,
    pub description: String,
    pub window: Option<WindowInfo>,
}

pub(crate) fn resize_if_needed(img: RgbaImage, max_edge: u32) -> RgbaImage {
    let max_edge = max_edge.clamp(256, 4096);
    let (w, h) = img.dimensions();
    let longest = w.max(h);
    if longest <= max_edge || w == 0 || h == 0 {
        return img;
    }
    let ratio = (max_edge as f64) / (longest as f64);
    let nw = ((w as f64) * ratio).round().max(1.0) as u32;
    let nh = ((h as f64) * ratio).round().max(1.0) as u32;
    image::imageops::resize(&img, nw, nh, FilterType::Triangle)
}

pub(crate) fn encode_png(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)
        .map_err(|e| format!("failed to encode screenshot PNG: {e}"))?;
    Ok(buf.into_inner())
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    let monitors = xcap::Monitor::all().map_err(|e| format!("failed to enumerate monitors: {e}"))?;
    let mut out = Vec::with_capacity(monitors.len());
    for (index, mon) in monitors.into_iter().enumerate() {
        let name = mon.name().unwrap_or_else(|_| format!("Monitor {index}"));
        let x = mon.x().unwrap_or(0);
        let y = mon.y().unwrap_or(0);
        let width = mon.width().unwrap_or(0);
        let height = mon.height().unwrap_or(0);
        let scale_factor = mon.scale_factor().unwrap_or(1.0) as f64;
        let primary = mon.is_primary().unwrap_or(index == 0);
        out.push(MonitorInfo {
            index,
            name,
            x,
            y,
            width,
            height,
            scale_factor,
            primary,
        });
    }
    Ok(out)
}

#[cfg(target_os = "linux")]
pub(crate) fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    Ok(crate::platform::linux::list_monitors_linux())
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(crate) fn list_monitors() -> Result<Vec<MonitorInfo>, String> {
    Ok(Vec::new())
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn convert_xcap_image(img: xcap::image::RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    RgbaImage::from_raw(w, h, img.into_raw()).unwrap_or_else(|| RgbaImage::new(w, h))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn capture_monitor_by_index(
    monitors: &[xcap::Monitor],
    index: Option<usize>,
    max_edge: u32,
) -> Result<RawCapture, String> {
    if monitors.is_empty() {
        return Err("no display monitors detected".to_string());
    }
    let chosen_idx = match index {
        Some(idx) => {
            if idx >= monitors.len() {
                return Err(format!(
                    "monitor index {idx} out of range (available: 0..{})",
                    monitors.len()
                ));
            }
            idx
        }
        None => monitors
            .iter()
            .position(|m| m.is_primary().unwrap_or(false))
            .unwrap_or(0),
    };
    let mon = &monitors[chosen_idx];
    let raw = mon
        .capture_image()
        .map_err(|e| format!("failed to capture monitor {chosen_idx}: {e}"))?;
    let rgba = resize_if_needed(convert_xcap_image(raw), max_edge);
    let rect = Rect {
        x: mon.x().unwrap_or(0),
        y: mon.y().unwrap_or(0),
        width: mon.width().unwrap_or(rgba.width()) as i32,
        height: mon.height().unwrap_or(rgba.height()) as i32,
    };
    let transform = CaptureTransform::from_screen_rect(rect, rgba.width(), rgba.height());
    let name = mon
        .name()
        .unwrap_or_else(|_| format!("Monitor {chosen_idx}"));
    Ok(RawCapture {
        image: rgba,
        transform,
        description: format!("monitor {chosen_idx} ({name})"),
        window: None,
    })
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn match_xcap_window_id(win: &xcap::Window, window_id: &str) -> bool {
    let id = win.id().unwrap_or(0);
    if window_id == id.to_string() {
        return true;
    }
    if let Some(hex) = window_id.strip_prefix("0x") {
        if let Ok(parsed) = u64::from_str_radix(hex, 16) {
            if parsed == id as u64 {
                return true;
            }
        }
    }
    false
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) fn capture_image(
    target: &CaptureTarget,
    resolved_window: Option<&WindowInfo>,
    max_edge: u32,
) -> Result<RawCapture, String> {
    match target {
        CaptureTarget::PrimaryMonitor => {
            let monitors =
                xcap::Monitor::all().map_err(|e| format!("failed to enumerate monitors: {e}"))?;
            capture_monitor_by_index(&monitors, None, max_edge)
        }
        CaptureTarget::Monitor(idx) => {
            let monitors =
                xcap::Monitor::all().map_err(|e| format!("failed to enumerate monitors: {e}"))?;
            capture_monitor_by_index(&monitors, Some(*idx), max_edge)
        }
        CaptureTarget::Window(window_id) => {
            let windows =
                xcap::Window::all().map_err(|e| format!("failed to enumerate windows: {e}"))?;
            let found = windows.into_iter().find(|w| {
                if match_xcap_window_id(w, window_id) {
                    return true;
                }
                if let Some(info) = resolved_window {
                    let title = w.title().unwrap_or_default();
                    let pid = w.pid().unwrap_or(0);
                    if pid != 0 && pid == info.pid && !title.is_empty() && title == info.title {
                        return true;
                    }
                }
                false
            });
            if let Some(win) = found {
                if let Ok(raw) = win.capture_image() {
                    let rgba = resize_if_needed(convert_xcap_image(raw), max_edge);
                    let rect = resolved_window.map(|w| w.bounds).unwrap_or_else(|| Rect {
                        x: win.x().unwrap_or(0),
                        y: win.y().unwrap_or(0),
                        width: win.width().unwrap_or(rgba.width()) as i32,
                        height: win.height().unwrap_or(rgba.height()) as i32,
                    });
                    let transform =
                        CaptureTransform::from_screen_rect(rect, rgba.width(), rgba.height());
                    let title = resolved_window
                        .map(|w| w.title.clone())
                        .unwrap_or_else(|| win.title().unwrap_or_else(|_| window_id.clone()));
                    return Ok(RawCapture {
                        image: rgba,
                        transform,
                        description: format!("window \"{title}\" ({window_id})"),
                        window: resolved_window.cloned(),
                    });
                }
            }
            // Fallback: if window capture failed (e.g. hardware-accelerated overlay) and we have
            // the window bounds, crop that region from the monitor containing the window center.
            if let Some(info) = resolved_window {
                if info.bounds.width > 0 && info.bounds.height > 0 {
                    let mut cropped = capture_region(info.bounds, max_edge)?;
                    cropped.description =
                        format!("window \"{}\" ({}) [screen crop]", info.title, info.id);
                    cropped.window = Some(info.clone());
                    return Ok(cropped);
                }
            }
            Err(format!("window `{window_id}` could not be captured"))
        }
        CaptureTarget::Region(rect) => capture_region(*rect, max_edge),
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn capture_region(rect: Rect, max_edge: u32) -> Result<RawCapture, String> {
    if rect.width <= 0 || rect.height <= 0 {
        return Err("region width and height must be positive".to_string());
    }
    let monitors = xcap::Monitor::all().map_err(|e| format!("failed to enumerate monitors: {e}"))?;
    if monitors.is_empty() {
        return Err("no display monitors detected".to_string());
    }
    let (cx, cy) = rect.center();
    let mon = monitors
        .iter()
        .find(|m| {
            let mx = m.x().unwrap_or(0);
            let my = m.y().unwrap_or(0);
            let mw = m.width().unwrap_or(0) as i32;
            let mh = m.height().unwrap_or(0) as i32;
            cx >= mx && cx < mx + mw && cy >= my && cy < my + mh
        })
        .or_else(|| monitors.iter().find(|m| m.is_primary().unwrap_or(false)))
        .unwrap_or(&monitors[0]);

    let full = convert_xcap_image(
        mon.capture_image()
            .map_err(|e| format!("failed to capture monitor for region: {e}"))?,
    );
    let mon_rect = Rect {
        x: mon.x().unwrap_or(0),
        y: mon.y().unwrap_or(0),
        width: mon.width().unwrap_or(full.width()) as i32,
        height: mon.height().unwrap_or(full.height()) as i32,
    };
    let full_transform =
        CaptureTransform::from_screen_rect(mon_rect, full.width(), full.height());

    let (ix0, iy0) = full_transform.screen_to_image(rect.x, rect.y);
    let (ix1, iy1) = full_transform.screen_to_image(rect.x + rect.width, rect.y + rect.height);
    let x0 = ix0.clamp(0, full.width().saturating_sub(1) as i32) as u32;
    let y0 = iy0.clamp(0, full.height().saturating_sub(1) as i32) as u32;
    let x1 = ix1.clamp((x0 + 1) as i32, full.width() as i32) as u32;
    let y1 = iy1.clamp((y0 + 1) as i32, full.height() as i32) as u32;
    let cw = x1.saturating_sub(x0).max(1);
    let ch = y1.saturating_sub(y0).max(1);

    let cropped = image::imageops::crop_imm(&full, x0, y0, cw, ch).to_image();
    let resized = resize_if_needed(cropped, max_edge);

    // Compute exact screen rect of the clamped crop so coordinates stay accurate.
    let (sx0, sy0) = full_transform.image_to_screen(x0 as f64, y0 as f64);
    let (sx1, sy1) = full_transform.image_to_screen((x0 + cw) as f64, (y0 + ch) as f64);
    let clamped_screen = Rect {
        x: sx0,
        y: sy0,
        width: (sx1 - sx0).max(1),
        height: (sy1 - sy0).max(1),
    };
    let transform =
        CaptureTransform::from_screen_rect(clamped_screen, resized.width(), resized.height());

    Ok(RawCapture {
        image: resized,
        transform,
        description: format!(
            "region {},{} {}x{}",
            clamped_screen.x, clamped_screen.y, clamped_screen.width, clamped_screen.height
        ),
        window: None,
    })
}

#[cfg(target_os = "linux")]
fn linux_capture_png_bytes(region: Option<Rect>, monitor_name: Option<&str>) -> Result<Vec<u8>, String> {
    use std::process::{Command, Stdio};
    use std::time::{SystemTime, UNIX_EPOCH};

    let tmp_path = std::env::temp_dir().join(format!(
        "pig-desktop-shot-{}-{}.png",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let tmp_str = tmp_path.to_string_lossy().to_string();

    let res = (|| -> Result<Vec<u8>, String> {
        let wayland = crate::platform::linux::is_wayland();
        if wayland && crate::platform::linux::cmd_exists("grim") {
            let mut cmd = Command::new("grim");
            if let Some(r) = region {
                cmd.args(["-g", &format!("{},{} {}x{}", r.x, r.y, r.width, r.height)]);
            } else if let Some(out_name) = monitor_name {
                cmd.args(["-o", out_name]);
            }
            cmd.arg("-");
            let out = cmd
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| format!("failed to run grim: {e}"))?;
            if out.status.success() && !out.stdout.is_empty() {
                return Ok(out.stdout);
            }
        }
        if !wayland && crate::platform::linux::cmd_exists("maim") {
            let mut cmd = Command::new("maim");
            if let Some(r) = region {
                cmd.args(["-g", &format!("{}x{}+{}+{}", r.width, r.height, r.x, r.y)]);
            }
            let out = cmd
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| format!("failed to run maim: {e}"))?;
            if out.status.success() && !out.stdout.is_empty() {
                return Ok(out.stdout);
            }
        }
        if !wayland && crate::platform::linux::cmd_exists("scrot") {
            let status = Command::new("scrot")
                .args(["-z", "-o", &tmp_str])
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("failed to run scrot: {e}"))?;
            if status.success() {
                return std::fs::read(&tmp_path)
                    .map_err(|e| format!("failed to read scrot output: {e}"));
            }
        }
        if !wayland && crate::platform::linux::cmd_exists("import") {
            let status = Command::new("import")
                .args(["-window", "root", &tmp_str])
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("failed to run ImageMagick import: {e}"))?;
            if status.success() {
                return std::fs::read(&tmp_path)
                    .map_err(|e| format!("failed to read import output: {e}"));
            }
        }
        if crate::platform::linux::cmd_exists("gnome-screenshot") {
            let status = Command::new("gnome-screenshot")
                .args(["-f", &tmp_str])
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("failed to run gnome-screenshot: {e}"))?;
            if status.success() {
                return std::fs::read(&tmp_path)
                    .map_err(|e| format!("failed to read gnome-screenshot output: {e}"));
            }
        }
        if crate::platform::linux::cmd_exists("spectacle") {
            let status = Command::new("spectacle")
                .args(["-b", "-n", "-o", &tmp_str])
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("failed to run spectacle: {e}"))?;
            if status.success() {
                return std::fs::read(&tmp_path)
                    .map_err(|e| format!("failed to read spectacle output: {e}"));
            }
        }
        Err(if wayland {
            "No Linux Wayland screenshot tool found. Install `grim`, `gnome-screenshot`, or `spectacle`."
        } else {
            "No Linux X11 screenshot tool found. Install `maim`, `scrot`, or ImageMagick (`import`)."
        }
        .to_string())
    })();

    let _ = std::fs::remove_file(&tmp_path);
    res
}

#[cfg(target_os = "linux")]
pub(crate) fn capture_image(
    target: &CaptureTarget,
    resolved_window: Option<&WindowInfo>,
    max_edge: u32,
) -> Result<RawCapture, String> {
    let monitors = list_monitors().unwrap_or_default();
    let crop_rect = match target {
        CaptureTarget::PrimaryMonitor => monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| monitors.first())
            .map(|m| Rect {
                x: m.x,
                y: m.y,
                width: m.width as i32,
                height: m.height as i32,
            }),
        CaptureTarget::Monitor(idx) => {
            let mon = monitors.get(*idx).ok_or_else(|| {
                format!(
                    "monitor index {idx} out of range (available: 0..{})",
                    monitors.len()
                )
            })?;
            Some(Rect {
                x: mon.x,
                y: mon.y,
                width: mon.width as i32,
                height: mon.height as i32,
            })
        }
        CaptureTarget::Window(wid) => {
            let info = resolved_window
                .ok_or_else(|| format!("window `{wid}` could not be resolved for capture"))?;
            Some(info.bounds)
        }
        CaptureTarget::Region(rect) => {
            if rect.width <= 0 || rect.height <= 0 {
                return Err("region width and height must be positive".to_string());
            }
            Some(*rect)
        }
    };

    let monitor_name = match target {
        CaptureTarget::Monitor(idx) => monitors.get(*idx).map(|m| m.name.as_str()),
        CaptureTarget::PrimaryMonitor => monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| monitors.first())
            .map(|m| m.name.as_str()),
        _ => None,
    };

    let direct_region = match target {
        CaptureTarget::Window(_) | CaptureTarget::Region(_) => crop_rect,
        _ => None,
    };

    let png_bytes = linux_capture_png_bytes(direct_region, monitor_name)?;
    let full = image::load_from_memory(&png_bytes)
        .map_err(|e| format!("failed to decode Linux screenshot PNG: {e}"))?
        .to_rgba8();

    let (cropped, screen_rect, description) = if let Some(rect) = crop_rect {
        // If the backend already captured the exact target size (e.g. grim -g / maim -g / grim -o),
        // avoid double-cropping; otherwise crop the virtual desktop root image.
        let already_cropped = (full.width() as i32 - rect.width).abs() <= 4
            && (full.height() as i32 - rect.height).abs() <= 4;
        let img = if already_cropped {
            full
        } else {
            let x0 = rect.x.clamp(0, full.width().saturating_sub(1) as i32) as u32;
            let y0 = rect.y.clamp(0, full.height().saturating_sub(1) as i32) as u32;
            let cw = (rect.width.max(1) as u32).min(full.width().saturating_sub(x0)).max(1);
            let ch = (rect.height.max(1) as u32).min(full.height().saturating_sub(y0)).max(1);
            image::imageops::crop_imm(&full, x0, y0, cw, ch).to_image()
        };
        let desc = match target {
            CaptureTarget::PrimaryMonitor => "primary monitor".to_string(),
            CaptureTarget::Monitor(idx) => format!("monitor {idx}"),
            CaptureTarget::Window(wid) => resolved_window
                .map(|w| format!("window \"{}\" ({})", w.title, w.id))
                .unwrap_or_else(|| format!("window {wid}")),
            CaptureTarget::Region(r) => format!("region {},{} {}x{}", r.x, r.y, r.width, r.height),
        };
        (img, rect, desc)
    } else {
        let rect = Rect {
            x: 0,
            y: 0,
            width: full.width() as i32,
            height: full.height() as i32,
        };
        (full, rect, "desktop".to_string())
    };

    let resized = resize_if_needed(cropped, max_edge);
    let transform = CaptureTransform::from_screen_rect(screen_rect, resized.width(), resized.height());
    Ok(RawCapture {
        image: resized,
        transform,
        description,
        window: resolved_window.cloned(),
    })
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub(crate) fn capture_image(
    _target: &CaptureTarget,
    _resolved_window: Option<&WindowInfo>,
    _max_edge: u32,
) -> Result<RawCapture, String> {
    Err("Desktop screenshot capture is not supported on this platform.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_maps_downscaled_hidpi_coordinates_accurately() {
        // E.g. 2560x1440 screen captured on a secondary monitor at x=1920, y=0 and resized to 1280x720.
        let t = CaptureTransform::from_screen_rect(
            Rect {
                x: 1920,
                y: 0,
                width: 2560,
                height: 1440,
            },
            1280,
            720,
        );
        assert_eq!(t.image_to_screen(0.0, 0.0), (1920, 0));
        assert_eq!(t.image_to_screen(640.0, 360.0), (3200, 720));
        assert_eq!(t.image_to_screen(1280.0, 720.0), (4480, 1440));
        assert_eq!(t.screen_to_image(3200, 720), (640, 360));
    }

    #[test]
    fn resize_if_needed_respects_max_edge() {
        let img = RgbaImage::new(2560, 1440);
        let resized = resize_if_needed(img, 1280);
        assert_eq!(resized.dimensions(), (1280, 720));
    }
}
