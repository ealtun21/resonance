//! The resolved design tokens: every colour, size, radius, type role, shadow and duration
//! a widget or page may use.

use std::time::Duration;

use gpui::{BoxShadow, FontWeight, Hsla, Pixels, Styled, px, relative};

use super::color::{Oklch, Srgb, contrast_color, gain_color};
use super::fonts;
use super::palette::{NOCTURNE, Palette, Ramp, Scheme};

/// The accent (or another base colour) at one of the mockup's fixed opacities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tint {
    /// 7 %: spectrum bars, the "playing now" card.
    Spectrum,
    /// 8 %: nav and row hover, the active list row, small curve fills, power fill.
    Hover,
    /// 9 %: the reference bounds band.
    Bounds,
    /// 10 %: the hero curve fill.
    CurveFill,
    /// 12 %: active pill or chip, outline button hover.
    Active,
    /// 14 %: active nav item, pressed outline button.
    Pressed,
    /// 16 %: the active segment.
    Segment,
    /// 22 %: selected node halo, ring glow.
    Halo,
    /// 30 %: wide glow.
    Glow,
    /// 35 %: text selection.
    Selection,
    /// 40 %: status tag border.
    TagBorder,
    /// 50 %: power button border, knob glow.
    Outline,
}

impl Tint {
    pub(crate) const fn alpha(self) -> f32 {
        match self {
            Self::Spectrum => 0.07,
            Self::Hover => 0.08,
            Self::Bounds => 0.09,
            Self::CurveFill => 0.10,
            Self::Active => 0.12,
            Self::Pressed => 0.14,
            Self::Segment => 0.16,
            Self::Halo => 0.22,
            Self::Glow => 0.30,
            Self::Selection => 0.35,
            Self::TagBorder => 0.40,
            Self::Outline => 0.50,
        }
    }

    /// `base` at this opacity: `Tint::Hover.of(t.boost)`.
    pub(crate) fn of(self, base: Hsla) -> Hsla {
        base.alpha(self.alpha())
    }
}

/// A length, or a few, that grow with the interface.
trait Scale {
    fn scaled(self, by: f32) -> Self;
}

impl Scale for Pixels {
    fn scaled(self, by: f32) -> Self {
        self * by
    }
}

impl<const N: usize> Scale for [Pixels; N] {
    fn scaled(self, by: f32) -> Self {
        self.map(|length| length * by)
    }
}

/// Defines a table of lengths that scales as a whole, so that no field is forgotten.
macro_rules! length_table {
    (
        $(#[$meta:meta])*
        pub(crate) struct $name:ident {
            $($(#[$doc:meta])* pub(crate) $field:ident: $length:ty,)*
        }
    ) => {
        $(#[$meta])*
        pub(crate) struct $name {
            $($(#[$doc])* pub(crate) $field: $length,)*
        }

        impl Scale for $name {
            fn scaled(self, by: f32) -> Self {
                Self { $($field: self.$field.scaled(by),)* }
            }
        }

        #[cfg(test)]
        impl $name {
            /// Every field with its name.
            fn lengths(&self) -> Vec<(&'static str, Vec<Pixels>)> {
                vec![$((stringify!($field), Vec::from(tests::AsSlice::as_lengths(&self.$field))),)*]
            }
        }
    };
}

length_table! {
/// Corner radii by role.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Radii {
    /// 2: slider tracks, list rails.
    pub(crate) track: Pixels,
    /// 3: meters and progress bars.
    pub(crate) meter: Pixels,
    /// 4: checkbox, scrollbar thumb, vertical slider track.
    pub(crate) small: Pixels,
    /// 6: the preamp readout, tooltips.
    pub(crate) readout: Pixels,
    /// 7: number fields, small buttons, icon buttons, badge.
    pub(crate) field: Pixels,
    /// 8: buttons, segmented control, chips, inputs, drop zones, wells, menus.
    pub(crate) control: Pixels,
    /// 10: cards, nav items, toggle, tags.
    pub(crate) card: Pixels,
    /// 12: dialogs and the tour card.
    pub(crate) dialog: Pixels,
}
}

length_table! {
/// The gaps and paddings the mockup uses, by their pixel value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Space {
    pub(crate) s2: Pixels,
    pub(crate) s3: Pixels,
    pub(crate) s4: Pixels,
    pub(crate) s5: Pixels,
    pub(crate) s6: Pixels,
    pub(crate) s7: Pixels,
    pub(crate) s8: Pixels,
    pub(crate) s9: Pixels,
    pub(crate) s10: Pixels,
    pub(crate) s11: Pixels,
    pub(crate) s12: Pixels,
    pub(crate) s14: Pixels,
    pub(crate) s16: Pixels,
    pub(crate) s18: Pixels,
    /// Card body padding: 14 vertical, 16 horizontal (12 vertical in list bodies).
    pub(crate) card_x: Pixels,
    pub(crate) card_y: Pixels,
    pub(crate) list_y: Pixels,
    /// Page padding (18) and the gap between cards (12).
    pub(crate) page: Pixels,
    pub(crate) card_gap: Pixels,
}
}

length_table! {
/// Heights of controls and fixed chrome.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Heights {
    /// Card head: 42, or 44 on the graph card.
    pub(crate) head: Pixels,
    pub(crate) head_tall: Pixels,
    pub(crate) top_bar: Pixels,
    pub(crate) rail: Pixels,
    pub(crate) rail_item: Pixels,
    pub(crate) status: Pixels,
    /// Text inputs: 30, or 34 for the hero search box.
    pub(crate) input: Pixels,
    pub(crate) input_large: Pixels,
    /// List and menu rows.
    pub(crate) menu_row: Pixels,
    pub(crate) menu_row_two_line: Pixels,
    /// Tallest a dropdown or menu grows before it scrolls.
    pub(crate) menu_max: Pixels,
}
}

length_table! {
/// Fixed sizes of the small parts widgets are drawn from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Sizes {
    pub(crate) icon_button: Pixels,
    /// The 24 px stepper variant of the icon button.
    pub(crate) icon_button_small: Pixels,
    pub(crate) badge: Pixels,
    pub(crate) checkbox: Pixels,
    pub(crate) toggle_w: Pixels,
    pub(crate) toggle_h: Pixels,
    pub(crate) toggle_knob: Pixels,
    /// Slider tracks (3 in the top bar, 4 elsewhere) and knobs (11 / 12 / 14).
    pub(crate) track_thin: Pixels,
    pub(crate) track: Pixels,
    pub(crate) knob_small: Pixels,
    pub(crate) knob: Pixels,
    pub(crate) knob_large: Pixels,
    /// Height of the box a horizontal slider occupies (its hit area).
    pub(crate) slider_box: Pixels,
    /// The vertical tone slider: 8 x 120 track, 18 knob.
    pub(crate) vtrack_w: Pixels,
    pub(crate) vtrack_h: Pixels,
    pub(crate) vknob: Pixels,
    /// Tallest the tone slider's track gets when it grows with its column.
    pub(crate) vtrack_max_h: Pixels,
    /// Simple mode: the hero and tone curve wells, an A / B answer card, and the width
    /// below which the two cards under the hero stack.
    pub(crate) simple_hero_plot: Pixels,
    pub(crate) simple_tone_plot: Pixels,
    pub(crate) simple_answer_card: Pixels,
    pub(crate) simple_card_min_w: Pixels,
    pub(crate) meter: Pixels,
    pub(crate) progress: Pixels,
    pub(crate) scrollbar: Pixels,
    pub(crate) rail_mark: Pixels,
    pub(crate) dot: Pixels,
    pub(crate) swatch: Pixels,
    pub(crate) border: Pixels,
    /// Length of a vertical divider between inline controls.
    pub(crate) divider: Pixels,
    pub(crate) focus_ring: Pixels,
    pub(crate) focus_offset: Pixels,
    /// Icon sizes used across the app.
    pub(crate) icon_xs: Pixels,
    pub(crate) icon_sm: Pixels,
    pub(crate) icon_md: Pixels,
    pub(crate) icon_lg: Pixels,
    pub(crate) icon_nav: Pixels,
    pub(crate) icon_empty: Pixels,
    pub(crate) dialog_w: Pixels,
    /// Dialogs that hold a long list, and the most height that list view takes.
    pub(crate) dialog_wide_w: Pixels,
    pub(crate) dialog_tall_h: Pixels,
    /// The file browser: dialog width, height of its content, and its preview pane.
    pub(crate) file_dialog_w: Pixels,
    pub(crate) file_dialog_h: Pixels,
    pub(crate) file_preview_w: Pixels,
    pub(crate) file_plot_h: Pixels,
    /// The curve well of the preview card.
    pub(crate) preview_plot_h: Pixels,
    pub(crate) toast_w: Pixels,
    pub(crate) tooltip_max_w: Pixels,
    /// Narrowest a menu or dropdown list gets.
    pub(crate) menu_min_w: Pixels,
    /// Narrowest a card gets before its grid drops a column.
    pub(crate) card_min_w: Pixels,
    /// Heights of the read-only plots inside cards.
    pub(crate) mini_curve: Pixels,
    pub(crate) channel_plot: Pixels,
    /// Text caret width, and the shortest a scrollbar thumb gets.
    pub(crate) caret: Pixels,
    pub(crate) thumb_min: Pixels,
    /// Pointer travel before a press on a number field counts as a drag.
    pub(crate) drag_slop: Pixels,
    /// Curve lines: the main one, a second series, and the dash and gap of a dashed one.
    pub(crate) curve: Pixels,
    pub(crate) curve_thin: Pixels,
    pub(crate) curve_dash: [Pixels; 2],
    /// Narrowest a Setup card gets before the grid drops a column, and the help dialog.
    pub(crate) setup_card_min_w: Pixels,
    pub(crate) help_w: Pixels,
}
}

/// Durations and the easing curve.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Motion {
    /// 350 ms: things that glide (tour ring, toast, dialog).
    pub(crate) glide: Duration,
    pub(crate) tooltip_delay: Duration,
    pub(crate) toast: Duration,
    pub(crate) caret_blink: Duration,
    pub(crate) spinner_turn: Duration,
    /// Type-ahead buffer lifetime in lists.
    pub(crate) type_ahead: Duration,
    /// How long after the wheel scrolled a page a slider under the pointer leaves it alone.
    pub(crate) wheel_hold: Duration,
    pub(crate) ease: fn(f32) -> f32,
}

/// The five control heights of the mockup, at 100 % zoom: 26, 28 (the default), 30, 32 and 34.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ControlSize {
    H26,
    #[default]
    H28,
    H30,
    H32,
    H34,
}

impl ControlSize {
    pub(crate) fn height(self, t: &Tokens) -> Pixels {
        t.scaled(match self {
            Self::H26 => px(26.0),
            Self::H28 => px(28.0),
            Self::H30 => px(30.0),
            Self::H32 => px(32.0),
            Self::H34 => px(34.0),
        })
    }

    /// Horizontal padding of a text button of this height.
    pub(crate) fn pad_x(self, t: &Tokens) -> Pixels {
        t.scaled(match self {
            Self::H26 => px(11.0),
            Self::H28 | Self::H30 => px(12.0),
            Self::H32 => px(14.0),
            Self::H34 => px(16.0),
        })
    }

    /// 7 up to 28 high, 8 above.
    pub(crate) const fn radius(self, radii: &Radii) -> Pixels {
        match self {
            Self::H26 | Self::H28 => radii.field,
            Self::H30 | Self::H32 | Self::H34 => radii.control,
        }
    }

    /// Horizontal padding of a pill of this height.
    pub(crate) fn pill_pad_x(self, t: &Tokens) -> Pixels {
        t.scaled(match self {
            Self::H28 => px(11.0),
            Self::H26 => px(12.0),
            Self::H30 | Self::H32 | Self::H34 => px(13.0),
        })
    }

    /// 12 px text, 12.5 on the two tall sizes.
    pub(crate) const fn text(self) -> TextRole {
        match self {
            Self::H26 | Self::H28 | Self::H30 => TextRole::Control,
            Self::H32 | Self::H34 => TextRole::ControlLarge,
        }
    }
}

/// Which embedded face a role uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    Ui,
    Mono,
}

impl Family {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Ui => fonts::UI,
            Self::Mono => fonts::MONO,
        }
    }
}

/// One named text role per row of the type table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextRole {
    /// "Resonance" in the top bar.
    Wordmark,
    /// Power ON / OFF.
    Power,
    /// Uppercase section label; tracked 1.4 px (see the `Kicker` widget).
    Kicker,
    /// Kicker side note, small field labels, status strip.
    Caption,
    /// Effect name, "Listening test".
    CardTitle,
    /// Tour and dialog titles.
    DialogTitle,
    /// Profile, app, output and setting names.
    RowTitle,
    /// Row meta line under a title.
    RowMeta,
    /// Segments, pills, small buttons, menu items.
    Control,
    /// Tune tabs, "Start the test", inputs.
    ControlLarge,
    /// Help and description text.
    Help,
    /// Longer explanatory text in dialogs and the tour.
    Body,
    /// Status tags.
    Tag,
    /// Labels under the rail icons.
    RailLabel,
    /// The big A / B letters.
    AbLetter,
    /// Selected band values, number fields.
    MonoValue,
    /// Preamp readout, chips, effect percent, band type.
    MonoControl,
    /// Slope / scope / Dyn boxes, mixer percents, activity values.
    MonoSmall,
    /// Meter values, slider gain, trial counter.
    MonoMeter,
    /// Graph axis labels.
    MonoAxis,
    /// Graph legend and hero words.
    Legend,
    /// The band number badge.
    Badge,
}

/// A resolved text style.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TextSpec {
    pub(crate) family: Family,
    pub(crate) size: Pixels,
    pub(crate) weight: FontWeight,
    /// Line height as a multiple of the size.
    pub(crate) line_height: f32,
    /// Extra space between letters; gpui cannot apply it, `Kicker` emulates it.
    pub(crate) tracking: Pixels,
    pub(crate) color: Hsla,
}

/// Applies a [`TextSpec`] to any element.
pub(crate) trait TextStyleExt: Styled + Sized {
    fn text_spec(self, spec: TextSpec) -> Self {
        self.font_family(spec.family.name())
            .text_size(spec.size)
            .font_weight(spec.weight)
            .line_height(relative(spec.line_height))
            .text_color(spec.color)
    }
}

impl<T: Styled> TextStyleExt for T {}

/// Everything a widget or page reads. Get it with `cx.theme()`.
#[derive(Debug, Clone)]
pub(crate) struct Tokens {
    /// The interface zoom, 1.0 at 100 %. Every length below already includes it.
    pub(crate) scale: f32,
    pub(crate) scheme: Scheme,
    /// Window background.
    pub(crate) bg: Hsla,
    /// Card fill.
    pub(crate) card: Hsla,
    /// Raised chrome fill (the table's `surface`).
    pub(crate) surface: Hsla,
    /// Inset fill: inputs, number fields, curve wells.
    pub(crate) well: Hsla,
    /// Floating surfaces: popovers, menus, dialogs, tooltips.
    pub(crate) popover: Hsla,
    /// Behind a modal dialog.
    pub(crate) scrim: Hsla,
    pub(crate) text: Hsla,
    /// Help, captions and other quiet text: neutral-500, one step stronger on light.
    pub(crate) text_muted: Hsla,
    /// The 1 px line around cards and controls, and between rows.
    pub(crate) border: Hsla,
    /// A stronger line: unchecked checkbox, dashed drop zones, popover edge.
    pub(crate) border_strong: Hsla,
    /// The table's fading-rule colour (16 % of a text-like tone).
    pub(crate) divider: Hsla,
    pub(crate) neutral: Ramp<Hsla>,
    pub(crate) accent: Hsla,
    pub(crate) accent_ramp: Ramp<Hsla>,
    /// Positive gain, "on", success.
    pub(crate) boost: Hsla,
    /// Negative gain, "off", danger.
    pub(crate) cut: Hsla,
    /// The orange result colour.
    pub(crate) highlight: Hsla,
    /// The unsaved-changes dot and warning tags.
    pub(crate) warn: Hsla,
    pub(crate) focus_ring: Hsla,
    /// Text and glyphs on a solid accent fill.
    pub(crate) on_accent: Hsla,
    /// The toggle knob when on.
    pub(crate) knob_on: Hsla,
    pub(crate) radius: Radii,
    pub(crate) space: Space,
    pub(crate) height: Heights,
    pub(crate) size: Sizes,
    pub(crate) motion: Motion,
    /// Opacity of a disabled control.
    pub(crate) disabled_opacity: f32,
    /// See [`Tokens::channel_color`].
    channels: [Hsla; 8],
}

const RADII: Radii = Radii {
    track: px(2.0),
    meter: px(3.0),
    small: px(4.0),
    readout: px(6.0),
    field: px(7.0),
    control: px(8.0),
    card: px(10.0),
    dialog: px(12.0),
};

const SPACE: Space = Space {
    s2: px(2.0),
    s3: px(3.0),
    s4: px(4.0),
    s5: px(5.0),
    s6: px(6.0),
    s7: px(7.0),
    s8: px(8.0),
    s9: px(9.0),
    s10: px(10.0),
    s11: px(11.0),
    s12: px(12.0),
    s14: px(14.0),
    s16: px(16.0),
    s18: px(18.0),
    card_x: px(16.0),
    card_y: px(14.0),
    list_y: px(12.0),
    page: px(18.0),
    card_gap: px(12.0),
};

const HEIGHTS: Heights = Heights {
    head: px(42.0),
    head_tall: px(44.0),
    top_bar: px(52.0),
    rail: px(64.0),
    rail_item: px(52.0),
    status: px(26.0),
    input: px(30.0),
    input_large: px(34.0),
    menu_row: px(30.0),
    menu_row_two_line: px(44.0),
    menu_max: px(288.0),
};

const SIZES: Sizes = Sizes {
    icon_button: px(28.0),
    icon_button_small: px(24.0),
    badge: px(26.0),
    checkbox: px(15.0),
    toggle_w: px(34.0),
    toggle_h: px(19.0),
    toggle_knob: px(14.0),
    track_thin: px(3.0),
    track: px(4.0),
    knob_small: px(11.0),
    knob: px(12.0),
    knob_large: px(14.0),
    slider_box: px(24.0),
    vtrack_w: px(8.0),
    vtrack_h: px(120.0),
    vknob: px(18.0),
    vtrack_max_h: px(340.0),
    simple_hero_plot: px(150.0),
    simple_tone_plot: px(96.0),
    simple_answer_card: px(64.0),
    simple_card_min_w: px(420.0),
    meter: px(5.0),
    progress: px(4.0),
    scrollbar: px(8.0),
    rail_mark: px(3.0),
    dot: px(6.0),
    swatch: px(10.0),
    border: px(1.0),
    divider: px(24.0),
    focus_ring: px(2.0),
    focus_offset: px(2.0),
    icon_xs: px(10.0),
    icon_sm: px(13.0),
    icon_md: px(15.0),
    icon_lg: px(17.0),
    icon_nav: px(19.0),
    icon_empty: px(28.0),
    dialog_w: px(420.0),
    dialog_wide_w: px(640.0),
    dialog_tall_h: px(560.0),
    file_dialog_w: px(760.0),
    file_dialog_h: px(500.0),
    file_preview_w: px(248.0),
    file_plot_h: px(92.0),
    preview_plot_h: px(110.0),
    toast_w: px(320.0),
    tooltip_max_w: px(280.0),
    menu_min_w: px(168.0),
    card_min_w: px(320.0),
    mini_curve: px(64.0),
    channel_plot: px(120.0),
    caret: px(1.5),
    thumb_min: px(24.0),
    drag_slop: px(3.0),
    curve: px(2.0),
    curve_thin: px(1.6),
    curve_dash: [px(5.0), px(4.0)],
    setup_card_min_w: px(360.0),
    help_w: px(780.0),
};

const MOTION: Motion = Motion {
    glide: Duration::from_millis(350),
    tooltip_delay: Duration::from_millis(500),
    toast: Duration::from_secs(4),
    caret_blink: Duration::from_millis(530),
    spinner_turn: Duration::from_millis(900),
    type_ahead: Duration::from_millis(700),
    wheel_hold: Duration::from_millis(400),
    ease: gpui::ease_in_out,
};

/// The unsaved-changes dot; fixed in the mockup, kept readable on light surfaces here.
const WARN: Srgb = Srgb::hex(0x00c9_a15c);
/// Contrast a semantic text colour must reach before it is adjusted, and the target.
const READABLE_FLOOR: f64 = 3.0;
const READABLE_TARGET: f64 = 4.5;
const WHITE: Srgb = Srgb::new(255, 255, 255);
/// The switch knob is white; an accent paler than this contrast gets a dark one.
const KNOB_FLOOR: f64 = 2.0;

/// Eight colours that can be told apart: the accent, the highlight, then each time the hue
/// and lightness farthest from all before it. The semantic colours of a theme can be too
/// close to each other for that.
fn channel_colors(scheme: Scheme, accent: Srgb, highlight: Srgb, card: Srgb) -> [Hsla; 8] {
    const CHROMA: f64 = 0.16;
    let lightness = match scheme {
        Scheme::Dark => [0.84, 0.66],
        Scheme::Light => [0.62, 0.44],
    };
    let candidates: Vec<Srgb> = lightness
        .into_iter()
        .flat_map(|l| (0..12).map(move |hue| Oklch::new(l, CHROMA, f64::from(hue) * 30.0)))
        .map(Oklch::to_srgb)
        .filter(|color| color.contrast(card) >= READABLE_FLOOR)
        .collect();
    let mut out = [
        accent, highlight, accent, accent, accent, accent, accent, accent,
    ];
    for at in 2..out.len() {
        let (taken, rest) = out.split_at_mut(at);
        let room = |color: &Srgb| {
            let lab = color.to_oklab();
            taken
                .iter()
                .map(|other| lab.distance(other.to_oklab()))
                .fold(f64::INFINITY, f64::min)
        };
        let best = candidates.iter().max_by(|a, b| room(a).total_cmp(&room(b)));
        if let (Some(slot), Some(best)) = (rest.first_mut(), best) {
            *slot = *best;
        }
    }
    out.map(Hsla::from)
}

impl Tokens {
    /// Resolves a raw palette. Two things differ from the tables on purpose:
    /// light schemes get a white card on a slightly deeper background with a visible
    /// border, and a semantic colour too dim to read on a card is lightened.
    pub(crate) fn resolve(palette: &Palette) -> Self {
        let n = palette.neutral;
        let (bg, card, well, border, border_strong) = match palette.scheme {
            Scheme::Dark => (palette.bg, n.s900, palette.bg, n.s800, n.s700),
            Scheme::Light => {
                let mut deeper = palette.bg.to_oklch();
                deeper.l -= 0.022;
                let bg = deeper.to_srgb();
                (bg, palette.surface, palette.bg, n.s700, n.s600)
            }
        };
        let readable = |color: Srgb| {
            if color.contrast(card) < READABLE_FLOOR {
                color.readable_on(card, READABLE_TARGET)
            } else {
                color
            }
        };
        let accent: Hsla = palette.accent.into();
        let scrim = match palette.scheme {
            Scheme::Dark => Srgb::new(10, 11, 22).alpha(0.55),
            Scheme::Light => Srgb::new(20, 24, 40).alpha(0.32),
        };
        Self {
            scale: 1.0,
            scheme: palette.scheme,
            bg: bg.into(),
            card: card.into(),
            surface: palette.surface.into(),
            well: well.into(),
            popover: card.into(),
            scrim,
            text: palette.text.into(),
            text_muted: match palette.scheme {
                Scheme::Dark => n.s500,
                Scheme::Light => n.s400,
            }
            .into(),
            border: border.into(),
            border_strong: border_strong.into(),
            divider: palette.divider.alpha(0.16),
            neutral: n.map(Hsla::from),
            accent,
            accent_ramp: palette.accent_ramp.map(Hsla::from),
            boost: readable(palette.boost).into(),
            cut: readable(palette.cut).into(),
            highlight: readable(palette.highlight).into(),
            warn: readable(WARN).into(),
            focus_ring: readable(palette.accent).into(),
            on_accent: contrast_color(accent),
            knob_on: if WHITE.contrast(palette.accent) < KNOB_FLOOR {
                contrast_color(accent)
            } else {
                WHITE.into()
            },
            radius: RADII,
            space: SPACE,
            height: HEIGHTS,
            size: SIZES,
            motion: MOTION,
            disabled_opacity: 0.45,
            channels: channel_colors(
                palette.scheme,
                palette.accent,
                readable(palette.highlight),
                card,
            ),
        }
    }

    /// These tokens, fresh from [`Self::resolve`], for an interface `scale` times as large.
    /// Hairlines stay one pixel.
    pub(crate) fn at_scale(self, scale: f32) -> Self {
        Self {
            scale,
            radius: self.radius.scaled(scale),
            space: self.space.scaled(scale),
            height: self.height.scaled(scale),
            size: Sizes {
                border: self.size.border,
                ..self.size.scaled(scale)
            },
            ..self
        }
    }

    /// A length that is not in the tables, at the current zoom.
    pub(crate) fn scaled(&self, length: Pixels) -> Pixels {
        length * self.scale
    }

    /// The accent at one of the mockup's fixed opacities.
    pub(crate) fn accent_tint(&self, tint: Tint) -> Hsla {
        tint.of(self.accent)
    }

    /// Text colour for a signed value: boost above zero, cut below, muted at zero.
    pub(crate) fn sign_color(&self, value: f64) -> Hsla {
        if value > 0.0 {
            self.boost
        } else if value < 0.0 {
            self.cut
        } else {
            self.text_muted
        }
    }

    /// Graph colour for a gain in dB: accent near zero, toward boost or cut with size.
    pub(crate) fn gain_color(&self, db: f64) -> Hsla {
        gain_color(db, self.accent, self.boost, self.cut)
    }

    /// Series colour for channel `index` of a per-channel plot, repeating after eight.
    pub(crate) fn channel_color(&self, index: usize) -> Hsla {
        let [first, ..] = self.channels;
        let index = index % self.channels.len();
        self.channels.get(index).copied().unwrap_or(first)
    }

    /// The style of a text role.
    pub(crate) fn role(&self, role: TextRole) -> TextSpec {
        let n = &self.neutral;
        let ui = |size: f32, weight: FontWeight, line_height: f32, color: Hsla| TextSpec {
            family: Family::Ui,
            size: self.scaled(px(size)),
            weight,
            line_height,
            tracking: px(0.0),
            color,
        };
        let mono = |size: f32, color: Hsla| TextSpec {
            family: Family::Mono,
            size: self.scaled(px(size)),
            weight: FontWeight::NORMAL,
            line_height: NORMAL_LINE,
            tracking: px(0.0),
            color,
        };
        match role {
            TextRole::Wordmark => ui(14.0, FontWeight::MEDIUM, 1.55, self.text),
            TextRole::Power => ui(13.0, FontWeight::SEMIBOLD, NORMAL_LINE, self.boost),
            TextRole::Kicker => TextSpec {
                tracking: self.scaled(px(1.4)),
                ..ui(11.0, FontWeight::NORMAL, 1.55, n.s400)
            },
            TextRole::Caption => ui(11.0, FontWeight::NORMAL, 1.55, self.text_muted),
            TextRole::CardTitle => ui(13.5, FontWeight::NORMAL, 1.55, self.text),
            TextRole::DialogTitle => ui(13.5, FontWeight::MEDIUM, 1.55, self.text),
            TextRole::RowTitle => ui(12.5, FontWeight::NORMAL, 1.55, self.text),
            TextRole::RowMeta => ui(11.0, FontWeight::NORMAL, 1.45, self.text_muted),
            TextRole::Control => ui(12.0, FontWeight::NORMAL, NORMAL_LINE, n.s300),
            TextRole::ControlLarge => ui(12.5, FontWeight::NORMAL, NORMAL_LINE, n.s300),
            TextRole::Help => ui(11.5, FontWeight::NORMAL, 1.5, self.text_muted),
            TextRole::Body => ui(12.0, FontWeight::NORMAL, 1.55, n.s300),
            TextRole::Tag => ui(10.5, FontWeight::NORMAL, 1.55, self.text_muted),
            TextRole::RailLabel => ui(9.5, FontWeight::NORMAL, NORMAL_LINE, n.s400),
            TextRole::AbLetter => ui(16.0, FontWeight::MEDIUM, NORMAL_LINE, n.s200),
            TextRole::MonoValue => mono(12.5, self.text),
            TextRole::MonoControl => mono(12.0, n.s300),
            TextRole::MonoSmall => mono(11.5, n.s400),
            TextRole::MonoMeter => mono(11.0, n.s400),
            TextRole::MonoAxis => mono(10.0, self.text_muted),
            TextRole::Legend => ui(11.0, FontWeight::NORMAL, NORMAL_LINE, n.s400),
            // The embedded mono face stops at Medium; the mockup asked for 600.
            TextRole::Badge => TextSpec {
                weight: FontWeight::MEDIUM,
                ..mono(13.0, self.on_accent)
            },
        }
    }

    /// Popover and menu elevation.
    pub(crate) fn shadow_popover(&self) -> Vec<BoxShadow> {
        self.shadow(6.0, 18.0, self.shade(0.55, 0.16))
    }

    /// Dialog elevation.
    pub(crate) fn shadow_dialog(&self) -> Vec<BoxShadow> {
        self.shadow(16.0, 40.0, self.shade(0.65, 0.20))
    }

    /// The soft drop under a large slider knob.
    pub(crate) fn shadow_knob(&self) -> Vec<BoxShadow> {
        self.shadow(2.0, 8.0, self.shade(0.45, 0.18))
    }

    /// The accent glow around the top-bar slider knob.
    pub(crate) fn shadow_glow(&self) -> Vec<BoxShadow> {
        self.shadow(0.0, 8.0, self.accent_tint(Tint::Outline))
    }

    fn shadow(&self, drop: f32, blur: f32, color: Hsla) -> Vec<BoxShadow> {
        let (drop, blur) = (self.scaled(px(drop)), self.scaled(px(blur)));
        vec![BoxShadow::new(px(0.0), drop, color).blur_radius(blur)]
    }

    fn shade(&self, dark: f32, light: f32) -> Hsla {
        Srgb::new(0, 0, 0).alpha(match self.scheme {
            Scheme::Dark => dark,
            Scheme::Light => light,
        })
    }
}

/// CSS `line-height: normal` for the embedded faces.
const NORMAL_LINE: f32 = 1.2;

impl Default for Tokens {
    fn default() -> Self {
        Self::resolve(&NOCTURNE)
    }
}

#[cfg(test)]
mod tests {
    use super::super::palette::{
        BREEZE_DARK, GRUVBOX, LIGHT, MATRIX, NATIVE_DARK, NATIVE_LIGHT, NORD,
    };
    use super::*;

    const ALL: [(&str, Palette); 8] = [
        ("nocturne", NOCTURNE),
        ("native dark", NATIVE_DARK),
        ("native light", NATIVE_LIGHT),
        ("breeze", BREEZE_DARK),
        ("gruvbox", GRUVBOX),
        ("nord", NORD),
        ("matrix", MATRIX),
        ("light", LIGHT),
    ];

    fn srgb(c: Hsla) -> Srgb {
        c.into()
    }

    pub(super) trait AsSlice {
        fn as_lengths(&self) -> &[Pixels];
    }

    impl AsSlice for Pixels {
        fn as_lengths(&self) -> &[Pixels] {
            std::slice::from_ref(self)
        }
    }

    impl<const N: usize> AsSlice for [Pixels; N] {
        fn as_lengths(&self) -> &[Pixels] {
            self
        }
    }

    #[test]
    fn zoom_scales_every_length_but_the_hairline() {
        let lengths = |t: &Tokens| {
            [
                t.radius.lengths(),
                t.space.lengths(),
                t.height.lengths(),
                t.size.lengths(),
            ]
            .concat()
        };
        let (plain, zoomed) = (Tokens::default(), Tokens::default().at_scale(1.5));
        let (before, after) = (lengths(&plain), lengths(&zoomed));
        assert_eq!(before.len(), after.len());
        for ((name, before), (_, after)) in before.into_iter().zip(after) {
            let factor = if name == "border" { 1.0 } else { 1.5 };
            let wanted: Vec<_> = before.iter().map(|length| *length * factor).collect();
            assert_eq!(after, wanted, "{name}");
        }
        for role in [TextRole::Kicker, TextRole::Body, TextRole::MonoAxis] {
            let (before, after) = (plain.role(role), zoomed.role(role));
            assert_eq!(after.size, before.size * 1.5, "{role:?}");
            assert_eq!(after.tracking, before.tracking * 1.5, "{role:?}");
        }
        for size in [ControlSize::H26, ControlSize::H34] {
            assert_eq!(size.height(&zoomed), size.height(&plain) * 1.5);
            assert_eq!(size.pad_x(&zoomed), size.pad_x(&plain) * 1.5);
            assert_eq!(size.pill_pad_x(&zoomed), size.pill_pad_x(&plain) * 1.5);
        }
        let blur = |t: &Tokens| t.shadow_dialog().first().map(|shadow| shadow.blur_radius);
        assert_eq!(blur(&zoomed), Some(px(60.0)));
    }

    #[test]
    fn dark_themes_use_the_table_colours() {
        let t = Tokens::resolve(&NOCTURNE);
        assert_eq!(srgb(t.bg), Srgb::hex(0x0016_1826));
        assert_eq!(srgb(t.card), Srgb::hex(0x0029_2b31));
        assert_eq!(srgb(t.border), Srgb::hex(0x003f_424d));
        assert_eq!(srgb(t.text), Srgb::hex(0x00e9_e9ed));
        assert_eq!(srgb(t.accent), Srgb::hex(0x0091_84d9));
        assert_eq!(srgb(t.boost), Srgb::hex(0x006f_bf9a));
        assert_eq!(srgb(t.cut), Srgb::hex(0x00c9_8a82));
        assert_eq!(srgb(t.highlight), Srgb::hex(0x00d8_a35c));
        assert_eq!(srgb(t.warn), Srgb::hex(0x00c9_a15c));
        assert_eq!(srgb(t.accent_ramp.s200), Srgb::hex(0x00e7_e5fe));
        assert_eq!(srgb(t.neutral.s400), Srgb::hex(0x00b2_b6ca));
    }

    #[test]
    fn light_cards_separate_from_the_background() {
        for palette in [LIGHT, NATIVE_LIGHT] {
            let t = Tokens::resolve(&palette);
            let (bg, card, border) = (srgb(t.bg), srgb(t.card), srgb(t.border));
            let step = card.to_oklab().l - bg.to_oklab().l;
            assert!(step > 0.04, "card vs bg lightness step {step}");
            assert!(border.contrast(card) > 1.4, "border on card");
            assert!(border.contrast(bg) > 1.2, "border on bg");
            assert!(srgb(t.border_strong).contrast(card) > 1.9, "strong border");
        }
    }

    #[test]
    fn semantic_colours_are_readable_on_cards_in_every_theme() {
        for (name, palette) in ALL {
            let t = Tokens::resolve(&palette);
            let card = srgb(t.card);
            for (what, color) in [
                ("boost", t.boost),
                ("cut", t.cut),
                ("highlight", t.highlight),
                ("warn", t.warn),
            ] {
                let ratio = srgb(color).contrast(card);
                assert!(ratio >= READABLE_FLOOR, "{name} {what}: {ratio:.2}");
            }
            assert!(srgb(t.text).contrast(card) > 9.0, "{name} text");
            assert!(srgb(t.text_muted).contrast(card) > 3.0, "{name} muted text");
        }
    }

    #[test]
    fn matrix_negative_gain_is_readable_and_still_not_the_boost_green() {
        let t = Tokens::resolve(&MATRIX);
        let (cut, boost) = (srgb(t.cut), srgb(t.boost));
        assert!(cut.contrast(srgb(t.card)) >= READABLE_TARGET);
        assert!(cut.contrast(srgb(t.bg)) >= READABLE_TARGET);
        assert!(
            boost.to_oklab().l - cut.to_oklab().l > 0.08,
            "boost stays brighter"
        );
    }

    #[test]
    fn tints_are_the_mockup_percentages() {
        let t = Tokens::default();
        for (tint, percent) in [
            (Tint::Spectrum, 7),
            (Tint::Hover, 8),
            (Tint::Bounds, 9),
            (Tint::CurveFill, 10),
            (Tint::Active, 12),
            (Tint::Pressed, 14),
            (Tint::Segment, 16),
            (Tint::Halo, 22),
            (Tint::Glow, 30),
            (Tint::Selection, 35),
            (Tint::TagBorder, 40),
            (Tint::Outline, 50),
        ] {
            let alpha = t.accent_tint(tint).a;
            assert!((alpha * 100.0 - percent as f32).abs() < 0.01, "{tint:?}");
        }
        assert_eq!(srgb(t.accent_tint(Tint::Active)), srgb(t.accent));
    }

    fn with_accent(accent: Srgb) -> Tokens {
        Tokens::resolve(&Palette { accent, ..NOCTURNE })
    }

    #[test]
    fn the_focus_ring_shows_with_every_accent() {
        for (name, palette) in ALL {
            let t = Tokens::resolve(&palette);
            let ratio = srgb(t.focus_ring).contrast(srgb(t.card));
            assert!(ratio >= READABLE_FLOOR, "{name}: {ratio:.2}");
        }
        let t = with_accent(Srgb::new(48, 0, 0));
        assert!(srgb(t.focus_ring).contrast(srgb(t.card)) >= READABLE_FLOOR);
        // An accent that shows is not touched.
        assert_eq!(Tokens::default().focus_ring, Tokens::default().accent);
    }

    #[test]
    fn the_switch_knob_stands_out_from_its_track() {
        let white = Srgb::new(255, 255, 255);
        for (name, palette) in ALL {
            assert_eq!(srgb(Tokens::resolve(&palette).knob_on), white, "{name}");
        }
        for pale in [0x00ff_d0dc, 0x00cb_beff, 0x00ee_eeee] {
            let t = with_accent(Srgb::hex(pale));
            let ratio = srgb(t.knob_on).contrast(srgb(t.accent));
            assert!(ratio >= READABLE_TARGET, "{pale:06x}: {ratio:.2}");
        }
    }

    #[test]
    fn sign_colours() {
        let t = Tokens::default();
        assert_eq!(t.sign_color(4.7), t.boost);
        assert_eq!(t.sign_color(-0.1), t.cut);
        assert_eq!(t.sign_color(0.0), t.text_muted);
        assert_eq!(t.gain_color(0.0), t.accent);
        assert_eq!(t.channel_color(0), t.accent);
        assert_eq!(t.channel_color(1), t.highlight);
        assert_eq!(t.channel_color(8), t.accent);
    }

    #[test]
    fn eight_channels_have_eight_colours() {
        for (name, palette) in ALL {
            let t = Tokens::resolve(&palette);
            let colors: Vec<_> = (0..8).map(|c| srgb(t.channel_color(c))).collect();
            for (index, a) in colors.iter().enumerate() {
                for b in colors.iter().skip(index + 1) {
                    let apart = a.to_oklab().distance(b.to_oklab());
                    assert!(apart > 0.14, "{name}: {a:?} {b:?} {apart:.3}");
                }
            }
        }
    }

    #[test]
    fn roles_match_the_type_table() {
        let t = Tokens::default();
        let kicker = t.role(TextRole::Kicker);
        assert_eq!((kicker.size, kicker.tracking), (px(11.0), px(1.4)));
        assert_eq!(kicker.color, t.neutral.s400);
        let value = t.role(TextRole::MonoValue);
        assert_eq!((value.family, value.size), (Family::Mono, px(12.5)));
        assert_eq!(t.role(TextRole::Power).weight, FontWeight::SEMIBOLD);
        assert_eq!(t.role(TextRole::Wordmark).weight, FontWeight::MEDIUM);
        assert_eq!(t.role(TextRole::Tag).size, px(10.5));
        assert_eq!(t.role(TextRole::RailLabel).size, px(9.5));
    }
}
