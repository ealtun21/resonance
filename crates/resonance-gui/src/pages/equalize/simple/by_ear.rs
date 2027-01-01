//! "Tune by ear": eight named tone sliders under the curve they shape.

use gpui::{ClickEvent, Context, IntoElement, Window, div, prelude::*};

use super::{Simple, Sound, curve, curve_x};
use crate::icons::Icon;
use crate::kit::{Card, IconButton, MiniPlot, Pill, PlotFill, Series, VSlider, ValueRange};
use crate::model::format;
use crate::model::tone::{self, EditPhase, StartingPoint, Step, TONE_LIMIT_DB, ToneSlot};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

const TONE: ValueRange = ValueRange::new(-TONE_LIMIT_DB, TONE_LIMIT_DB, 1.0);
/// Values closer than this read the same in a label.
const SAME_DB: f64 = 0.05;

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
    pub(super) fn by_ear(
        &self,
        sound: Sound,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        // A low window has no room for the curve: the names under the sliders come first.
        let low = window.viewport_size().height < t.size.dialog_tall_h;
        let tone = self.app.read(cx).tone();
        let locked = sound != Sound::Ready;
        let columns = ToneSlot::ALL
            .into_iter()
            .enumerate()
            .map(|(index, slot)| Self::column(index, slot, tone.get(slot), sound, cx));
        let current = StartingPoint::matching(&tone);
        let points = StartingPoint::ALL
            .into_iter()
            .enumerate()
            .map(|(index, point)| {
                let on = current == Some(point);
                let pill = Pill::new(("start", index), point.label(), on)
                    .size(ControlSize::H26)
                    .when(locked, Pill::disabled)
                    .on_change(cx.listener(move |this, _: &bool, _, cx| {
                        this.app
                            .update(cx, |session| session.use_starting_point(point));
                    }));
                div()
                    .when(on, |mark| mark.debug_selector(|| "start-selected".into()))
                    .child(
                        div()
                            .debug_selector(move || format!("start-{index}"))
                            .child(pill),
                    )
            });
        let (plot, layered) = self.tone_curve(sound, cx);
        let plot = (!low).then_some(plot);
        let caption = if layered && !low {
            "changes apply live · dashed: your EQ without these sliders"
        } else {
            "changes apply live"
        };
        Card::new()
            .flush()
            .flex_1()
            .children(plot)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .gap(t.space.s4)
                    .px(t.space.s14)
                    // Low, the page fits the smallest window without scrolling.
                    .pt(if low { t.space.s12 } else { t.space.s18 })
                    .pb(t.space.s14)
                    .children(columns),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap(t.space.s8)
                    .px(t.space.card_x)
                    .pb(t.space.card_y)
                    .child(
                        div()
                            .text_spec(t.role(TextRole::Caption))
                            .child("Start from"),
                    )
                    .children(points)
                    .child(div().flex_1())
                    .child(div().text_spec(t.role(TextRole::Caption)).child(caption)),
            )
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
        let plot = plot
            .series(whole)
            .h(t.size.simple_tone_plot)
            .border_0()
            .border_b(t.size.border)
            .rounded_none()
            .rounded_t(t.radius.card - t.size.border);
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
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_center()
            .gap(t.space.s7)
            .child(
                div()
                    .text_spec(t.role(TextRole::MonoMeter))
                    .text_color(t.sign_color(value))
                    .child(tone_label(value)),
            )
            .child(
                div()
                    .debug_selector(move || format!("tone-up-{index}"))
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
                    .child(
                        IconButton::new(("tone-down", index), Icon::Minus, format!("Lower {name}"))
                            .bordered()
                            .small()
                            .when(locked || value <= -TONE_LIMIT_DB, IconButton::disabled)
                            .on_click(step(Step::Down)),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("tone-name-{index}"))
                    .text_spec(t.role(TextRole::Control))
                    .text_color(t.neutral.s200)
                    .child(name),
            )
            .child(
                div()
                    .text_spec(t.role(TextRole::MonoAxis))
                    .child(freq_label(slot.freq())),
            )
    }
}
