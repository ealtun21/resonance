//! Tray icon pixels. A single committed PNG is decoded to RGBA at startup; the
//! "bypassed" and macOS "template" variants are derived in-process, so we ship
//! one asset and carry no runtime SVG rasterizer.

const ICON_PNG: &[u8] = include_bytes!("../assets/icon-64.png");

pub(crate) struct IconRgba {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[expect(
    clippy::expect_used,
    reason = "the PNG is compiled in, and the unit tests decode it"
)]
fn decode() -> IconRgba {
    let img = image::load_from_memory(ICON_PNG)
        .expect("embedded tray icon PNG must decode")
        .to_rgba8();
    let (width, height) = img.dimensions();
    IconRgba {
        width,
        height,
        rgba: img.into_raw(),
    }
}

/// Windows/Linux only: macOS renders [`template()`] instead (see there for why
/// the active/bypassed color distinction doesn't apply under a template icon).
#[cfg(not(target_os = "macos"))]
#[must_use]
pub(crate) fn active() -> IconRgba {
    decode()
}

/// Desaturated + dimmed copy (color only; alpha preserved) for the bypassed
/// state. Windows/Linux only — see [`active`].
#[cfg(not(target_os = "macos"))]
#[must_use]
pub(crate) fn bypassed() -> IconRgba {
    let mut icon = decode();
    for px in icon.rgba.chunks_exact_mut(4) {
        let [r, g, b, _alpha] = px else { continue };
        // Rec.601 luma, then dim to 60%.
        let luma = (0.299 * f32::from(*r) + 0.587 * f32::from(*g) + 0.114 * f32::from(*b)) * 0.6;
        let v = luma.round().clamp(0.0, 255.0) as u8;
        (*r, *g, *b) = (v, v, v);
    }
    icon
}

/// macOS template image: pure black, and the *glyph* as alpha — the OS tints it
/// for the current menu-bar appearance. The committed PNG is an opaque dark tile
/// with a bright glyph, so the tile's own alpha (83 % opaque) would render as a
/// solid black square; instead alpha = tile alpha x smoothstep(luma), which keeps
/// the bars and curve and drops the dark tile. macOS-only: the desktop backend is
/// the sole caller (tests also run it on every platform).
#[cfg(any(target_os = "macos", test))]
#[must_use]
pub(crate) fn template() -> IconRgba {
    let mut icon = decode();
    for px in icon.rgba.chunks_exact_mut(4) {
        let [r, g, b, alpha] = px else { continue };
        let luma = (0.299 * f32::from(*r) + 0.587 * f32::from(*g) + 0.114 * f32::from(*b)) / 255.0;
        let t = ((luma - 0.2) / 0.18).clamp(0.0, 1.0);
        *alpha = (f32::from(*alpha) * t * t * (3.0 - 2.0 * t)).round() as u8;
        (*r, *g, *b) = (0, 0, 0);
    }
    icon
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn active_decodes_to_square_rgba() {
        let a = active();
        assert_eq!(a.width, a.height, "icon is square");
        assert_eq!(
            a.rgba.len(),
            (a.width * a.height * 4) as usize,
            "RGBA = 4 bytes/px"
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn bypassed_is_same_size_but_different_pixels() {
        let a = active();
        let b = bypassed();
        assert_eq!((a.width, a.height), (b.width, b.height));
        assert_ne!(a.rgba, b.rgba, "bypassed must be visually distinct");
        // Alpha channel is preserved (only color is dimmed/desaturated).
        let a_alpha: Vec<u8> = a.rgba.iter().skip(3).step_by(4).copied().collect();
        let b_alpha: Vec<u8> = b.rgba.iter().skip(3).step_by(4).copied().collect();
        assert_eq!(a_alpha, b_alpha, "shape (alpha) unchanged");
    }

    #[test]
    fn template_is_black_glyph_not_a_solid_tile() {
        let t = template();
        let n = t.rgba.len() / 4;
        for px in t.rgba.chunks_exact(4) {
            assert_eq!(&px[..3], &[0, 0, 0], "template color is pure black");
        }
        let opaque = t.rgba.chunks_exact(4).filter(|p| p[3] > 128).count();
        // Measured on the guest's menu bar: the old alpha-preserving template was an 83 %
        // opaque solid square. The glyph alone is about 21 %.
        assert!(
            (n / 10..n * 4 / 10).contains(&opaque),
            "glyph coverage {opaque}/{n} should be a shape, not a filled tile"
        );
    }
}
