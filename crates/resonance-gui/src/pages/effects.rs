//! The Effects page: a rack of one row per effect, with output dither and the impulse
//! response in Advanced mode, and beside it what the current effect does and the levels.

mod measure;

use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, IntoElement, Pixels, Render,
    SharedString, Window, div, prelude::*, px, relative,
};
use resonance_ipc::{ConvolutionState, DaemonState, EffectsState, FxEffectId};

use self::measure::{Picture, Plot, Width};
use super::levels::{Levels, slot_controls};
use super::{Columns, WidthClass, WindowClass, page_frame, section};
use crate::app::AppHandle;
use crate::dialogs;
use crate::icons::Icon;
use crate::kit::{
    self, Align, Button, Fill, IconButton, MiniPlot, PlotFill, Popover, ScrollArea, SectionHead,
    Segmented, Series, Slider, SliderRow, SliderStyle, Toggle, ValueRange,
};
use crate::model::SlotContent;
use crate::model::actions::Switch;
use crate::model::browser::Purpose;
use crate::model::event::Changes;
use crate::model::format;
use crate::model::labels::AdvancedFeature;
use crate::model::library::{other_slot, slot_name};
use crate::model::prefs::UiMode;
use crate::model::session::Session;
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

const AMOUNT_STEP: f64 = 0.01;

const DITHER: [(&str, Option<u32>); 4] = [
    ("Off", None),
    ("16", Some(16)),
    ("20", Some(20)),
    ("24", Some(24)),
];

/// A plot beside the rack takes the spare height of its column between these two; under
/// a row it has the lower one.
const PLOT_H: (Pixels, Pixels) = (px(140.0), px(320.0));

/// The row whose picture is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    Effect(FxEffectId),
    Convolution,
}

impl Detail {
    /// What the button at the row's end shows, for its tooltip.
    fn subject(self) -> String {
        match self {
            Self::Effect(effect) => format!("what {} does", effect.label()),
            Self::Convolution => "the impulse response".to_owned(),
        }
    }
}

/// How the page is laid out, and with it where the picture of a row goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// One column: a picture opens under its row, one at a time.
    Rack(Option<Detail>),
    /// Two columns: the picture of the current row stands in the right one.
    Beside(Detail),
}

impl View {
    const fn shown(self) -> Option<Detail> {
        match self {
            Self::Rack(open) => open,
            Self::Beside(current) => Some(current),
        }
    }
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
    /// The row that was opened last; `None` until one is.
    open: Option<Detail>,
    measured: Option<Measured>,
    /// The levels and the two slots, beside the rack.
    levels: Entity<Levels>,
}

impl Effects {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE | Changes::PREFS | Changes::CONNECTION, cx);
        Self {
            // No key of this page needs the focus back after a click on the slots.
            levels: cx.new(|cx| Levels::new(app.clone(), None, cx)),
            app,
            focus: cx.focus_handle(),
            open: None,
            measured: None,
        }
    }

    /// The layout of this window and the row it shows the picture of. Beside the rack
    /// there is always one: the row opened last, or the first.
    fn view(&self, state: &DaemonState, window: &Window, cx: &App) -> View {
        let open = self.open.filter(|detail| match detail {
            Detail::Effect(_) => true,
            Detail::Convolution => {
                state.convolution.is_some()
                    && self.app.model(cx).shows(AdvancedFeature::Convolution)
            }
        });
        match WindowClass::of(window, cx).width {
            WidthClass::Compact => View::Rack(open),
            WidthClass::Regular | WidthClass::Wide => {
                View::Beside(open.unwrap_or(Detail::Effect(FxEffectId::Fidelity)))
            }
        }
    }

    /// The button at a row's end: beside the rack it shows that row's picture, in one
    /// column it opens the picture and closes it again.
    fn pick(&mut self, detail: Detail, view: View, cx: &mut Context<Self>) {
        self.open = match view {
            View::Beside(_) => Some(detail),
            View::Rack(open) => (open != Some(detail)).then_some(detail),
        };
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

    fn head(&self, state: &DaemonState, view: View, cx: &App) -> SectionHead {
        let t = cx.theme();
        let app = self.app.clone();
        let reset = Button::new("reset-effects", "Reset all")
            .icon(Icon::ArrowCounterClockwise)
            .tooltip("Turn every effect off and back to 0%")
            .when(state.effects == EffectsState::default(), Button::disabled)
            .on_click(move |_, _, cx| app.update(cx, Session::reset_effects));
        // Beside the rack the two slots stand open, under the levels.
        let compare = matches!(view, View::Rack(_)).then(|| self.compare(cx));
        SectionHead::new("Effects").action(
            div()
                .flex()
                .items_center()
                .gap(t.space.s8)
                .children(compare)
                .child(div().debug_selector(|| "reset-effects".into()).child(reset)),
        )
    }

    /// The A/B button and the card with the two slots.
    fn compare(&self, cx: &App) -> impl IntoElement + use<> {
        let playing = slot_name(self.app.model(cx).playing_slot());
        let app = self.app.clone();
        Popover::new(
            "compare",
            div().debug_selector(|| "compare".into()).child(
                Button::new("compare-button", format!("A/B compare · {playing}"))
                    .icon(Icon::ArrowsLeftRight),
            ),
        )
        .align(Align::End)
        .content(move |_, cx| {
            let t = cx.theme();
            let slots = slot_controls(&app, None, cx);
            // The words of the Presets page, which has the key.
            let spare = other_slot(app.model(cx).edited_slot());
            let hint = match app.model(cx).slot_content(spare) {
                SlotContent::Empty => slots.hint,
                SlotContent::Stored | SlotContent::Unknown => format!(
                    "{} · hold Space on Presets to hear {}",
                    slots.hint,
                    slot_name(spare)
                ),
            };
            div()
                .debug_selector(|| "slots".into())
                .flex()
                .flex_col()
                .gap(t.space.s10)
                .w(t.size.toast_w)
                .p(t.space.s16)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(slots.switch)
                        .child(
                            div()
                                .debug_selector(|| "store-slot".into())
                                .child(slots.store),
                        ),
                )
                .child(div().text_spec(t.role(TextRole::Caption)).child(hint))
                .child(div().text_spec(t.role(TextRole::Help)).child(
                    "A slot holds the whole sound: EQ, preamp and effects. Undo goes back to \
                     what played before a switch.",
                ))
        })
    }

    /// The button at the end of a row that has a picture.
    fn detail_button(detail: Detail, view: View, cx: &mut Context<Self>) -> IconButton {
        let shown = view.shown() == Some(detail);
        let (glyph, verb) = match (view, shown) {
            (View::Beside(_), _) => (Icon::CaretRight, "Show"),
            (View::Rack(_), false) => (Icon::CaretDown, "Show"),
            (View::Rack(_), true) => (Icon::CaretUp, "Hide"),
        };
        IconButton::new("detail", glyph, format!("{verb} {}", detail.subject()))
            .when(
                shown && matches!(view, View::Beside(_)),
                IconButton::selected,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.pick(detail, view, cx)))
    }

    /// What the picture of a row is made of, from the top.
    fn parts(
        &mut self,
        detail: Detail,
        state: &DaemonState,
        view: View,
        cx: &App,
    ) -> Vec<AnyElement> {
        let effect = match detail {
            Detail::Effect(effect) => effect,
            Detail::Convolution => {
                return state
                    .convolution
                    .iter()
                    .flat_map(|ir| ir_facts(ir, state.sample_rate))
                    .map(|line| help(line, cx).min_w_0().truncate().into_any_element())
                    .collect();
            }
        };
        if effect == FxEffectId::Surround && state.channels != 2 {
            let text = format!(
                "Works on stereo only. This output has {} channels, so it does nothing here.",
                state.channels
            );
            return vec![help(text, cx).into_any_element()];
        }
        let (amount, on) = state.effects.get(effect);
        let power = Switch::from(on);
        match self.picture(effect, amount) {
            Picture::Plot(plot) => plot_detail(plot, effect, power, view, cx).into(),
            Picture::Width(width) => width_detail(&width, power, cx).into(),
        }
    }

    /// A row of the rack and its picture: marked as the current row beside the rack,
    /// opened under the row in one column.
    fn rack_row(
        &mut self,
        selector: String,
        row: SliderRow,
        detail: Detail,
        state: &DaemonState,
        view: View,
        cx: &App,
    ) -> AnyElement {
        let t = cx.theme();
        let wrap = div().debug_selector(move || selector);
        if view.shown() != Some(detail) {
            return wrap.child(row).into_any_element();
        }
        match view {
            View::Beside(_) => wrap.child(row.current()),
            View::Rack(_) => wrap
                // The line goes under the picture, which belongs to the row.
                .border_b(t.size.border)
                .border_color(t.border)
                .child(row.last())
                .child(under_row(self.parts(detail, state, view, cx), cx)),
        }
        .into_any_element()
    }

    fn effect_row(
        &mut self,
        effect: FxEffectId,
        state: &DaemonState,
        view: View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (amount, on) = state.effects.get(effect);
        let detail = Detail::Effect(effect);
        let name = slug(effect);
        let app = self.app.clone();
        let toggle = Toggle::new("on", effect.label(), on).on_change(move |on, _, cx| {
            let switch = Switch::from(*on);
            app.update(cx, |s| s.set_effect_enabled(effect, switch));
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
        .on_begin(cx.listener(move |this, _: &f64, _, cx| {
            this.app.update(cx, |s| s.model.begin_gesture());
            // Beside the rack a touched slider shows what it does. Under a row nothing
            // opens by itself: the rows below would move away from the pointer.
            if matches!(view, View::Beside(_)) && this.open != Some(detail) {
                this.open = Some(detail);
                cx.notify();
            }
        }))
        .on_change({
            let app = self.app.clone();
            move |amount, _, cx| {
                app.update(cx, |s| s.set_effect_intensity(effect, *amount));
            }
        })
        .on_end({
            let app = self.app.clone();
            move |_, _, cx| app.update(cx, Session::end_effect_gesture)
        });
        let row = SliderRow::new(name, effect.label())
            .short_name()
            .leading(
                div()
                    .debug_selector(move || format!("fx-{name}-on"))
                    .child(toggle),
            )
            .icon(glyph(effect))
            .slider(
                div()
                    .debug_selector(move || format!("fx-{name}-amount"))
                    .child(slider),
            )
            .value(format::effect_amount(effect, amount))
            .trailing(
                div()
                    .debug_selector(move || format!("fx-{name}-detail"))
                    .child(Self::detail_button(detail, view, cx)),
            )
            .note(description(effect))
            .when(!on, SliderRow::muted);
        self.rack_row(format!("fx-{name}"), row, detail, state, view, cx)
    }

    fn dither_row(&self, state: &DaemonState, cx: &App) -> AnyElement {
        let t = cx.theme();
        let app = self.app.clone();
        // A depth that is not on offer lights none of them.
        let picked = DITHER
            .iter()
            .position(|(_, bits)| *bits == state.dither_bits)
            .unwrap_or(DITHER.len());
        let depth = DITHER
            .iter()
            .fold(
                Segmented::new("dither", picked)
                    .size(ControlSize::H28)
                    .label("Output dither depth"),
                |depth, (label, _)| depth.option(*label),
            )
            .on_change(move |index, _, cx| {
                if let Some((_, bits)) = DITHER.get(*index).copied() {
                    app.update(cx, |s| s.model.set_dither(bits));
                }
            });
        SliderRow::new("dither", "Output dither")
            .short_name()
            // Blank where an effect has its switch, so that the icons stand in one column.
            .leading(div().w(t.size.toggle_w))
            .icon(Icon::DotsNine)
            .slider(in_slider_place(
                div().debug_selector(|| "dither".into()).child(depth),
            ))
            .note("TPDF dither at the output stage: pick your DAC's bit depth.")
            .when(state.dither_bits.is_none(), SliderRow::muted)
            .into_any_element()
    }

    fn convolution_row(
        &mut self,
        state: &DaemonState,
        view: View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let detail = Detail::Convolution;
        let caret = Self::detail_button(detail, view, cx);
        let t = cx.theme();
        let title = "Convolution";
        let row = SliderRow::new("convolution", title)
            .short_name()
            .icon(Icon::WaveSine);
        let Some(ir) = &state.convolution else {
            return row
                .leading(div().w(t.size.toggle_w))
                .slider(in_slider_place(
                    div()
                        .debug_selector(|| "ir-load".into())
                        .child(self.picker("Load IR…").primary()),
                ))
                .note("Convolve the output with a WAV impulse response (room correction, HRTF).")
                .muted()
                .into_any_element();
        };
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
                .size(ControlSize::H28)
                .on_click(move |_, _, cx| app.update(cx, |s| s.model.clear_convolution()))
        };
        let file = div()
            .id("ir-name")
            .debug_selector(|| "ir-name".into())
            .truncate()
            .text_spec(t.role(TextRole::Control))
            .text_color(if ir.enabled { t.text } else { t.text_muted })
            .child(ir.name.clone());
        let row = row
            .leading(div().debug_selector(|| "ir-on".into()).child(toggle))
            .slider(kit::with_tooltip(file, Some(ir.path.clone().into()), cx))
            .trailing(self.picker("Replace…"))
            .trailing(div().debug_selector(|| "ir-remove".into()).child(remove))
            .trailing(div().debug_selector(|| "ir-detail".into()).child(caret))
            .note(ir_summary(ir, state.sample_rate))
            .when(!ir.enabled, SliderRow::muted);
        self.rack_row("fx-convolution".to_owned(), row, detail, state, view, cx)
    }

    fn picker(&self, label: &'static str) -> Button {
        let app = self.app.clone();
        Button::new("ir-pick", label)
            .size(ControlSize::H28)
            .on_click(move |_, window, cx| {
                dialogs::file_browser::open(&app, Purpose::LoadIr, window, cx);
            })
    }

    /// The right column: the picture of the current row, and the levels under it.
    fn side(&mut self, detail: Detail, state: &DaemonState, cx: &App) -> Div {
        let t = cx.theme();
        let head = match detail {
            Detail::Effect(effect) => {
                SectionHead::new(effect.label()).note("what it does to the sound")
            }
            Detail::Convolution => {
                SectionHead::new("Convolution").note("the impulse response in use")
            }
        };
        let (under_head, between) = (t.space.s12, t.space.s6);
        div()
            .flex()
            .flex_col()
            // At least as high as the column, so that a plot has a spare height to take.
            .min_h_full()
            .gap(between)
            .child(div().flex_none().pb(under_head - between).child(head))
            .children(self.parts(detail, state, View::Beside(detail), cx))
            .child(
                div()
                    .flex_none()
                    .pt(t.space.section - between)
                    .child(self.levels.clone()),
            )
    }
}

/// In the place of a row's slider at its own width, not stretched over it.
fn in_slider_place(control: impl IntoElement) -> Div {
    div().flex().child(control)
}

/// The opened picture of a row, from the left edge of the name like the row's note.
fn under_row(parts: Vec<AnyElement>, cx: &App) -> Div {
    let t = cx.theme();
    // What `SliderRow` has before a name: its padding, the switch, the icon and two gaps.
    let indent = t.space.s12 * 3.0 + t.size.toggle_w + t.size.icon_nav;
    div()
        .flex()
        .flex_col()
        .gap(t.space.s6)
        .pl(indent)
        .pr(t.space.s12)
        .pb(t.space.s16)
        .children(parts)
}

fn help(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_spec(cx.theme().role(TextRole::Help))
        .child(text.into())
}

/// The plot of an effect, the marks along its lower edge, and the measured sentence.
fn plot_detail(
    plot: Plot,
    effect: FxEffectId,
    power: Switch,
    view: View,
    cx: &App,
) -> [AnyElement; 3] {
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
        .h_full()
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
    let (least, most) = (t.scaled(PLOT_H.0), t.scaled(PLOT_H.1));
    let picture = div()
        .debug_selector(|| "fx-picture".into())
        .map(|frame| match view {
            View::Rack(_) => frame.flex_none().h(least),
            View::Beside(_) => frame
                .flex_grow(1.0)
                .flex_shrink_0()
                .flex_basis(least)
                .max_h(most),
        })
        .child(picture);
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
    [
        picture.into_any_element(),
        div()
            .relative()
            .flex_none()
            .h(t.space.s16)
            .text_spec(t.role(TextRole::MonoAxis))
            .children(marks)
            .into_any_element(),
        help(caption(plot.caption, power), cx)
            .flex_none()
            .into_any_element(),
    ]
}

/// The bar that says how wide the stereo image is, its ends, and the measured sentence.
fn width_detail(width: &Width, power: Switch, cx: &App) -> [AnyElement; 3] {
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
    [
        div()
            .debug_selector(|| "fx-picture".into())
            .relative()
            .flex_none()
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
            )
            .into_any_element(),
        div()
            .flex()
            .flex_none()
            .justify_between()
            .text_spec(t.role(TextRole::MonoAxis))
            .child("L")
            .child(words)
            .child("R")
            .into_any_element(),
        help(caption(width.caption.clone(), power), cx)
            .flex_none()
            .into_any_element(),
    ]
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
        let view = self.view(&state, window, cx);
        let mut rows: Vec<AnyElement> = FxEffectId::ALL
            .into_iter()
            .map(|effect| self.effect_row(effect, &state, view, cx))
            .collect();
        if self.app.model(cx).shows(AdvancedFeature::Dither) {
            rows.push(self.dither_row(&state, cx));
        }
        if self.app.model(cx).shows(AdvancedFeature::Convolution) {
            rows.push(self.convolution_row(&state, view, cx));
        }
        let t = cx.theme();
        let margin = WindowClass::of(window, cx).margin(t);
        let head = self.head(&state, view, cx);
        let rows = div()
            .flex()
            .flex_col()
            .border_t(t.size.border)
            .border_color(t.border)
            .children(rows);
        let about = help(about(self.app.read(cx).mode()), cx).px(t.space.s12);
        match view {
            // Each column scrolls on its own, and the head of the rack stays.
            View::Beside(current) => {
                // Down to the lower edge of the page: a row cut there says that there is more.
                let scroll = |id: &'static str| ScrollArea::new(id).flex_1().min_h_0().mb(-margin);
                let rack = div()
                    .flex()
                    .flex_col()
                    .gap(t.space.s12)
                    .pb(margin)
                    .child(rows)
                    .child(about);
                let side = self.side(current, &state, cx).pb(margin);
                page.child(
                    page_frame(window, cx).child(
                        Columns::new()
                            .column(
                                section(head, cx)
                                    .flex_1()
                                    .min_h_0()
                                    .child(scroll("effects").child(rack)),
                            )
                            .column(scroll("effects-side").child(side)),
                    ),
                )
            }
            // The page scrolls.
            View::Rack(_) => page.child(
                ScrollArea::new("effects").size_full().child(
                    div()
                        .p(margin)
                        .child(Columns::new().column(section(head, cx).child(rows).child(about))),
                ),
            ),
        }
    }
}

/// What the page says about its effects under the rack: in plain words, or in the exact
/// terms.
const fn about(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Simple => {
            "These work like the effects in FxSound, so its presets sound the same here."
        }
        UiMode::Advanced => "These effects match FxSound, so imported .fac presets sound the same.",
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px, size};
    use resonance_ipc::DaemonState;

    use super::*;
    use crate::model::session::Session;
    use crate::testing::{self, bounds, click, press, shown};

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
        resize(cx, 1400.0, 1400.0);
        (app, page, cx)
    }

    fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
    }

    fn state(app: &AppHandle, cx: &mut VisualTestContext) -> DaemonState {
        cx.update(|_, cx| app.model(cx).state().cloned().expect("connected"))
    }

    fn opened(page: &Entity<Effects>, cx: &mut VisualTestContext) -> Option<Detail> {
        page.read_with(cx, |page, _| page.open)
    }

    #[gpui::test]
    fn a_row_switches_and_sets_its_effect(cx: &mut TestAppContext) {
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
    fn in_simple_mode_an_effect_makes_room_for_itself(cx: &mut TestAppContext) {
        let (app, _, cx) = open(cx, UiMode::Simple);
        let before = state(&app, cx);
        // The right end of the slider: full strength.
        let slider = bounds(cx, "fx-bass-amount");
        let end = point(slider.right() - px(1.0), slider.center().y);
        cx.simulate_click(end, Modifiers::none());
        let after = state(&app, cx);
        assert!(after.effects.bass_intensity > 0.95, "{:?}", after.effects);
        assert!(after.preamp_db < before.preamp_db - 1.0);
        let said = cx.update(|_, cx| app.model(cx).status().map(|status| status.text.clone()));
        assert!(said.is_some_and(|text| text.starts_with("Preamp lowered to")));
        // The boost and its room are one undo step.
        cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
        let undone = state(&app, cx);
        assert!((undone.preamp_db - before.preamp_db).abs() < 1e-9);
        assert_eq!(undone.effects, before.effects);
    }

    #[gpui::test]
    fn one_detail_is_open_at_a_time(cx: &mut TestAppContext) {
        let (_, page, cx) = open(cx, UiMode::Simple);
        click(cx, "fx-fidelity-detail");
        let first = opened(&page, cx);
        assert!(first.is_some());
        click(cx, "fx-ambience-detail");
        assert!(opened(&page, cx).is_some() && opened(&page, cx) != first);
    }

    #[gpui::test]
    fn the_picture_stands_beside_the_rack_or_opens_under_its_row(cx: &mut TestAppContext) {
        let (_, page, cx) = open(cx, UiMode::Simple);
        let bass = Some(Detail::Effect(FxEffectId::Bass));
        // Two columns: a picture is there before anything is picked, with the levels and
        // the two slots under it, so the head needs no button for them.
        resize(cx, 1240.0, 680.0);
        assert_eq!(opened(&page, cx), None);
        let (row, picture) = (bounds(cx, "fx-fidelity"), bounds(cx, "fx-picture"));
        assert!(picture.left() > row.right(), "{picture:?} beside {row:?}");
        assert!(shown(cx, "levels-block") && !shown(cx, "compare"));
        // The button at a row's end picks the row, and picking it again keeps it.
        click(cx, "fx-bass-detail");
        click(cx, "fx-bass-detail");
        assert_eq!(opened(&page, cx), bass);
        // One column: the picture is a part of its row, and the button closes it again.
        resize(cx, 900.0, 600.0);
        let (row, picture) = (bounds(cx, "fx-bass"), bounds(cx, "fx-picture"));
        let slider = bounds(cx, "fx-bass-amount");
        assert!(picture.top() > slider.bottom() && picture.bottom() < row.bottom());
        assert!(picture.left() > row.left() && picture.right() < row.right());
        assert!(!shown(cx, "levels-block") && shown(cx, "compare"));
        click(cx, "fx-bass-detail");
        assert_eq!(opened(&page, cx), None);
        assert!(!shown(cx, "fx-picture"));
    }

    #[gpui::test]
    fn a_touched_slider_shows_its_picture_only_beside_the_rack(cx: &mut TestAppContext) {
        let (_, page, cx) = open(cx, UiMode::Simple);
        click(cx, "fx-ambience-amount");
        assert_eq!(
            opened(&page, cx),
            Some(Detail::Effect(FxEffectId::Ambience))
        );
        // Under a row it would push the rows below away from the pointer.
        resize(cx, 900.0, 600.0);
        click(cx, "fx-ambience-detail");
        assert_eq!(opened(&page, cx), None);
        click(cx, "fx-bass-amount");
        assert_eq!(opened(&page, cx), None);
    }

    #[gpui::test]
    fn a_plot_takes_the_spare_height_of_its_column_within_limits(cx: &mut TestAppContext) {
        let (_, _, cx) = open(cx, UiMode::Simple);
        let (least, most) = PLOT_H;
        // More room than a plot may take: it stops, and the levels follow it.
        let tall = bounds(cx, "fx-picture");
        assert_eq!(tall.size.height, most);
        assert!(bounds(cx, "levels-block").top() < tall.bottom() + px(120.0));
        // Some room: the plot takes it, and the column ends at the page margin.
        resize(cx, 1240.0, 600.0);
        let some = bounds(cx, "fx-picture").size.height;
        assert!(least < some && some < most, "{some:?}");
        let margin = cx.update(|_, cx| cx.theme().space.page);
        let end = bounds(cx, "levels-block").bottom();
        assert!((end - (px(600.0) - margin)).abs() < px(1.0), "{end:?}");
        // No room: the plot keeps its least height and the column scrolls.
        resize(cx, 1240.0, 400.0);
        assert_eq!(bounds(cx, "fx-picture").size.height, least);
    }

    #[gpui::test]
    fn rows_keep_their_size_and_every_control_fits_the_smallest_window(cx: &mut TestAppContext) {
        let (_, _, cx) = open(cx, UiMode::Advanced);
        let t = cx.update(|_, cx| cx.theme().size);
        // A wide window: no row and no slider is longer than its limit.
        resize(cx, 1920.0, 1040.0);
        assert!(bounds(cx, "fx-bass").size.width <= t.row_max_w);
        let slider = bounds(cx, "fx-bass-amount").size.width;
        assert!(
            slider <= t.slider_max_w && slider > t.slider_min_w,
            "{slider:?}"
        );
        // The default window: the name of an effect is short, so the slider gets the room.
        resize(cx, 1240.0, 760.0);
        let slider = bounds(cx, "fx-bass-amount").size.width;
        assert!(slider >= px(199.0), "{slider:?}");
        // Rows with a description of one line are equally high, and opening one row in a
        // single column leaves the others as they were.
        resize(cx, 720.0, 480.0);
        let height = |cx: &mut VisualTestContext, row| bounds(cx, row).size.height;
        let closed = height(cx, "fx-ambience");
        assert_eq!(height(cx, "fx-surround"), closed);
        click(cx, "fx-surround-detail");
        assert!(height(cx, "fx-surround") > closed);
        assert_eq!(height(cx, "fx-ambience"), closed);
        // The smallest window holds every control of a row side by side.
        for selectors in [
            ["fx-fidelity-on", "fx-fidelity-amount", "fx-fidelity-detail"],
            [
                "fx-crossfeed-on",
                "fx-crossfeed-amount",
                "fx-crossfeed-detail",
            ],
        ] {
            let [on, amount, detail] = selectors.map(|selector| bounds(cx, selector));
            assert!(on.left() >= px(0.0) && detail.right() <= px(720.0));
            assert!(on.right() < amount.left() && amount.right() < detail.left());
            assert!(amount.size.width >= t.slider_min_w, "{amount:?}");
        }
        assert!(shown(cx, "dither") && shown(cx, "ir-load") && shown(cx, "reset-effects"));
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
        assert!(shown(cx, "fx-crossfeed") && !shown(cx, "dither") && !shown(cx, "ir-load"));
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
        // The depths are one switch: its last segment is 24, and Left goes to 20.
        let depths = bounds(cx, "dither");
        let inside = px(8.0);
        cx.simulate_click(
            point(depths.right() - inside, depths.center().y),
            Modifiers::none(),
        );
        assert_eq!(state(&app, cx).dither_bits, Some(24));
        press(cx, "left");
        assert_eq!(state(&app, cx).dither_bits, Some(20));
        cx.simulate_click(
            point(depths.left() + inside, depths.center().y),
            Modifiers::none(),
        );
        assert_eq!(state(&app, cx).dither_bits, None);
        set(cx, false);
        assert!(!shown(cx, "dither") && shown(cx, "ir-load"));
    }

    #[gpui::test]
    fn a_loaded_impulse_response_is_a_row_with_its_switch_and_its_facts(cx: &mut TestAppContext) {
        let (app, page, cx) = open(cx, UiMode::Advanced);
        let load = |cx: &mut VisualTestContext, convolution: Option<ConvolutionState>| {
            let mut next = state(&app, cx);
            next.convolution = convolution;
            cx.update(|_, cx| app.update(cx, |session| session.connect(next)));
            cx.run_until_parked();
        };
        load(
            cx,
            Some(ConvolutionState {
                path: "/home/me/room.wav".to_owned(),
                name: "room".to_owned(),
                ir_sample_rate: 48_000.0,
                ir_channels: 2,
                taps: 4800,
                latency_frames: 256,
                enabled: true,
            }),
        );
        assert!(!shown(cx, "ir-load"));
        // Beside the picture the row is short: the file gives, the names keep their column.
        resize(cx, 1240.0, 1200.0);
        let (file, slider) = (bounds(cx, "ir-name"), bounds(cx, "fx-bass-amount"));
        assert!((file.left() - slider.left()).abs() < px(1.0), "{file:?}");
        for control in ["ir-on", "ir-remove", "ir-detail"] {
            let (row, control) = (bounds(cx, "fx-convolution"), bounds(cx, control));
            assert!(row.left() <= control.left() && control.right() <= row.right());
        }
        click(cx, "ir-detail");
        assert_eq!(opened(&page, cx), Some(Detail::Convolution));
        // Without the file the page goes back to an effect instead of showing nothing.
        load(cx, None);
        assert!(shown(cx, "ir-load") && shown(cx, "fx-picture"));
    }

    #[test]
    fn the_facts_of_an_impulse_response_say_its_length_rate_and_file() {
        let ir = ConvolutionState {
            path: "/home/me/room.wav".to_owned(),
            name: "room".to_owned(),
            ir_sample_rate: 44_100.0,
            ir_channels: 2,
            taps: 4800,
            latency_frames: 256,
            enabled: true,
        };
        let facts = ir_facts(&ir, 48_000.0);
        assert_eq!(facts.first().map(String::as_str), Some("Length 100.0 ms"));
        assert!(facts.iter().any(|fact| fact.starts_with("Recorded at ")));
        assert_eq!(facts.last().map(String::as_str), Some("File room.wav"));
        assert!(ir_summary(&ir, 48_000.0).starts_with("2 ch \u{b7} "));
    }

    #[test]
    fn simple_mode_says_what_the_page_is_without_file_types() {
        assert!(!about(UiMode::Simple).contains(".fac"));
        assert!(!about(UiMode::Simple).contains("processing"));
        assert!(about(UiMode::Advanced).contains(".fac"));
    }
}
