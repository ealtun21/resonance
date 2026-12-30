//! The Effects page: one card per effect, and in Advanced mode output dither and the
//! impulse response.

mod measure;

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Window, div, prelude::*, relative,
};
use resonance_ipc::{AbSlot, ConvolutionState, DaemonState, EffectsState, FxEffectId};

use self::measure::{Picture, Plot, Width};
use super::card_columns;
use crate::app::AppHandle;
use crate::dialogs;
use crate::icons::{Icon, icon};
use crate::kit::{
    Accordion, Align, Button, Card, Fill, Kicker, MiniPlot, Pill, PlotFill, Popover, ScrollArea,
    Series, Slider, SliderStyle, Toggle, ValueRange,
};
use crate::model::actions::Switch;
use crate::model::browser::Purpose;
use crate::model::event::Changes;
use crate::model::format;
use crate::model::labels::AdvancedFeature;
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

const AMOUNT_STEP: f64 = 0.01;

const DITHER: [(&str, Option<u32>); 4] = [
    ("Off", None),
    ("16", Some(16)),
    ("20", Some(20)),
    ("24", Some(24)),
];

/// The card whose detail is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    Effect(FxEffectId),
    Convolution,
}

/// The last measured picture and what it was measured for. Meters redraw the window 30
/// times a second, and measuring is too slow for that.
struct Measured {
    effect: FxEffectId,
    amount: f64,
    picture: Picture,
}

const fn slug(effect: FxEffectId) -> &'static str {
    match effect {
        FxEffectId::Fidelity => "fidelity",
        FxEffectId::Ambience => "ambience",
        FxEffectId::Surround => "surround",
        FxEffectId::DynamicBoost => "dynamic-boost",
        FxEffectId::Bass => "bass",
        FxEffectId::Crossfeed => "crossfeed",
    }
}

const fn glyph(effect: FxEffectId) -> Icon {
    match effect {
        FxEffectId::Fidelity => Icon::Diamond,
        FxEffectId::Ambience => Icon::CubeTransparent,
        FxEffectId::Surround => Icon::ArrowsOut,
        FxEffectId::DynamicBoost => Icon::Lightning,
        FxEffectId::Bass => Icon::SpeakerLow,
        FxEffectId::Crossfeed => Icon::Headphones,
    }
}

const fn description(effect: FxEffectId) -> &'static str {
    match effect {
        FxEffectId::Fidelity => {
            "Restores the sparkle lost to lossy compression by adding harmonics above the mix."
        }
        FxEffectId::Ambience => "Adds a small room around the sound, with subtle early echoes.",
        FxEffectId::Surround => "Stereo field width, from mono to super-wide.",
        FxEffectId::DynamicBoost => "Lifts quiet passages without crushing the peaks.",
        FxEffectId::Bass => "Lifts or cuts the low end around 90 Hz.",
        FxEffectId::Crossfeed => {
            "Feeds a touch of each channel to the other ear, for headphones that sound more \
             like speakers."
        }
    }
}

pub(crate) struct Effects {
    app: AppHandle,
    focus: FocusHandle,
    open: Option<Detail>,
    measured: Option<Measured>,
}

impl Effects {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE | Changes::PREFS | Changes::CONNECTION, cx);
        Self {
            app,
            focus: cx.focus_handle(),
            open: None,
            measured: None,
        }
    }

    fn set_open(&mut self, detail: Detail, open: Switch, cx: &mut Context<Self>) {
        self.open = open.is_on().then_some(detail);
        cx.notify();
    }

    fn picture(&mut self, effect: FxEffectId, amount: f64) -> Picture {
        let fresh = self
            .measured
            .take()
            .filter(|last| last.effect == effect && last.amount.to_bits() == amount.to_bits())
            .unwrap_or_else(|| Measured {
                effect,
                amount,
                picture: measure::picture(effect, amount),
            });
        self.measured.insert(fresh).picture.clone()
    }

    fn header(&self, state: &DaemonState, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let app = self.app.clone();
        let reset = Button::new("reset-effects", "Reset all")
            .icon(Icon::ArrowCounterClockwise)
            .pill()
            .tooltip("Turn every effect off and back to 0%")
            .when(state.effects == EffectsState::default(), Button::disabled)
            .on_click(move |_, _, cx| app.update(cx, |session| session.model.reset_effects()));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s12)
            .child(Kicker::new("Effects"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_spec(t.role(TextRole::Help))
                    .child(
                        "FxSound-matched processing: imported .fac presets translate faithfully",
                    ),
            )
            .child(self.compare(cx))
            .child(div().debug_selector(|| "reset-effects".into()).child(reset))
    }

    /// The A / B button and the card with the two slots.
    fn compare(&self, cx: &App) -> impl IntoElement + use<> {
        let label = match self.app.model(cx).active_slot() {
            Some(slot) => format!("A / B compare · {}", letter(slot)),
            None => "A / B compare".to_owned(),
        };
        let app = self.app.clone();
        Popover::new(
            "compare",
            div().debug_selector(|| "compare".into()).child(
                Button::new("compare-button", label)
                    .icon(Icon::ArrowsLeftRight)
                    .pill(),
            ),
        )
        .align(Align::End)
        .content(move |_, cx| {
            let t = cx.theme();
            div()
                .flex()
                .flex_col()
                .gap(t.space.s10)
                .w(t.size.toast_w)
                .p(t.space.s14)
                .child(slot_row(&app, AbSlot::A, cx))
                .child(slot_row(&app, AbSlot::B, cx))
                .child(div().text_spec(t.role(TextRole::Help)).child(
                    "Store the whole sound (EQ, preamp and effects) twice, then switch \
                     between the two. Undo goes back to what played before.",
                ))
        })
    }

    fn effect_card(
        &mut self,
        effect: FxEffectId,
        state: &DaemonState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (amount, on) = state.effects.get(effect);
        let detail = Detail::Effect(effect);
        let open = self.open == Some(detail);
        let body = open.then(|| {
            if effect == FxEffectId::Surround && state.channels != 2 {
                let text = format!(
                    "Works on stereo only. This output has {} channels, so it does nothing here.",
                    state.channels
                );
                return div()
                    .text_spec(cx.theme().role(TextRole::Help))
                    .child(text)
                    .into_any_element();
            }
            let power = Switch::from(on);
            match self.picture(effect, amount) {
                Picture::Plot(plot) => plot_detail(plot, effect, power, cx).into_any_element(),
                Picture::Width(width) => width_detail(&width, power, cx).into_any_element(),
            }
        });
        let name = slug(effect);
        let app = self.app.clone();
        let toggle = Toggle::new("on", effect.label(), on).on_change(move |on, _, cx| {
            let switch = Switch::from(*on);
            app.update(cx, |s| s.model.set_effect_enabled(effect, switch));
        });
        let slider = Slider::new(
            "amount",
            amount,
            ValueRange::new(effect.min(), 1.0, AMOUNT_STEP),
        )
        .kind(SliderStyle::Large)
        .fill(if effect.is_bipolar() {
            Fill::FromZero
        } else {
            Fill::FromMin
        })
        .default_value(0.0)
        .label(effect.label())
        .when(!on, Slider::muted)
        .on_begin({
            let app = self.app.clone();
            move |_, _, cx| app.update(cx, |s| s.model.begin_gesture())
        })
        .on_change({
            let app = self.app.clone();
            move |amount, _, cx| {
                app.update(cx, |s| s.model.set_effect_intensity(effect, *amount));
            }
        })
        .on_end({
            let app = self.app.clone();
            move |_, _, cx| app.update(cx, |s| s.model.end_gesture())
        });
        let t = cx.theme();
        let percent = div()
            .text_spec(t.role(TextRole::MonoControl))
            .text_color(if on { t.neutral.s400 } else { t.text_muted })
            .child(amount_text(effect, amount));
        let accordion = Accordion::new("detail", format!("{} details", effect.label()), open)
            .head(help(description(effect), cx).flex_1().min_w_0())
            .on_toggle(cx.listener(move |this, open, _, cx| {
                this.set_open(detail, Switch::from(*open), cx);
            }))
            .children(body.map(|body| under_line(body, cx)));
        div()
            .id(name)
            .debug_selector(move || format!("fx-{name}"))
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                Card::new()
                    .flex_1()
                    .body_gap(t.space.s10)
                    .child(
                        card_head(glyph(effect), effect.label(), Switch::from(on), cx)
                            .child(percent)
                            .child(
                                div()
                                    .debug_selector(move || format!("fx-{name}-on"))
                                    .child(toggle),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("fx-{name}-amount"))
                            .child(slider),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("fx-{name}-detail"))
                            .child(accordion),
                    ),
            )
            .into_any_element()
    }

    fn dither_card(&self, state: &DaemonState, cx: &App) -> AnyElement {
        let t = cx.theme();
        let pills = DITHER.map(|(label, bits)| {
            let app = self.app.clone();
            div()
                .debug_selector(move || format!("dither-{label}"))
                .child(
                    Pill::new(label, label, state.dither_bits == bits)
                        .size(ControlSize::H26)
                        .tooltip("Output dither depth")
                        .on_change(move |_, _, cx| app.update(cx, |s| s.model.set_dither(bits))),
                )
        });
        Card::new()
            .min_w_0()
            .body_gap(t.space.s10)
            .child(card_head(
                Icon::DotsNine,
                "Output dither",
                Switch::from(state.dither_bits.is_some()),
                cx,
            ))
            .child(div().flex().flex_wrap().gap(t.space.s6).children(pills))
            .child(help(
                "TPDF dither at the output stage: pick your DAC's bit depth.",
                cx,
            ))
            .into_any_element()
    }

    fn convolution_card(&self, state: &DaemonState, cx: &mut Context<Self>) -> AnyElement {
        let card = Card::new().min_w_0().body_gap(cx.theme().space.s10);
        let title = "Convolution";
        let Some(ir) = &state.convolution else {
            return card
                .child(card_head(Icon::WaveSine, title, Switch::Off, cx))
                .child(help(
                    "Convolve the output with a WAV impulse response (room correction, HRTF).",
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .debug_selector(|| "ir-load".into())
                        .child(self.picker("Load IR…").primary()),
                )
                .into_any_element();
        };
        let t = cx.theme();
        let open = self.open == Some(Detail::Convolution);
        let toggle = {
            let app = self.app.clone();
            Toggle::new("ir-on", title, ir.enabled).on_change(move |on, _, cx| {
                let switch = Switch::from(*on);
                app.update(cx, |s| s.model.set_convolution_enabled(switch));
            })
        };
        let remove = {
            let app = self.app.clone();
            Button::new("ir-remove", "Remove")
                .size(ControlSize::H26)
                .on_click(move |_, _, cx| app.update(cx, |s| s.model.clear_convolution()))
        };
        let file = div()
            .id("ir-name")
            .truncate()
            .text_spec(t.role(TextRole::Control))
            .text_color(if ir.enabled {
                t.neutral.s200
            } else {
                t.text_muted
            })
            .child(ir.name.clone());
        let facts = open.then(|| {
            let facts = ir_facts(ir, state.sample_rate)
                .into_iter()
                .map(|line| help(line, cx).min_w_0().truncate());
            div().flex().flex_col().gap(t.space.s4).children(facts)
        });
        card.child(
            card_head(Icon::WaveSine, title, Switch::from(ir.enabled), cx)
                .child(div().debug_selector(|| "ir-on".into()).child(toggle)),
        )
        .child(crate::kit::with_tooltip(
            file,
            Some(ir.path.clone().into()),
            cx,
        ))
        .child(
            div().debug_selector(|| "ir-detail".into()).child(
                Accordion::new("ir-detail", "Impulse response details", open)
                    .head(
                        help(ir_summary(ir, state.sample_rate), cx)
                            .flex_1()
                            .min_w_0(),
                    )
                    .on_toggle(cx.listener(|this, open, _, cx| {
                        this.set_open(Detail::Convolution, Switch::from(*open), cx);
                    }))
                    .children(facts.map(|facts| under_line(facts, cx))),
            ),
        )
        .child(
            div()
                .flex()
                .gap(t.space.s8)
                .child(self.picker("Replace…"))
                .child(div().debug_selector(|| "ir-remove".into()).child(remove)),
        )
        .into_any_element()
    }

    fn picker(&self, label: &'static str) -> Button {
        let app = self.app.clone();
        Button::new("ir-pick", label)
            .size(ControlSize::H26)
            .on_click(move |_, window, cx| {
                dialogs::file_browser::open(&app, Purpose::LoadIr, window, cx);
            })
    }
}

const fn letter(slot: AbSlot) -> &'static str {
    match slot {
        AbSlot::A => "A",
        AbSlot::B => "B",
    }
}

/// One slot: its letter, what is in it, and the two things to do with it.
fn slot_row(app: &AppHandle, slot: AbSlot, cx: &App) -> impl IntoElement + use<> {
    let t = cx.theme();
    let model = app.model(cx);
    let filled = model.has_slot(slot);
    let (status, color) = if model.active_slot() == Some(slot) {
        ("playing now", t.accent)
    } else if filled {
        ("stored", t.neutral.s300)
    } else {
        ("empty", t.text_muted)
    };
    let store = {
        let app = app.clone();
        Button::new("store", "Store")
            .size(ControlSize::H26)
            .tooltip(format!("Put the current sound in {}", letter(slot)))
            .on_click(move |_, window, cx| {
                let action = app.update(cx, |session| session.model.store_slot(slot));
                dialogs::confirm::resolve(&app, action, window, cx);
            })
    };
    let recall = {
        let app = app.clone();
        Button::new("recall", "Recall")
            .size(ControlSize::H26)
            .primary()
            .when(!filled, Button::disabled)
            .on_click(move |_, window, cx| {
                let action = app.update(cx, |session| session.model.recall_slot(slot));
                dialogs::confirm::resolve(&app, action, window, cx);
            })
    };
    div()
        .id(letter(slot))
        .flex()
        .items_center()
        .gap(t.space.s8)
        .child(
            div()
                .w(t.size.icon_nav)
                .text_spec(t.role(TextRole::AbLetter))
                .child(letter(slot)),
        )
        .child(
            div()
                .flex_1()
                .text_spec(t.role(TextRole::Control))
                .text_color(color)
                .child(status),
        )
        .child(
            div()
                .debug_selector(move || format!("store-{}", letter(slot)))
                .child(store),
        )
        .child(
            div()
                .debug_selector(move || format!("recall-{}", letter(slot)))
                .child(recall),
        )
}

/// Icon and name at the left; what is added goes to the right.
fn card_head(glyph: Icon, name: &'static str, power: Switch, cx: &App) -> Div {
    let t = cx.theme();
    let (glyph_color, name_color) = match power {
        Switch::On => (t.accent, t.text),
        Switch::Off => (t.neutral.s600, t.text_muted),
    };
    div()
        .flex()
        .items_center()
        .gap(t.space.s10)
        .child(icon(glyph).size(t.size.icon_lg).color(glyph_color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_spec(t.role(TextRole::CardTitle))
                .text_color(name_color)
                .child(name),
        )
}

fn help(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_spec(cx.theme().role(TextRole::Help))
        .child(text.into())
}

/// The open part of a card, set off by a line.
fn under_line(body: impl IntoElement, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .mt(t.space.s6)
        .pt(t.space.s10)
        .border_t(t.size.border)
        .border_color(t.border)
        .child(body)
}

fn plot_detail(plot: Plot, effect: FxEffectId, power: Switch, cx: &App) -> Div {
    let t = cx.theme();
    let line = match power {
        Switch::On => t.accent,
        Switch::Off => t.neutral.s500,
    };
    let fill = if effect.is_bipolar() {
        PlotFill::ToZero
    } else {
        PlotFill::ToBottom
    };
    let (bottom, top) = plot.range_db;
    let picture = MiniPlot::new("picture")
        .h(t.size.mini_curve)
        .range_db(bottom, top)
        .guides(plot.marks.iter().map(|(x, _)| *x))
        .label(plot.caption.clone())
        .when(!plot.reference.is_empty(), |picture| {
            picture.series(Series::new(plot.reference).color(t.neutral.s600).dashed())
        })
        .series(
            Series::new(plot.curve)
                .color(line)
                .width(t.size.curve_thin)
                .fill(fill, Tint::CurveFill.of(line)),
        );
    let marks = plot.marks.iter().map(|(x, text)| {
        // A zero-width box centres the word on x.
        div()
            .absolute()
            .left(relative(*x))
            .w_0()
            .flex()
            .justify_center()
            .child(div().whitespace_nowrap().child(*text))
    });
    div()
        .flex()
        .flex_col()
        .gap(t.space.s6)
        .child(picture)
        .child(
            div()
                .relative()
                .h(t.space.s14)
                .text_spec(t.role(TextRole::MonoAxis))
                .children(marks),
        )
        .child(help(caption(plot.caption, power), cx))
}

fn width_detail(width: &Width, power: Switch, cx: &App) -> Div {
    let t = cx.theme();
    let bar = match power {
        Switch::On => t.accent,
        Switch::Off => t.neutral.s500,
    };
    let share = width.share.clamp(0.02, 1.0);
    let words = if width.ratio <= 0.0 {
        "mono".to_owned()
    } else {
        format!("{:.0}% wide", width.ratio * 100.0)
    };
    div()
        .flex()
        .flex_col()
        .gap(t.space.s6)
        .child(
            div()
                .relative()
                .h(t.size.vtrack_w)
                .rounded(t.radius.small)
                .bg(t.border)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative((1.0 - share) / 2.0))
                        .w(relative(share))
                        .rounded(t.radius.small)
                        .bg(bar),
                ),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .text_spec(t.role(TextRole::MonoAxis))
                .child("L")
                .child(words)
                .child("R"),
        )
        .child(help(caption(width.caption.clone(), power), cx))
}

fn caption(measured: String, power: Switch) -> String {
    match power {
        Switch::On => measured,
        Switch::Off => format!("{measured} Off now."),
    }
}

/// `2 ch · 65 536 taps · +5.3 ms latency`
fn ir_summary(ir: &ConvolutionState, rate: f64) -> String {
    let size = format!(
        "{} ch · {} taps",
        ir.ir_channels,
        format::grouped(ir.taps as u64)
    );
    if ir.enabled {
        let delay = format::latency_ms(format::frames_to_ms(ir.latency_frames, rate));
        format!("{size} · {delay} latency")
    } else {
        format!("{size} · bypassed")
    }
}

fn ir_facts(ir: &ConvolutionState, rate: f64) -> Vec<String> {
    let mut facts = vec![format!(
        "Length {:.1} ms",
        format::frames_to_ms(ir.taps, rate)
    )];
    facts.push(if (ir.ir_sample_rate - rate).abs() > 1.0 {
        format!(
            "Recorded at {}, converted to {}",
            format::rate_long(ir.ir_sample_rate),
            format::rate_long(rate)
        )
    } else {
        format!("Recorded at {}", format::rate_long(ir.ir_sample_rate))
    });
    let file = std::path::Path::new(&ir.path).file_name();
    facts.extend(file.map(|file| format!("File {}", file.to_string_lossy())));
    facts
}

impl Focusable for Effects {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Effects {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .track_focus(&self.focus)
            .key_context("Effects")
            .debug_selector(|| "page-effects".into())
            .size_full();
        let Some(state) = self.app.model(cx).state().cloned() else {
            return page;
        };
        let columns = card_columns(window, cx);
        let mut cards: Vec<AnyElement> = FxEffectId::ALL
            .into_iter()
            .map(|effect| self.effect_card(effect, &state, cx))
            .collect();
        if self.app.model(cx).shows(AdvancedFeature::Dither) {
            cards.push(self.dither_card(&state, cx));
        }
        if self.app.model(cx).shows(AdvancedFeature::Convolution) {
            cards.push(self.convolution_card(&state, cx));
        }
        let t = cx.theme();
        page.child(
            ScrollArea::new("effects").size_full().child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.space.card_gap)
                    .p(t.space.page)
                    .child(self.header(&state, cx))
                    .child(
                        div()
                            .grid()
                            .grid_cols(columns)
                            .gap(t.space.card_gap)
                            .children(cards),
                    ),
            ),
        )
    }
}

/// Only a two-way effect carries a sign.
fn amount_text(effect: FxEffectId, amount: f64) -> String {
    if effect.is_bipolar() {
        format::percent(amount)
    } else {
        format::volume(amount)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
    use resonance_ipc::DaemonState;

    use super::*;
    use crate::model::prefs::UiMode;
    use crate::model::session::Session;
    use crate::testing::{self, click, press, shown};

    fn open(
        cx: &mut TestAppContext,
        mode: UiMode,
    ) -> (AppHandle, Entity<Effects>, &mut VisualTestContext) {
        let mut session = Session::sample();
        session.model.update_prefs(|prefs| {
            prefs.ui_mode = mode;
            prefs.show_dither = true;
            prefs.show_ir = true;
        });
        let (app, page, cx) = testing::open(cx, session, Effects::new);
        cx.simulate_resize(size(px(1400.0), px(1400.0)));
        cx.run_until_parked();
        (app, page, cx)
    }

    fn state(app: &AppHandle, cx: &mut VisualTestContext) -> DaemonState {
        cx.update(|_, cx| app.model(cx).state().cloned().expect("connected"))
    }

    #[gpui::test]
    fn a_card_switches_and_sets_its_effect(cx: &mut TestAppContext) {
        let (app, _, cx) = open(cx, UiMode::Simple);
        click(cx, "fx-surround-on");
        assert!(state(&app, cx).effects.surround_enabled);
        let before = state(&app, cx).effects.bass_intensity;
        click(cx, "fx-bass-amount");
        let clicked = state(&app, cx).effects.bass_intensity;
        press(cx, "right");
        let stepped = state(&app, cx).effects.bass_intensity;
        assert!(
            (stepped - clicked - 0.01).abs() < 1e-4,
            "{clicked} to {stepped}"
        );
        // The click and the key step come within the merge window: one undo step.
        cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
        assert!((state(&app, cx).effects.bass_intensity - before).abs() < 1e-6);
    }

    #[gpui::test]
    fn one_detail_is_open_at_a_time(cx: &mut TestAppContext) {
        let (_, page, cx) = open(cx, UiMode::Simple);
        let open = |cx: &mut VisualTestContext| page.read_with(cx, |page, _| page.open);
        click(cx, "fx-fidelity-detail");
        let first = open(cx);
        assert!(first.is_some());
        click(cx, "fx-ambience-detail");
        assert!(open(cx).is_some() && open(cx) != first);
    }

    #[gpui::test]
    fn reset_all_turns_every_effect_off(cx: &mut TestAppContext) {
        let (app, _, cx) = open(cx, UiMode::Simple);
        click(cx, "reset-effects");
        let fx = state(&app, cx).effects;
        assert!(!fx.fidelity_enabled && !fx.bass_enabled && !fx.crossfeed_enabled);
        assert!(fx.fidelity_intensity.abs() < 1e-6 && fx.bass_intensity.abs() < 1e-6);
    }

    #[gpui::test]
    fn dither_and_convolution_need_advanced_mode_and_their_setting(cx: &mut TestAppContext) {
        let (app, _, cx) = open(cx, UiMode::Simple);
        assert!(shown(cx, "fx-crossfeed") && !shown(cx, "dither-16") && !shown(cx, "ir-load"));
        let set = |cx: &mut VisualTestContext, dither: bool| {
            cx.update(|_, cx| {
                app.update(cx, |session| {
                    session.model.update_prefs(|prefs| {
                        prefs.ui_mode = UiMode::Advanced;
                        prefs.show_dither = dither;
                    });
                });
            });
            cx.run_until_parked();
        };
        set(cx, true);
        assert!(shown(cx, "ir-load"));
        click(cx, "dither-20");
        assert_eq!(state(&app, cx).dither_bits, Some(20));
        click(cx, "dither-Off");
        assert_eq!(state(&app, cx).dither_bits, None);
        set(cx, false);
        assert!(!shown(cx, "dither-16") && shown(cx, "ir-load"));
    }

    #[test]
    fn only_two_way_effects_show_a_sign() {
        use resonance_ipc::FxEffectId;

        assert_eq!(super::amount_text(FxEffectId::Fidelity, 0.0), "0%");
        assert_eq!(super::amount_text(FxEffectId::Bass, 0.5), "+50%");
        assert_eq!(
            super::amount_text(FxEffectId::Surround, -0.5),
            "\u{2212}50%"
        );
    }
}
