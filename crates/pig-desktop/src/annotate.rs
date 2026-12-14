use image::{Rgba, RgbaImage};

use crate::session::CaptureTransform;
use crate::snapshot::RefEntry;

/// 5x7 crisp bitmap glyphs for ASCII digits `0..=9` (each byte's low 5 bits = row pixels).
const DIGITS_5X7: [[u8; 7]; 10] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110], // 0
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110], // 1
    [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111], // 2
    [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110], // 3
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010], // 4
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110], // 5
    [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110], // 6
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000], // 7
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110], // 8
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110], // 9
];

const PALETTE: [Rgba<u8>; 6] = [
    Rgba([239, 68, 68, 255]),   // red
    Rgba([37, 99, 235, 255]),   // blue
    Rgba([22, 163, 74, 255]),   // green
    Rgba([217, 119, 6, 255]),   // amber
    Rgba([147, 51, 234, 255]),  // purple
    Rgba([13, 148, 136, 255]),  // teal
];

fn set_pixel(img: &mut RgbaImage, x: i32, y: i32, color: Rgba<u8>) {
    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        img.put_pixel(x as u32, y as u32, color);
    }
}

fn draw_rect_outline(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, color: Rgba<u8>) {
    for t in 0..2 {
        let x0 = x + t;
        let y0 = y + t;
        let x1 = x + w - 1 - t;
        let y1 = y + h - 1 - t;
        if x1 < x0 || y1 < y0 {
            break;
        }
        for px in x0..=x1 {
            set_pixel(img, px, y0, color);
            set_pixel(img, px, y1, color);
        }
        for py in y0..=y1 {
            set_pixel(img, x0, py, color);
            set_pixel(img, x1, py, color);
        }
    }
}

fn fill_rect(img: &mut RgbaImage, x: i32, y: i32, w: i32, h: i32, color: Rgba<u8>) {
    for py in y..(y + h) {
        for px in x..(x + w) {
            set_pixel(img, px, py, color);
        }
    }
}

fn draw_badge(img: &mut RgbaImage, x: i32, y: i32, number: usize, bg: Rgba<u8>) {
    let text = number.to_string();
    let digits: Vec<usize> = text
        .bytes()
        .filter_map(|b| b.checked_sub(b'0').map(|d| d as usize))
        .filter(|&d| d < 10)
        .collect();
    if digits.is_empty() {
        return;
    }
    let pad_x = 3i32;
    let pad_y = 2i32;
    let glyph_w = 5i32;
    let glyph_h = 7i32;
    let gap = 1i32;
    let total_w = pad_x * 2 + (digits.len() as i32) * glyph_w + ((digits.len() as i32) - 1) * gap;
    let total_h = pad_y * 2 + glyph_h;

    let bx = x.clamp(0, (img.width() as i32 - total_w).max(0));
    let by = y.clamp(0, (img.height() as i32 - total_h).max(0));
    fill_rect(img, bx, by, total_w, total_h, bg);

    let white = Rgba([255, 255, 255, 255]);
    for (i, &digit) in digits.iter().enumerate() {
        let gx = bx + pad_x + (i as i32) * (glyph_w + gap);
        let gy = by + pad_y;
        let rows = DIGITS_5X7[digit];
        for (ry, row_bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (row_bits & (1 << (4 - rx))) != 0 {
                    set_pixel(img, gx + rx, gy + ry as i32, white);
                }
            }
        }
    }
}

/// Overlay Set-of-Mark (SoM) bounding boxes and numbered badges (`1` -> `@d1`, etc.)
/// onto a screenshot using the cached snapshot refs and capture transform.
/// Returns the number of drawn markers.
pub(crate) fn overlay_set_of_mark(
    img: &mut RgbaImage,
    refs: &[RefEntry],
    transform: &CaptureTransform,
) -> usize {
    let mut drawn = 0;
    for entry in refs {
        if entry.bounds.width < 4 || entry.bounds.height < 4 {
            continue;
        }
        let (x0, y0) = transform.screen_to_image(entry.bounds.x, entry.bounds.y);
        let (x1, y1) = transform.screen_to_image(
            entry.bounds.x + entry.bounds.width,
            entry.bounds.y + entry.bounds.height,
        );
        let w = x1 - x0;
        let h = y1 - y0;
        if w < 4 || h < 4 {
            continue;
        }
        if x1 <= 0 || y1 <= 0 || x0 >= img.width() as i32 || y0 >= img.height() as i32 {
            continue;
        }
        let color = PALETTE[(entry.index.saturating_sub(1)) % PALETTE.len()];
        draw_rect_outline(img, x0, y0, w, h, color);
        draw_badge(img, x0, (y0 - 11).max(0), entry.index, color);
        drawn += 1;
    }
    drawn
}
