//! Raw palettes: the fixed token tables and the `OKLCH` derivation for dynamic themes.

use super::color::{Oklch, Srgb};

/// Whether surfaces are dark with light text, or the reverse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scheme {
    Dark,
    Light,
}

/// A nine-step ramp. `s100` is nearest the text colour and `s900` nearest the background,
/// in both schemes, so the same step means the same role everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ramp<T> {
    pub(crate) s100: T,
    pub(crate) s200: T,
    pub(crate) s300: T,
    pub(crate) s400: T,
    pub(crate) s500: T,
    pub(crate) s600: T,
    pub(crate) s700: T,
    pub(crate) s800: T,
    pub(crate) s900: T,
}

impl<T: Copy> Ramp<T> {
    pub(crate) const fn from_array(steps: [T; 9]) -> Self {
        let [s100, s200, s300, s400, s500, s600, s700, s800, s900] = steps;
        Self {
            s100,
            s200,
            s300,
            s400,
            s500,
            s600,
            s700,
            s800,
            s900,
        }
    }

    pub(crate) const fn to_array(self) -> [T; 9] {
        [
            self.s100, self.s200, self.s300, self.s400, self.s500, self.s600, self.s700, self.s800,
            self.s900,
        ]
    }

    pub(crate) fn map<U: Copy>(self, f: impl FnMut(T) -> U) -> Ramp<U> {
        Ramp::from_array(self.to_array().map(f))
    }

    const fn reversed(self) -> Self {
        let mut steps = self.to_array();
        steps.reverse();
        Self::from_array(steps)
    }
}

const fn ramp(steps: [u32; 9]) -> Ramp<Srgb> {
    let [a, b, c, d, e, f, g, h, i] = steps;
    Ramp::from_array([
        Srgb::hex(a),
        Srgb::hex(b),
        Srgb::hex(c),
        Srgb::hex(d),
        Srgb::hex(e),
        Srgb::hex(f),
        Srgb::hex(g),
        Srgb::hex(h),
        Srgb::hex(i),
    ])
}

/// One theme's colours before they are resolved into [`super::Tokens`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Palette {
    pub(crate) scheme: Scheme,
    pub(crate) bg: Srgb,
    pub(crate) surface: Srgb,
    pub(crate) text: Srgb,
    /// Used at 16 % alpha.
    pub(crate) divider: Srgb,
    pub(crate) accent: Srgb,
    pub(crate) boost: Srgb,
    pub(crate) cut: Srgb,
    pub(crate) highlight: Srgb,
    pub(crate) neutral: Ramp<Srgb>,
    pub(crate) accent_ramp: Ramp<Srgb>,
    /// The warning icon and the unsaved-changes dot.
    pub(crate) warning: Srgb,
}

/// The warning colour of a theme whose accent is not near it.
const WARN: Srgb = Srgb::hex(0x00c9_a15c);
/// The warning colour beside an amber accent, which `WARN` cannot be told from.
const WARN_BESIDE_AMBER: Srgb = Srgb::hex(0x00f8_6e42);
/// How near `WARN` an accent's hue may come, in degrees, before the warning moves away.
const WARN_HUE_REACH: f64 = 45.0;

/// The warning colour that can be told from `accent`.
fn warning_beside(accent: Srgb) -> Srgb {
    let apart = (accent.to_oklch().h - WARN.to_oklch().h).abs() % 360.0;
    if apart.min(360.0 - apart) < WARN_HUE_REACH {
        WARN_BESIDE_AMBER
    } else {
        WARN
    }
}

/// What a dynamic theme knows; everything else is derived.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Seeds {
    pub(crate) scheme: Scheme,
    pub(crate) accent: Srgb,
    /// Hue (degrees) that tints the background and the neutral ramp.
    pub(crate) tint_hue: f64,
    pub(crate) boost: Srgb,
    pub(crate) cut: Srgb,
    pub(crate) highlight: Srgb,
    /// Exact background and text, when the source provides them.
    pub(crate) bg: Option<Srgb>,
    pub(crate) text: Option<Srgb>,
}

/// Lightness of ramp steps 100..900 (dark scheme order), read off the fixed tables.
const RAMP_L: [f64; 9] = [
    0.971, 0.930, 0.869, 0.779, 0.680, 0.579, 0.480, 0.381, 0.290,
];
/// Chroma of the neutral ramp per step.
const NEUTRAL_C: [f64; 9] = [
    0.012, 0.019, 0.025, 0.029, 0.030, 0.030, 0.025, 0.019, 0.011,
];
/// Accent ramp chroma per step, as a fraction of the seed accent's chroma.
const ACCENT_C: [f64; 9] = [0.12, 0.27, 0.52, 0.92, 1.0, 1.0, 0.83, 0.64, 0.38];
/// The cool blue-grey the native tables are tinted with.
pub(crate) const NATIVE_TINT_HUE: f64 = 270.0;
const LIGHT_TINT_HUE: f64 = 264.0;

fn oklch_ramp(chroma: [f64; 9], hue: f64, scheme: Scheme) -> Ramp<Srgb> {
    let mut chroma = chroma.into_iter();
    let dark = Ramp::from_array(
        RAMP_L.map(|l| Oklch::new(l, chroma.next().unwrap_or(0.0), hue).to_srgb()),
    );
    match scheme {
        Scheme::Dark => dark,
        Scheme::Light => dark.reversed(),
    }
}

impl Palette {
    /// Builds a full palette from seed colours with the same rule the fixed tables follow:
    /// fixed lightness steps, chroma scaled per step, one hue per ramp.
    pub(crate) fn derive(seeds: &Seeds) -> Self {
        let accent = seeds.accent.to_oklch();
        let tint = seeds.tint_hue;
        let (bg, surface, text, divider) = match seeds.scheme {
            Scheme::Dark => (
                Oklch::new(0.214, 0.027, tint),
                Oklch::new(0.268, 0.024, tint),
                Oklch::new(0.935, 0.005, tint),
                Oklch::new(0.925, 0.008, tint),
            ),
            Scheme::Light => (
                Oklch::new(0.970, 0.010, tint),
                Oklch::new(0.994, 0.003, tint),
                Oklch::new(0.251, 0.019, tint),
                Oklch::new(0.245, 0.025, tint),
            ),
        };
        Self {
            scheme: seeds.scheme,
            bg: seeds.bg.unwrap_or_else(|| bg.to_srgb()),
            surface: surface.to_srgb(),
            text: seeds.text.unwrap_or_else(|| text.to_srgb()),
            divider: divider.to_srgb(),
            accent: seeds.accent,
            boost: seeds.boost,
            cut: seeds.cut,
            highlight: seeds.highlight,
            neutral: oklch_ramp(NEUTRAL_C, tint, seeds.scheme),
            accent_ramp: oklch_ramp(ACCENT_C.map(|f| f * accent.c), accent.h, seeds.scheme),
            warning: warning_beside(seeds.accent),
        }
    }

    /// The native look around `accent` (the desktop's accent colour).
    pub(crate) fn native(scheme: Scheme, accent: Srgb) -> Self {
        let fixed = match scheme {
            Scheme::Dark => NATIVE_DARK,
            Scheme::Light => NATIVE_LIGHT,
        };
        Self::derive(&Seeds {
            scheme,
            accent,
            tint_hue: match scheme {
                Scheme::Dark => NATIVE_TINT_HUE,
                Scheme::Light => LIGHT_TINT_HUE,
            },
            boost: fixed.boost,
            cut: fixed.cut,
            highlight: fixed.highlight,
            bg: Some(fixed.bg),
            text: Some(fixed.text),
        })
    }
}

pub(crate) const NOCTURNE: Palette = Palette {
    scheme: Scheme::Dark,
    bg: Srgb::hex(0x0016_1826),
    surface: Srgb::hex(0x0023_2532),
    text: Srgb::hex(0x00e9_e9ed),
    divider: Srgb::hex(0x00e6_e6ec),
    accent: Srgb::hex(0x0091_84d9),
    boost: Srgb::hex(0x006f_bf9a),
    cut: Srgb::hex(0x00c9_8a82),
    highlight: Srgb::hex(0x00d8_a35c),
    neutral: ramp([
        0x00f3_f5fe,
        0x00e4_e7f5,
        0x00cf_d3e5,
        0x00b2_b6ca,
        0x0093_97ab,
        0x0075_798c,
        0x0059_5d6c,
        0x003f_424d,
        0x0029_2b31,
    ]),
    accent_ramp: ramp([
        0x00f5_f4ff,
        0x00e7_e5fe,
        0x00d2_cefd,
        0x00b5_abfc,
        0x0096_8ae0,
        0x0079_6cbf,
        0x005d_5294,
        0x0042_3a6a,
        0x002b_2741,
    ]),
    warning: WARN,
};

/// Nocturne with the amber of the icon and the website as its accent; the two curve
/// colours swap, so that they still differ.
pub(crate) const EMBER: Palette = Palette {
    accent: Srgb::hex(0x00d8_a35c),
    highlight: Srgb::hex(0x0091_84d9),
    accent_ramp: ramp([
        0x00fb_f4ec,
        0x00f4_e5d3,
        0x00eb_cfac,
        0x00de_ad6d,
        0x00c1_8d46,
        0x00a1_6f23,
        0x007c_5519,
        0x0059_3c12,
        0x0038_2813,
    ]),
    warning: WARN_BESIDE_AMBER,
    ..NOCTURNE
};

pub(crate) const NATIVE_DARK: Palette = Palette {
    scheme: Scheme::Dark,
    bg: Srgb::hex(0x0014_1926),
    surface: Srgb::hex(0x0022_2532),
    text: Srgb::hex(0x00e7_eaed),
    divider: Srgb::hex(0x00e6_ecec),
    accent: Srgb::hex(0x0034_8dff),
    boost: Srgb::hex(0x0050_c878),
    cut: Srgb::hex(0x00e6_5a5f),
    highlight: Srgb::hex(0x00f6_7400),
    neutral: ramp([
        0x00f2_f5fe,
        0x00e3_e7f5,
        0x00ce_d3e5,
        0x00b0_b7ca,
        0x0091_98ab,
        0x0073_7a8c,
        0x0058_5d6c,
        0x003f_424d,
        0x0029_2b31,
    ]),
    accent_ramp: ramp([
        0x00ec_f6ff,
        0x00d1_eaff,
        0x00a8_d6ff,
        0x0065_b6ff,
        0x003b_94ff,
        0x0013_73f1,
        0x000b_58bc,
        0x0008_3f87,
        0x0010_2a51,
    ]),
    warning: WARN,
};

pub(crate) const NATIVE_LIGHT: Palette = Palette {
    scheme: Scheme::Light,
    bg: Srgb::hex(0x00f2_f5fc),
    surface: Srgb::hex(0x00fc_fdff),
    text: Srgb::hex(0x001d_222b),
    divider: Srgb::hex(0x001f_1f2c),
    accent: Srgb::hex(0x0034_8dff),
    boost: Srgb::hex(0x0028_a050),
    cut: Srgb::hex(0x00c8_3c3c),
    highlight: Srgb::hex(0x00f6_7400),
    neutral: LIGHT_NEUTRAL,
    accent_ramp: ramp([
        0x0010_2a51,
        0x0008_3f87,
        0x000b_58bc,
        0x0013_73f1,
        0x003b_94ff,
        0x0065_b6ff,
        0x00a8_d6ff,
        0x00d1_eaff,
        0x00ec_f6ff,
    ]),
    warning: WARN,
};

const LIGHT_NEUTRAL: Ramp<Srgb> = ramp([
    0x0028_2b31,
    0x003d_434d,
    0x0057_5e6c,
    0x0071_7a8c,
    0x008f_98ab,
    0x00ae_b7ca,
    0x00cc_d4e5,
    0x00e1_e8f5,
    0x00f1_f6fe,
]);

pub(crate) const BREEZE_DARK: Palette = Palette {
    scheme: Scheme::Dark,
    bg: Srgb::hex(0x000c_1b24),
    surface: Srgb::hex(0x001a_2831),
    text: Srgb::hex(0x00e6_eaed),
    divider: Srgb::hex(0x00e6_ecec),
    accent: Srgb::hex(0x0026_9dd7),
    boost: Srgb::hex(0x0027_ae60),
    cut: Srgb::hex(0x00da_4453),
    highlight: Srgb::hex(0x00f6_7400),
    neutral: ramp([
        0x00ee_f7fd,
        0x00dc_eaf3,
        0x00c5_d7e3,
        0x00a7_bac8,
        0x0088_9ba9,
        0x006a_7d8a,
        0x0051_606a,
        0x0039_444c,
        0x0026_2c30,
    ]),
    accent_ramp: ramp([
        0x00ec_f7ff,
        0x00d2_ecfd,
        0x00a9_dcfb,
        0x0061_c3fa,
        0x002e_a3de,
        0x0000_84bd,
        0x0000_6693,
        0x0000_4869,
        0x000e_2f40,
    ]),
    warning: WARN,
};

pub(crate) const GRUVBOX: Palette = Palette {
    scheme: Scheme::Dark,
    bg: Srgb::hex(0x001e_190a),
    surface: Srgb::hex(0x002b_2618),
    text: Srgb::hex(0x00e6_ebe9),
    divider: Srgb::hex(0x00e6_ece6),
    accent: Srgb::hex(0x0079_9b8e),
    boost: Srgb::hex(0x0098_971a),
    cut: Srgb::hex(0x00cc_241d),
    highlight: Srgb::hex(0x00fa_bd2f),
    neutral: ramp([
        0x00f9_f5ec,
        0x00ed_e8da,
        0x00da_d4c2,
        0x00be_b7a3,
        0x009f_9884,
        0x0081_7a67,
        0x0063_5d4e,
        0x0046_4237,
        0x002d_2b25,
    ]),
    accent_ramp: ramp([
        0x00f2_f7f5,
        0x00e1_eae6,
        0x00c7_d9d2,
        0x00a0_c0b3,
        0x007f_a194,
        0x0061_8376,
        0x004a_645b,
        0x0034_4740,
        0x0024_2e2a,
    ]),
    warning: WARN,
};

pub(crate) const NORD: Palette = Palette {
    scheme: Scheme::Dark,
    bg: Srgb::hex(0x0013_1926),
    surface: Srgb::hex(0x0020_2632),
    text: Srgb::hex(0x00e6_eaec),
    divider: Srgb::hex(0x00e6_ecec),
    accent: Srgb::hex(0x0065_9cab),
    boost: Srgb::hex(0x00a3_be8c),
    cut: Srgb::hex(0x00bf_616a),
    highlight: Srgb::hex(0x00eb_cb8b),
    neutral: ramp([
        0x00f1_f6fe,
        0x00e1_e8f5,
        0x00cc_d4e5,
        0x00ae_b7ca,
        0x008f_98ab,
        0x0071_7a8c,
        0x0057_5e6c,
        0x003d_434d,
        0x0028_2b31,
    ]),
    accent_ramp: ramp([
        0x00f0_f7f9,
        0x00dc_ebef,
        0x00bd_dae2,
        0x008e_c1cf,
        0x006b_a2b2,
        0x004d_8393,
        0x0039_6571,
        0x0028_4851,
        0x001e_2e33,
    ]),
    warning: WARN,
};

pub(crate) const MATRIX: Palette = Palette {
    scheme: Scheme::Dark,
    bg: Srgb::hex(0x0012_1d11),
    surface: Srgb::hex(0x001f_291e),
    text: Srgb::hex(0x00e7_eae7),
    divider: Srgb::hex(0x00e6_ece6),
    accent: Srgb::hex(0x0000_b800),
    boost: Srgb::hex(0x0000_e650),
    cut: Srgb::hex(0x0000_7828),
    highlight: Srgb::hex(0x00b4_ff78),
    neutral: ramp([
        0x00f1_f8f0,
        0x00e1_ebe0,
        0x00cb_d8c9,
        0x00ad_bcab,
        0x008e_9d8c,
        0x0070_7f6f,
        0x0056_6155,
        0x003d_453c,
        0x0028_2d28,
    ]),
    accent_ramp: ramp([
        0x00e9_fce8,
        0x00ca_f6ca,
        0x0096_ed98,
        0x0000_de35,
        0x0000_bf00,
        0x0000_9e00,
        0x0000_7a00,
        0x0000_5700,
        0x0000_3700,
    ]),
    warning: WARN,
};

pub(crate) const LIGHT: Palette = Palette {
    scheme: Scheme::Light,
    bg: Srgb::hex(0x00f2_f5fc),
    surface: Srgb::hex(0x00fc_fdff),
    text: Srgb::hex(0x001d_222b),
    divider: Srgb::hex(0x001f_1f2c),
    accent: Srgb::hex(0x003c_97e9),
    boost: Srgb::hex(0x001e_963c),
    cut: Srgb::hex(0x00c8_3232),
    highlight: Srgb::hex(0x00dc_8200),
    neutral: LIGHT_NEUTRAL,
    accent_ramp: ramp([
        0x0013_2d46,
        0x000d_4473,
        0x0013_60a0,
        0x001c_7dce,
        0x0043_9df0,
        0x006d_bdff,
        0x00ad_d9ff,
        0x00d4_ebff,
        0x00ed_f7ff,
    ]),
    warning: WARN,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn seeds_of(table: &Palette) -> Seeds {
        Seeds {
            scheme: table.scheme,
            accent: table.accent,
            tint_hue: table.bg.to_oklch().h,
            boost: table.boost,
            cut: table.cut,
            highlight: table.highlight,
            bg: None,
            text: None,
        }
    }

    fn worst(derived: Ramp<Srgb>, table: Ramp<Srgb>) -> f64 {
        derived
            .to_array()
            .iter()
            .zip(table.to_array())
            .map(|(d, t)| d.to_oklab().distance(t.to_oklab()))
            .fold(0.0, f64::max)
    }

    #[test]
    fn deriving_from_a_fixed_themes_seeds_lands_on_its_table() {
        for (name, table) in [
            ("nocturne", NOCTURNE),
            ("ember", EMBER),
            ("breeze", BREEZE_DARK),
            ("gruvbox", GRUVBOX),
            ("nord", NORD),
            ("light", LIGHT),
        ] {
            let derived = Palette::derive(&seeds_of(&table));
            assert!(
                worst(derived.neutral, table.neutral) < 0.006,
                "{name} neutral"
            );
            assert!(
                worst(derived.accent_ramp, table.accent_ramp) < 0.006,
                "{name} accent"
            );
            for (what, d, t) in [
                ("bg", derived.bg, table.bg),
                ("surface", derived.surface, table.surface),
                ("text", derived.text, table.text),
            ] {
                let off = d.to_oklab().distance(t.to_oklab());
                assert!(off < 0.012, "{name} {what}: {off}");
            }
        }
    }

    #[test]
    fn the_warning_can_be_told_from_the_accent() {
        for (name, table) in [
            ("nocturne", NOCTURNE),
            ("ember", EMBER),
            ("native dark", NATIVE_DARK),
            ("native light", NATIVE_LIGHT),
            ("breeze", BREEZE_DARK),
            ("gruvbox", GRUVBOX),
            ("nord", NORD),
            ("matrix", MATRIX),
            ("light", LIGHT),
        ] {
            let apart = table.warning.to_oklab().distance(table.accent.to_oklab());
            assert!(apart > 0.1, "{name}: {apart:.3}");
        }
        // A desktop accent near the warning moves the warning; any other leaves it.
        let amber = Palette::native(Scheme::Dark, EMBER.accent);
        assert_eq!(amber.warning, EMBER.warning);
        let yellow = Palette::native(Scheme::Light, Srgb::hex(0x00e5_c07b));
        assert_eq!(yellow.warning, EMBER.warning);
        let blue = Palette::native(Scheme::Dark, NATIVE_DARK.accent);
        assert_eq!(blue.warning, NOCTURNE.warning);
    }

    #[test]
    fn native_palettes_track_their_tables() {
        for (name, table) in [("dark", NATIVE_DARK), ("light", NATIVE_LIGHT)] {
            let derived = Palette::native(table.scheme, table.accent);
            assert_eq!(derived.bg, table.bg, "{name}");
            assert_eq!(derived.text, table.text, "{name}");
            assert!(
                worst(derived.neutral, table.neutral) < 0.008,
                "{name} neutral"
            );
            // The saturated blue leaves the sRGB gamut at some steps, where clipping differs.
            assert!(
                worst(derived.accent_ramp, table.accent_ramp) < 0.025,
                "{name} accent"
            );
        }
    }

    #[test]
    fn light_ramps_run_dark_to_light() {
        let derived = Palette::native(Scheme::Light, Srgb::hex(0x00c0_3060));
        let steps = derived.accent_ramp.to_array().map(|c| c.to_oklab().l);
        assert!(steps.windows(2).all(|w| w[0] < w[1]), "{steps:?}");
        let dark = Palette::native(Scheme::Dark, Srgb::hex(0x00c0_3060));
        let steps = dark.neutral.to_array().map(|c| c.to_oklab().l);
        assert!(steps.windows(2).all(|w| w[0] > w[1]), "{steps:?}");
    }

    #[test]
    fn ramp_array_round_trip() {
        let r = Ramp::from_array([1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!((r.s100, r.s500, r.s900), (1, 5, 9));
        assert_eq!(r.reversed().to_array(), [9, 8, 7, 6, 5, 4, 3, 2, 1]);
        assert_eq!(r.map(|v| v * 2).s300, 6);
    }
}
