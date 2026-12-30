//! The brand icon as pixels: the window icon and the files of `--dump-iconset`. Mirrors
//! `contrib/io.github.ealtun21.Resonance.svg` so the app reads the same
//! everywhere: a rounded purple tile, five teal→purple EQ bars, and a white
//! response curve overlaid.

use std::path::{Path, PathBuf};

use image::RgbaImage;

/// The files Apple's `iconutil` expects in an `.iconset`: pixel size and name.
pub(crate) const ICONSET: [(u32, &str); 10] = [
    (16, "icon_16x16.png"),
    (32, "icon_16x16@2x.png"),
    (32, "icon_32x32.png"),
    (64, "icon_32x32@2x.png"),
    (128, "icon_128x128.png"),
    (256, "icon_128x128@2x.png"),
    (256, "icon_256x256.png"),
    (512, "icon_256x256@2x.png"),
    (512, "icon_512x512.png"),
    (1024, "icon_512x512@2x.png"),
];

#[derive(Debug, thiserror::Error)]
pub(crate) enum IconError {
    #[error("failed to create {path}")]
    Folder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to write {path}")]
    File {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },
}

/// The icon as an image, for the window icon.
pub(crate) fn image(size: u32) -> Option<RgbaImage> {
    RgbaImage::from_raw(size, size, rgba(size as usize))
}

/// Write the ten files of [`ICONSET`] into `dir`; `wrote` hears of each one.
pub(crate) fn write_iconset(
    dir: &Path,
    mut wrote: impl FnMut(&Path, u32),
) -> Result<(), IconError> {
    std::fs::create_dir_all(dir).map_err(|source| IconError::Folder {
        path: dir.to_owned(),
        source,
    })?;
    for (size, name) in ICONSET {
        let path = dir.join(name);
        // The buffer always has the length the size asks for.
        if let Some(picture) = image(size) {
            picture.save(&path).map_err(|source| IconError::File {
                path: path.clone(),
                source,
            })?;
        }
        wrote(&path, size);
    }
    Ok(())
}

// Brand colours straight from the SVG gradients.
const BG_TOP: [u8; 3] = [0x2b, 0x22, 0x40];
const BG_BOT: [u8; 3] = [0x15, 0x10, 0x1f];
const BAR_TOP: [u8; 3] = [0x18, 0xe0, 0xd8]; // teal (bar top)
const BAR_BOT: [u8; 3] = [0x7c, 0x4d, 0xff]; // purple (bar bottom)

// Geometry in the SVG's 128×128 viewBox.
const BG: (f32, f32, f32, f32) = (4.0, 4.0, 120.0, 120.0);
const BG_RX: f32 = 26.0;
const BARS: [(f32, f32, f32, f32); 5] = [
    (24.0, 62.0, 12.0, 42.0),
    (42.0, 44.0, 12.0, 60.0),
    (60.0, 28.0, 12.0, 76.0),
    (78.0, 50.0, 12.0, 54.0),
    (96.0, 70.0, 12.0, 34.0),
];

fn lerp3(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (f32::from(a[0]) + (f32::from(b[0]) - f32::from(a[0])) * t) as u8,
        (f32::from(a[1]) + (f32::from(b[1]) - f32::from(a[1])) * t) as u8,
        (f32::from(a[2]) + (f32::from(b[2]) - f32::from(a[2])) * t) as u8,
    ]
}

fn cubic(p: [(f32, f32); 4], t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (
        a * p[0].0 + b * p[1].0 + c * p[2].0 + d * p[3].0,
        a * p[0].1 + b * p[1].1 + c * p[2].1 + d * p[3].1,
    )
}

/// Sampled points of the SVG response curve in 128-space.
/// Path: `M16 86 C40 86,50 40,64 40 S92 78,112 56`.
fn curve_pts() -> Vec<(f32, f32)> {
    let seg1 = [(16.0, 86.0), (40.0, 86.0), (50.0, 40.0), (64.0, 40.0)];
    // Smooth cubic: first control is the reflection of seg1's last control.
    let seg2 = [(64.0, 40.0), (78.0, 40.0), (92.0, 78.0), (112.0, 56.0)];
    let mut v = Vec::with_capacity(50);
    for seg in [seg1, seg2] {
        for i in 0..=24 {
            v.push(cubic(seg, i as f32 / 24.0));
        }
    }
    v
}

/// Rasterise the brand icon to RGBA at `size`×`size`.
pub(crate) fn rgba(size: usize) -> Vec<u8> {
    let mut buf = vec![0u8; size * size * 4];
    let sc = size as f32 / 128.0;
    let put = |buf: &mut [u8], x: usize, y: usize, c: [u8; 3], a: u8| {
        let i = (y * size + x) * 4;
        if let Some(pixel) = buf.get_mut(i..i + 4) {
            pixel.copy_from_slice(&[c[0], c[1], c[2], a]);
        }
    };

    // Background (rounded rect) with a vertical gradient + the bars on top.
    for py in 0..size {
        for px in 0..size {
            // Pixel centre in 128-space.
            let x = (px as f32 + 0.5) / sc;
            let y = (py as f32 + 0.5) / sc;
            if !in_rounded(x, y) {
                continue;
            }
            // Default: background gradient.
            let bt = ((y - BG.1) / BG.3).clamp(0.0, 1.0);
            let mut color = lerp3(BG_TOP, BG_BOT, bt);
            // Bars override where they cover.
            for (bx, by, bw, bh) in BARS {
                if x >= bx && x < bx + bw && y >= by && y < by + bh {
                    let t = (y - by) / bh; // 0 top → teal, 1 bottom → purple
                    color = lerp3(BAR_TOP, BAR_BOT, t);
                }
            }
            put(&mut buf, px, py, color, 255);
        }
    }

    // White curve: stamp discs along the sampled path.
    let r = (3.0 * sc).max(1.0);
    let r2 = r * r;
    let pts = curve_pts();
    for (from, to) in pts.iter().zip(pts.iter().skip(1)) {
        // Walk the segment in small steps so the stroke is continuous.
        let steps = 6;
        for k in 0..=steps {
            let f = k as f32 / steps as f32;
            let cx = (from.0 + (to.0 - from.0) * f) * sc;
            let cy = (from.1 + (to.1 - from.1) * f) * sc;
            let (x0, x1) = ((cx - r) as i32, (cx + r) as i32);
            let (y0, y1) = ((cy - r) as i32, (cy + r) as i32);
            for py in y0..=y1 {
                for px in x0..=x1 {
                    if px < 0 || py < 0 || px as usize >= size || py as usize >= size {
                        continue;
                    }
                    let dx = px as f32 + 0.5 - cx;
                    let dy = py as f32 + 0.5 - cy;
                    if dx * dx + dy * dy <= r2 {
                        put(&mut buf, px as usize, py as usize, [255, 255, 255], 255);
                    }
                }
            }
        }
    }

    buf
}

/// Rounded-rect membership test in 128-space (matches `BG` + `BG_RX`).
fn in_rounded(x: f32, y: f32) -> bool {
    let (rx0, ry0, rx1, ry1) = (BG.0, BG.1, BG.0 + BG.2, BG.1 + BG.3);
    if x < rx0 || x > rx1 || y < ry0 || y > ry1 {
        return false;
    }
    let r = BG_RX;
    // Nearest corner centre.
    let cx = if x < rx0 + r {
        rx0 + r
    } else if x > rx1 - r {
        rx1 - r
    } else {
        x
    };
    let cy = if y < ry0 + r {
        ry0 + r
    } else if y > ry1 - r {
        ry1 - r
    } else {
        y
    };
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= r * r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tile_is_opaque_inside_and_clear_at_the_corners() {
        let pixels = rgba(64);
        assert_eq!(pixels.len(), 64 * 64 * 4);
        let alpha = |x: usize, y: usize| pixels[(y * 64 + x) * 4 + 3];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(63, 63), 0);
        assert_eq!(alpha(32, 32), 255);
    }

    #[test]
    fn the_iconset_has_the_ten_files_iconutil_wants() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut seen = Vec::new();
        write_iconset(dir.path(), |path, size| seen.push((path.to_owned(), size)))
            .expect("written");
        assert_eq!(seen.len(), ICONSET.len());
        for (path, size) in seen {
            assert_eq!(image::image_dimensions(&path).expect("a png"), (size, size));
        }
        assert!(dir.path().join("icon_512x512@2x.png").is_file());
    }
}
