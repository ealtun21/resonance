//! sRGB colours, `OKLab` / `OKLCH` conversion and the colour helpers the graph uses.

use gpui::{Hsla, Rgba};

/// An opaque 8-bit sRGB colour: the form the token tables and colour files use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Srgb {
    pub(crate) r: u8,
    pub(crate) g: u8,
    pub(crate) b: u8,
}

/// A colour in `OKLab` (Björn Ottosson, 2020).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Oklab {
    pub(crate) l: f64,
    pub(crate) a: f64,
    pub(crate) b: f64,
}

/// `OKLab` in polar form; `h` is in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Oklch {
    pub(crate) l: f64,
    pub(crate) c: f64,
    pub(crate) h: f64,
}

fn to_linear(channel: u8) -> f64 {
    let c = f64::from(channel) / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(linear: f64) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let encoded = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

impl Srgb {
    pub(crate) const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// From `0xRRGGBB`.
    pub(crate) const fn hex(value: u32) -> Self {
        Self {
            r: ((value >> 16) & 0xff) as u8,
            g: ((value >> 8) & 0xff) as u8,
            b: (value & 0xff) as u8,
        }
    }

    /// Parses `#rrggbb`; extra digits (an alpha pair) are ignored.
    pub(crate) fn parse_hex(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if !digits.bytes().take(6).all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |at: usize| {
            digits
                .get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        };
        Some(Self::new(channel(0)?, channel(2)?, channel(4)?))
    }

    pub(crate) fn to_oklab(self) -> Oklab {
        let (r, g, b) = (to_linear(self.r), to_linear(self.g), to_linear(self.b));
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        Oklab {
            l: 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
            a: 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
            b: 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
        }
    }

    pub(crate) fn to_oklch(self) -> Oklch {
        self.to_oklab().to_oklch()
    }

    /// Per-channel interpolation in sRGB bytes, `t` clamped to 0..=1.
    pub(crate) fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        Self::new(
            mix(self.r, other.r),
            mix(self.g, other.g),
            mix(self.b, other.b),
        )
    }

    /// WCAG relative luminance, 0..=1.
    pub(crate) fn luminance(self) -> f64 {
        0.2126 * to_linear(self.r) + 0.7152 * to_linear(self.g) + 0.0722 * to_linear(self.b)
    }

    /// WCAG contrast ratio against `other`, 1..=21.
    pub(crate) fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Mean of the three channels, the old GUI's light/dark test.
    pub(crate) fn mean(self) -> u32 {
        (u32::from(self.r) + u32::from(self.g) + u32::from(self.b)) / 3
    }

    /// Moves the `OKLCH` lightness away from `backdrop` until the WCAG contrast against it
    /// reaches `ratio`; returns `self` when it already does.
    pub(crate) fn readable_on(self, backdrop: Self, ratio: f64) -> Self {
        let lighter = backdrop.luminance() < 0.18;
        let mut lch = self.to_oklch();
        let mut out = self;
        for _ in 0..40 {
            if out.contrast(backdrop) >= ratio {
                break;
            }
            lch.l = (lch.l + if lighter { 0.015 } else { -0.015 }).clamp(0.0, 1.0);
            out = lch.to_srgb();
        }
        out
    }

    /// This colour at `alpha` (0..=1), ready for a style.
    pub(crate) fn alpha(self, alpha: f32) -> Hsla {
        Hsla::from(self).alpha(alpha)
    }
}

impl From<Srgb> for Rgba {
    fn from(c: Srgb) -> Self {
        Self {
            r: f32::from(c.r) / 255.0,
            g: f32::from(c.g) / 255.0,
            b: f32::from(c.b) / 255.0,
            a: 1.0,
        }
    }
}

impl From<Srgb> for Hsla {
    fn from(c: Srgb) -> Self {
        Rgba::from(c).into()
    }
}

impl From<Hsla> for Srgb {
    /// Drops alpha.
    fn from(c: Hsla) -> Self {
        let rgba = c.to_rgb();
        let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        Self::new(byte(rgba.r), byte(rgba.g), byte(rgba.b))
    }
}

impl Oklab {
    pub(crate) fn to_oklch(self) -> Oklch {
        Oklch {
            l: self.l,
            c: self.a.hypot(self.b),
            h: self.b.atan2(self.a).to_degrees().rem_euclid(360.0),
        }
    }

    /// Back to sRGB; out-of-gamut channels are clipped (what the token tables did).
    pub(crate) fn to_srgb(self) -> Srgb {
        let l = (self.l + 0.396_337_777_4 * self.a + 0.215_803_757_3 * self.b).powi(3);
        let m = (self.l - 0.105_561_345_8 * self.a - 0.063_854_172_8 * self.b).powi(3);
        let s = (self.l - 0.089_484_177_5 * self.a - 1.291_485_548_0 * self.b).powi(3);
        Srgb::new(
            from_linear(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s),
            from_linear(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s),
            from_linear(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s),
        )
    }

    /// Euclidean distance in `OKLab` (a perceptual colour difference).
    #[cfg(test)]
    pub(crate) fn distance(self, other: Self) -> f64 {
        ((self.l - other.l).powi(2) + (self.a - other.a).powi(2) + (self.b - other.b).powi(2))
            .sqrt()
    }
}

impl Oklch {
    pub(crate) const fn new(l: f64, c: f64, h: f64) -> Self {
        Self { l, c, h }
    }

    pub(crate) fn to_oklab(self) -> Oklab {
        let h = self.h.to_radians();
        Oklab {
            l: self.l,
            a: self.c * h.cos(),
            b: self.c * h.sin(),
        }
    }

    pub(crate) fn to_srgb(self) -> Srgb {
        self.to_oklab().to_srgb()
    }
}

/// Interpolates two style colours per sRGB channel; the result is opaque.
pub(crate) fn lerp_color(a: Hsla, b: Hsla, t: f32) -> Hsla {
    Srgb::from(a).lerp(Srgb::from(b), t).into()
}

/// Near-white on dark backdrops, near-black on light ones.
pub(crate) fn contrast_color(backdrop: Hsla) -> Hsla {
    let c = Srgb::from(backdrop);
    let luma = 0.299 * f32::from(c.r) + 0.587 * f32::from(c.g) + 0.114 * f32::from(c.b);
    if luma < 128.0 {
        Srgb::new(245, 245, 250).into()
    } else {
        Srgb::new(15, 15, 20).into()
    }
}

/// The edit clamp for band gain in dB; gain colours scale against it.
pub(crate) const GAIN_LIMIT_DB: f64 = 40.0;

/// Accent near 0 dB, tinting toward `boost` or `cut` as the magnitude grows.
pub(crate) fn gain_color(db: f64, accent: Hsla, boost: Hsla, cut: Hsla) -> Hsla {
    if db.abs() < 0.3 {
        return accent;
    }
    let t = (db.abs() / GAIN_LIMIT_DB).clamp(0.0, 1.0) as f32;
    lerp_color(accent, if db > 0.0 { boost } else { cut }, t)
}

/// A frequency as a colour, like visible light: red sub-bass to violet treble (log 20 Hz..20 kHz).
pub(crate) fn freq_color(hz: f64) -> Hsla {
    const STOPS: [(f32, Srgb); 7] = [
        (0.00, Srgb::new(226, 108, 108)),
        (0.17, Srgb::new(226, 150, 84)),
        (0.34, Srgb::new(220, 200, 100)),
        (0.50, Srgb::new(124, 202, 134)),
        (0.66, Srgb::new(96, 202, 202)),
        (0.83, Srgb::new(104, 162, 236)),
        (1.00, Srgb::new(172, 134, 236)),
    ];
    let (low, high) = (20f64.log10(), 20_000f64.log10());
    let t = (((hz.max(1.0).log10() - low) / (high - low)) as f32).clamp(0.0, 1.0);
    STOPS
        .windows(2)
        .find_map(|pair| match pair {
            [(t0, c0), (t1, c1)] if t <= *t1 => Some(c0.lerp(*c1, (t - t0) / (t1 - t0))),
            _ => None,
        })
        .unwrap_or(Srgb::new(172, 134, 236))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_parse_agree() {
        assert_eq!(Srgb::hex(0x0091_84d9), Srgb::new(0x91, 0x84, 0xd9));
        assert_eq!(Srgb::parse_hex("#9184d9"), Some(Srgb::hex(0x0091_84d9)));
        assert_eq!(Srgb::parse_hex("#9184D9ff"), Some(Srgb::hex(0x0091_84d9)));
        assert_eq!(Srgb::parse_hex("9184d9"), None);
        assert_eq!(Srgb::parse_hex("#9184"), None);
        assert_eq!(Srgb::parse_hex("#zzzzzz"), None);
    }

    #[test]
    fn oklab_round_trip_is_exact_for_srgb_bytes() {
        for value in [
            0x0000_0000,
            0x00ff_ffff,
            0x0091_84d9,
            0x0016_1826,
            0x00ff_0000,
            0x0000_ff00,
            0x0000_00ff,
            0x00d8_a35c,
            0x0080_8080,
        ] {
            let c = Srgb::hex(value);
            assert_eq!(c.to_oklab().to_srgb(), c, "lab {value:06x}");
            assert_eq!(c.to_oklch().to_srgb(), c, "lch {value:06x}");
        }
    }

    #[test]
    fn oklab_reference_values() {
        let white = Srgb::hex(0x00ff_ffff).to_oklab();
        assert!((white.l - 1.0).abs() < 1e-3 && white.a.abs() < 1e-3 && white.b.abs() < 1e-3);
        let accent = Srgb::hex(0x0091_84d9).to_oklch();
        assert!((accent.l - 0.660).abs() < 2e-3, "{accent:?}");
        assert!((accent.c - 0.124).abs() < 2e-3, "{accent:?}");
        assert!((accent.h - 289.6).abs() < 0.5, "{accent:?}");
    }

    #[test]
    fn contrast_ratio_matches_wcag() {
        let (black, white) = (Srgb::hex(0), Srgb::hex(0x00ff_ffff));
        assert!((black.contrast(white) - 21.0).abs() < 1e-6);
        assert!((white.contrast(white) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn readable_on_lifts_only_when_needed() {
        let card = Srgb::hex(0x0028_2d28);
        let dim = Srgb::hex(0x0000_7828);
        assert!(dim.contrast(card) < 3.0);
        assert!(dim.readable_on(card, 4.5).contrast(card) >= 4.5);
        let fine = Srgb::hex(0x00c9_8a82);
        assert_eq!(fine.readable_on(Srgb::hex(0x0029_2b31), 4.5), fine);
        let on_white = Srgb::hex(0x00a0_e0a0).readable_on(Srgb::hex(0x00ff_ffff), 4.5);
        assert!(on_white.contrast(Srgb::hex(0x00ff_ffff)) >= 4.5);
    }

    #[test]
    fn lerp_clamps_and_hits_ends() {
        let (a, b) = (Srgb::new(0, 100, 200), Srgb::new(200, 100, 0));
        assert_eq!(a.lerp(b, -1.0), a);
        assert_eq!(a.lerp(b, 2.0), b);
        assert_eq!(a.lerp(b, 0.5), Srgb::new(100, 100, 100));
    }

    #[test]
    fn contrast_color_flips_at_mid_luma() {
        let dark: Hsla = Srgb::hex(0x0016_1826).into();
        let light: Hsla = Srgb::hex(0x00f2_f5fc).into();
        assert_eq!(Srgb::from(contrast_color(dark)), Srgb::new(245, 245, 250));
        assert_eq!(Srgb::from(contrast_color(light)), Srgb::new(15, 15, 20));
    }

    #[test]
    fn gain_color_by_sign_and_magnitude() {
        let accent: Hsla = Srgb::new(100, 100, 100).into();
        let boost: Hsla = Srgb::new(0, 200, 0).into();
        let cut: Hsla = Srgb::new(200, 0, 0).into();
        assert_eq!(gain_color(0.2, accent, boost, cut), accent);
        assert_eq!(
            Srgb::from(gain_color(40.0, accent, boost, cut)),
            Srgb::new(0, 200, 0)
        );
        assert_eq!(
            Srgb::from(gain_color(-80.0, accent, boost, cut)),
            Srgb::new(200, 0, 0)
        );
        assert_eq!(
            Srgb::from(gain_color(20.0, accent, boost, cut)),
            Srgb::new(50, 150, 50)
        );
    }

    #[test]
    fn freq_color_stops() {
        assert_eq!(Srgb::from(freq_color(20.0)), Srgb::new(226, 108, 108));
        assert_eq!(Srgb::from(freq_color(5.0)), Srgb::new(226, 108, 108));
        assert_eq!(Srgb::from(freq_color(20_000.0)), Srgb::new(172, 134, 236));
        assert_eq!(Srgb::from(freq_color(96_000.0)), Srgb::new(172, 134, 236));
        let mid = Srgb::from(freq_color(632.455_532));
        assert!(mid.g > 195 && mid.r < 135, "{mid:?}");
    }
}
