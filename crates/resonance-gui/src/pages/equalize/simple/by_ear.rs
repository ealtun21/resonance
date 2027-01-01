//! "Tune by ear": eight named tone sliders under the curve they shape.

use gpui::{AnyElement, ClickEvent, Context, Div, IntoElement, Pixels, div, prelude::*};

use super::{Simple, Sound, curve, curve_x};
use crate::icons::Icon;
use crate::kit::{
    IconButton, ListRow, MiniPlot, Pill, PlotFill, SectionHead, Series, VSlider, ValueRange,
};
use crate::model::format;
use crate::model::tone::{self, EditPhase, StartingPoint, Step, TONE_LIMIT_DB, ToneSlot};
use crate::pages::{HeightClass, WidthClass, WindowClass, section};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint, Tokens};

const TONE: ValueRange = ValueRange::new(-TONE_LIMIT_DB, TONE_LIMIT_DB, 1.0);
/// Values closer than this read the same in a label.
const SAME_DB: f64 = 0.05;

/// What a starting point does to the sound, in a few words.
const fn hint(point: StartingPoint) -> &'static str {
    match point {
        StartingPoint::Flat => "all sliders at 0",
        StartingPoint::Warm => "more bass, softer treble",
        StartingPoint::Bright => "more treble",
        StartingPoint::BassBoost => "more rumble and bass",
    }
}

/// How high the row of sliders is around a track of `track`: the value, the two buttons,
/// the name and the frequency with the space between them, and the knob's overhang.
fn columns_height(track: Pixels, t: &Tokens) -> Pixels {
    let lines = t.space.s16 * 3.0;
    let buttons = t.size.icon_button_small * 2.0;
    let between = t.space.s6 * 5.0;
    lines + buttons + between + t.size.vknob + track
}

/// The shortest the tracks get: a low window gives up a part of them before it scrolls.
fn least_track(class: WindowClass, t: &Tokens) -> Pixels {
    match class.height {
        HeightClass::Low => t.size.vtrack_min_h,
        HeightClass::Regular | HeightClass::Tall => t.size.vtrack_h,
    }
}

/// `+2 dB`, `−1.5 dB`, `0 dB`.
pub(super) fn tone_label(db: f64) -> String {
    if db.abs() < SAME_DB {
        return "0 dB".to_owned();
    }
    let decimals = usize::from((db - db.round()).abs() >= SAME_DB);
    format!("{} dB", format::signed(db, decimals))
}

/// `60 Hz`, `2.4 kHz`.
fn freq_label(hz: f64) -> String {
    if hz >= 1000.0 {
        format!("{} kHz", hz / 1000.0)
    } else {
        format!("{hz} Hz")
    }
}

/// Moves a curve position (`curve_x`) so that every slider's frequency sits above the
/// middle of its column; in between the axis is stretched evenly.
pub(super) fn over_columns(x: f32) -> f32 {
    let columns = ToneSlot::ALL.len() as f32;
    let anchors = std::iter::once((0.0, 0.0))
        .chain(
            ToneSlot::ALL
                .into_iter()
                .enumerate()
                .map(|(index, slot)| (curve_x(slot.freq()), (index as f32 + 0.5) / columns)),
        )
        .chain(std::iter::once((1.0, 1.0)));
    anchors
        .clone()
        .zip(anchors.skip(1))
        .find(|&(_, (to, _))| x <= to)
        .map_or(1.0, |((from, a), (to, b))| {
            a + (b - a) * (x - from) / (to - from).max(f32::EPSILON)
        })
}

impl Simple {
    /// The curve over the sliders that shape it; the starting points in a panel beside
    /// them or, in a narrow window, in a row under them.
    pub(super) fn by_ear(
        &self,
        sound: Sound,
        class: WindowClass,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        // A low window has no room for the curve: the names under the sliders come first.
        let low = class.height == HeightClass::Low;
        let tone = self.app.read(cx).tone();
        let columns = ToneSlot::ALL
            .into_iter()
            .enumerate()
            .map(|(index, slot)| Self::column(index, slot, tone.get(slot), sound, cx));
        let (plot, layered) = self.tone_curve(sound, cx);
        // The curve is at its least until the tracks are long enough; then both share the
        // height, and once the tracks end the curve takes the rest.
        let plot = (!low).then(|| {
            div()
                .debug_selector(|| "tone-curve".into())
                .flex()
                .flex_col()
                .flex_grow(1.0)
                .flex_shrink_0()
                .flex_basis(t.size.simple_tone_plot)
                .child(plot)
        });
        let sliders = div()
            .flex()
            .flex_grow(1.0)
            .flex_shrink(1.0)
            .flex_basis(columns_height(t.size.vtrack_sharing_h, t))
            .min_h(columns_height(least_track(class, t), t))
            .max_h(columns_height(t.size.vtrack_max_h, t))
            .children(columns);
        // One block, as wide as the curve: every slider stays under its part of it.
        let block = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            // Its parts share the height it is given; it asks for none itself.
            .min_h_0()
            .max_w(t.size.tone_column_max_w * ToneSlot::ALL.len() as f32)
            .gap(t.space.s16)
            .children(plot)
            .child(sliders);
        let caption = if layered && !low {
            "Changes apply live. The dashed line is your EQ without these sliders."
        } else {
            "Changes apply live."
        };
        let caption = div().text_spec(t.role(TextRole::Help)).child(caption);
        match class.width {
            WidthClass::Compact => block.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(t.space.s8)
                    .min_h(Self::chips_height(class, t))
                    .child(
                        div()
                            .flex_none()
                            .text_spec(t.role(TextRole::Caption))
                            .child("Start from"),
                    )
                    .children(self.starting_points(Shape::Chip, sound, cx))
                    // Where the row is too short for it, the sentence breaks inside its end.
                    .child(caption.flex_1().min_w_0().text_right()),
            ),
            // Centred together once the block is as wide as it gets.
            WidthClass::Regular | WidthClass::Wide => div()
                .flex()
                .flex_1()
                .min_h_0()
                .justify_center()
                .gap(t.space.gutter)
                .child(block)
                .child(
                    section(SectionHead::new("Start from"), cx)
                        .debug_selector(|| "simple-panel".into())
                        .flex_none()
                        .w(t.size.panel_w)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .border_t(t.size.border)
                                .border_color(t.border)
                                .children(self.starting_points(Shape::Row, sound, cx)),
                        )
                        .child(caption.max_w(t.size.prose_max_w)),
                ),
        }
    }

    /// The height of the row of chips under the sliders of a narrow window: a chip, or the
    /// two lines the long caption may take beside them.
    fn chips_height(class: WindowClass, t: &Tokens) -> Pixels {
        let chip = ControlSize::H28.height(t);
        let help = t.role(TextRole::Help);
        match class.height {
            HeightClass::Low => chip,
            HeightClass::Regular | HeightClass::Tall => {
                chip.max(help.size * help.line_height * 2.0)
            }
        }
    }

    /// The least height of this tab in a narrow window: the curve at its least, the tracks
    /// at their shortest, the chips. Lower than this, the page scrolls.
    pub(super) fn by_ear_least_height(class: WindowClass, t: &Tokens) -> Pixels {
        let curve = match class.height {
            HeightClass::Low => Pixels::ZERO,
            HeightClass::Regular | HeightClass::Tall => t.size.simple_tone_plot + t.space.s16,
        };
        let sliders = columns_height(least_track(class, t), t);
        curve + sliders + t.space.s16 + Self::chips_height(class, t)
    }

    /// The four starting points; the one the sliders match looks selected.
    fn starting_points(&self, shape: Shape, sound: Sound, cx: &Context<Self>) -> Vec<Div> {
        let t = cx.theme();
        let locked = sound != Sound::Ready;
        let current = StartingPoint::matching(&self.app.read(cx).tone());
        StartingPoint::ALL
            .into_iter()
            .enumerate()
            .map(|(index, point)| {
                let on = current == Some(point);
                let choose = move |this: &mut Self, cx: &mut Context<Self>| {
                    this.app
                        .update(cx, |session| session.use_starting_point(point));
                };
                let control: AnyElement = match shape {
                    Shape::Chip => Pill::new(("start", index), point.label(), on)
                        .size(ControlSize::H28)
                        .when(locked, Pill::disabled)
                        .on_change(cx.listener(move |this, _: &bool, _, cx| choose(this, cx)))
                        .into_any_element(),
                    Shape::Row => ListRow::new(("start", index), point.label())
                        .trailing(
                            div()
                                .text_spec(t.role(TextRole::Caption))
                                .child(hint(point)),
                        )
                        .when(on, ListRow::active)
                        .map(|row| {
                            if locked {
                                row.muted()
                            } else {
                                row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    choose(this, cx);
                                }))
                            }
                        })
                        .into_any_element(),
                };
                div()
                    .when(on, |mark| mark.debug_selector(|| "start-selected".into()))
                    .child(
                        div()
                            .debug_selector(move || format!("start-{index}"))
                            .child(control),
                    )
            })
            .collect()
    }

    /// The whole EQ over the columns and, dashed, what it is without the sliders. The flag
    /// says whether there is such a second line.
    fn tone_curve(&self, sound: Sound, cx: &Context<Self>) -> (MiniPlot, bool) {
        let t = cx.theme();
        let over = |points: Vec<(f32, f32)>| {
            points
                .into_iter()
                .map(|(x, db)| (over_columns(x), db))
                .collect::<Vec<_>>()
        };
        let state = self.app.model(cx).state();
        let rest = state.and_then(|state| {
            let rest: Vec<_> = state
                .bands
                .iter()
                .filter(|band| band.enabled && ToneSlot::of(band).is_none())
                .cloned()
                .collect();
            (!rest.is_empty()).then(|| over(curve(&rest, state.sample_rate)))
        });
        let whole = state.map_or_else(Vec::new, |state| {
            over(curve(&state.bands, state.sample_rate))
        });
        let whole = if sound == Sound::Ready {
            Series::new(whole).fill(PlotFill::ToZero, t.accent_tint(Tint::Hover))
        } else {
            Series::new(whole).color(t.text_muted)
        };
        let layered = rest.is_some();
        let plot = MiniPlot::new("tone-curve").label("Your tone on top of the rest of the EQ");
        let plot = match rest {
            Some(rest) => plot.series(Series::new(rest).color(t.neutral.s500).dashed()),
            None => plot,
        };
        let plot = plot.series(whole).flex_1().rounded(t.radius.card);
        (plot, layered)
    }

    fn column(
        index: usize,
        slot: ToneSlot,
        value: f64,
        sound: Sound,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        let locked = sound != Sound::Ready;
        let name = slot.label();
        let step = |by: Step| {
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.app.update(cx, |session| {
                    let next = tone::stepped(session.tone().get(slot), by);
                    session.set_tone(slot, next, EditPhase::Commit);
                });
            })
        };
        let slider = VSlider::new(("tone", index), value, TONE)
            .grow()
            .label(name)
            .default_value(0.0)
            .when(locked, VSlider::disabled)
            .on_begin(cx.listener(|this, _: &f64, _, cx| {
                this.app.update(cx, |session| session.model.begin_gesture());
            }))
            .on_change(cx.listener(move |this, db: &f64, _, cx| {
                this.app
                    .update(cx, |session| session.set_tone(slot, *db, EditPhase::Live));
            }))
            .on_end(cx.listener(move |this, db: &f64, _, cx| {
                this.app.update(cx, |session| {
                    session.set_tone(slot, *db, EditPhase::Commit);
                    session.model.end_gesture();
                });
            }));
        // A line of its own height each, so that the row's height is known without the fonts.
        let line = |role: TextRole| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(t.space.s16)
                .whitespace_nowrap()
                .text_spec(t.role(role))
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(t.space.s6)
            .child(
                line(TextRole::MonoMeter)
                    .text_color(t.sign_color(value))
                    .child(tone_label(value)),
            )
            .child(
                div()
                    .debug_selector(move || format!("tone-up-{index}"))
                    .flex_none()
                    .child(
                        IconButton::new(("tone-up", index), Icon::Plus, format!("Raise {name}"))
                            .bordered()
                            .small()
                            .when(locked || value >= TONE_LIMIT_DB, IconButton::disabled)
                            .on_click(step(Step::Up)),
                    ),
            )
            .child(slider)
            .child(
                div()
                    .debug_selector(move || format!("tone-down-{index}"))
                    .flex_none()
                    .child(
                        IconButton::new(("tone-down", index), Icon::Minus, format!("Lower {name}"))
                            .bordered()
                            .small()
                            .when(locked || value <= -TONE_LIMIT_DB, IconButton::disabled)
                            .on_click(step(Step::Down)),
                    ),
            )
            .child(
                line(TextRole::Control)
                    .debug_selector(move || format!("tone-name-{index}"))
                    .text_color(t.text)
                    .child(name),
            )
            .child(line(TextRole::MonoAxis).child(freq_label(slot.freq())))
    }
}

/// How the starting points are drawn.
#[derive(Debug, Clone, Copy)]
enum Shape {
    /// A chip in the row under the sliders.
    Chip,
    /// A row of the panel, with a few words about it.
    Row,
}
