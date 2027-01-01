//! The editor of the selected band, at the foot of the graph card.

use std::ops::RangeInclusive;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, Global, Hsla, IntoElement,
    Keystroke, Pixels, Render, SharedString, Stateful, Window, div, prelude::*,
};
use resonance_ipc::{AuditionMode, BandAudition, BandDynamics, BandScope, BandState, BandType};

use super::graph::in_gesture;
use crate::app::AppHandle;
use crate::icons::Icon;
use crate::kit::{
    Badge, Button, Checkbox, Divider, Field, FormRow, IconButton, Kicker, NumberField, Popover,
    PopoverState, Select, SelectStyle, Side, Tag, TagTone, Toggle, ValueRange, with_tooltip,
};
use crate::model::Model;
use crate::model::actions::{
    ATTACK_MS, FREQ_HZ, GAIN_DB, Q, RANGE_DB, RELEASE_MS, Switch, THRESHOLD_DB,
};
use crate::model::event::Changes;
use crate::model::format;
use crate::model::labels::{AdvancedFeature, channel_tag};
use crate::theme::{ActiveTheme, TextRole, TextStyleExt, Tokens, freq_color};

const TYPES: [BandType; 8] = [
    BandType::Peaking,
    BandType::LowShelf,
    BandType::HighShelf,
    BandType::LowPass,
    BandType::HighPass,
    BandType::BandPass,
    BandType::Notch,
    BandType::AllPass,
];
const SLOPES: [u8; 3] = [12, 24, 48];
const SCOPES: [BandScope; 3] = [BandScope::Stereo, BandScope::Mid, BandScope::Side];

/// Shown in place of a setting the filter type does not have.
const NOT_APPLICABLE: &str = "—";
/// Character width of the embedded mono face, as a fraction of its size.
const MONO_ADVANCE_EM: f32 = 0.6;

const DYNAMICS_HELP: &str = "Dynamic EQ: the band's gain moves toward gain + range while the \
                             level in the band is above the threshold (de-esser, resonance tamer)";

/// Lets the chip strip, a sibling view, open the frequency field.
struct FrequencyFocus(FocusHandle);

impl Global for FrequencyFocus {}

/// Opens the frequency field for typing.
pub(super) fn edit_frequency(window: &mut Window, cx: &mut App) {
    if let Some(FrequencyFocus(focus)) = cx.try_global() {
        let focus = focus.clone();
        window.focus(&focus, cx);
        // Enter is how a focused number field opens. Not from inside the key that led here.
        window.defer(cx, |window, cx| {
            window.dispatch_keystroke(
                Keystroke {
                    key: "enter".into(),
                    ..Keystroke::default()
                },
                cx,
            );
        });
    }
}

pub(super) const fn uses_gain(band_type: BandType) -> bool {
    match band_type {
        BandType::Peaking | BandType::LowShelf | BandType::HighShelf => true,
        BandType::LowPass
        | BandType::HighPass
        | BandType::BandPass
        | BandType::Notch
        | BandType::AllPass => false,
    }
}

pub(super) const fn audition_icon(mode: AuditionMode) -> Icon {
    match mode {
        AuditionMode::Solo => Icon::Ear,
        AuditionMode::Listen => Icon::Headphones,
    }
}

const fn stepped(range: &RangeInclusive<f64>, step: f64, fine: f64) -> ValueRange {
    ValueRange::new(*range.start(), *range.end(), step).fine_step(fine)
}

/// One step is what the last shown digit can show: 1 Hz, and 10 Hz from 1 kHz up.
const fn freq_range(hz: f64) -> ValueRange {
    stepped(&FREQ_HZ, if hz < 1000.0 { 1.0 } else { 10.0 }, 1.0)
}

/// Steps grow with the value: the range spans three decades.
const fn q_range(q: f64) -> ValueRange {
    let step = if q < 1.0 {
        0.01
    } else if q < 10.0 {
        0.05
    } else {
        0.5
    };
    stepped(&Q, step, 0.01)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DynamicsParam {
    Threshold,
    Range,
    Attack,
    Release,
}

impl DynamicsParam {
    const ALL: [Self; 4] = [Self::Threshold, Self::Range, Self::Attack, Self::Release];

    const fn label(self) -> &'static str {
        match self {
            Self::Threshold => "Threshold",
            Self::Range => "Range",
            Self::Attack => "Attack",
            Self::Release => "Release",
        }
    }

    const fn unit(self) -> &'static str {
        match self {
            Self::Threshold => "dBFS",
            Self::Range => "dB",
            Self::Attack | Self::Release => "ms",
        }
    }

    const fn range(self) -> ValueRange {
        match self {
            Self::Threshold => stepped(&THRESHOLD_DB, 0.5, 0.1),
            Self::Range => stepped(&RANGE_DB, 0.1, 0.1),
            Self::Attack => stepped(&ATTACK_MS, 1.0, 0.1),
            Self::Release => stepped(&RELEASE_MS, 5.0, 1.0),
        }
    }

    const fn decimals(self) -> usize {
        match self {
            Self::Threshold | Self::Range | Self::Attack => 1,
            Self::Release => 0,
        }
    }

    /// Value change per pixel.
    const fn drag_speed(self) -> f64 {
        match self {
            Self::Threshold => 0.5,
            Self::Range => 0.1,
            Self::Attack => 1.0,
            Self::Release => 5.0,
        }
    }

    const fn get(self, dynamics: &BandDynamics) -> f64 {
        match self {
            Self::Threshold => dynamics.threshold_db,
            Self::Range => dynamics.range_db,
            Self::Attack => dynamics.attack_ms,
            Self::Release => dynamics.release_ms,
        }
    }

    const fn set(self, dynamics: &mut BandDynamics, value: f64) {
        match self {
            Self::Threshold => dynamics.threshold_db = value,
            Self::Range => dynamics.range_db = value,
            Self::Attack => dynamics.attack_ms = value,
            Self::Release => dynamics.release_ms = value,
        }
    }
}

/// Room for `chars` characters in a value box, so a changing value moves nothing.
fn value_width(chars: u8, t: &Tokens) -> Pixels {
    let text = t.role(TextRole::MonoValue).size * MONO_ADVANCE_EM * f32::from(chars);
    text + (t.space.s8 + t.size.border) * 2.0
}

/// Makes every drag, step and typed entry of `field` one undo step.
fn as_gesture(
    field: NumberField,
    app: &AppHandle,
    set: impl Fn(&mut Model, f64) + 'static,
) -> NumberField {
    let (begin, change, end) = (app.clone(), app.clone(), app.clone());
    field
        .on_begin(move |_, _, cx| begin.update(cx, |session| session.model.begin_gesture()))
        .on_change(move |value, _, cx| change.update(cx, |session| set(&mut session.model, *value)))
        .on_end(move |_, _, cx| end.update(cx, |session| session.model.end_gesture()))
}

fn explained(
    id: &'static str,
    text: &'static str,
    control: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    let control = div().id(id).flex().flex_none().child(control);
    with_tooltip(control, Some(text.into()), cx)
}

/// A button that opens a popover: a value, and a caret that turns while it is open.
fn opener(
    id: &'static str,
    label: impl Into<SharedString>,
    color: Hsla,
    help: &'static str,
    state: &Entity<PopoverState>,
    cx: &App,
) -> Button {
    let button = Button::new(id, label).mono(color);
    if state.read(cx).is_open() {
        button.trailing_icon(Icon::CaretUp)
    } else {
        button.trailing_icon(Icon::CaretDown).tooltip(help)
    }
}

fn popover_body(title: &'static str, t: &Tokens) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(t.space.s8)
        .p(t.space.s12)
        .child(Kicker::new(title))
}

fn dynamics_body(app: &AppHandle, index: usize, cx: &App) -> Div {
    let t = cx.theme();
    let dynamics = app
        .model(cx)
        .state()
        .and_then(|state| state.bands.get(index)?.dynamics);
    let toggle = Checkbox::new("dynamics-on", "Dynamic EQ", dynamics.is_some()).on_change({
        let app = app.clone();
        move |on, _, cx| {
            let dynamics = on.then_some(BandDynamics::DEFAULT);
            app.update(cx, |session| {
                session.model.set_band_dynamics(index, dynamics);
            });
        }
    });
    // Shown while it is off too, so the card keeps its size under the pointer.
    let shown = dynamics.unwrap_or(BandDynamics::DEFAULT);
    let rows = DynamicsParam::ALL.map(|param| {
        let field = NumberField::new(param.label(), param.get(&shown), param.range())
            .decimals(param.decimals())
            .unit(param.unit())
            .drag_speed(param.drag_speed())
            .min_width(value_width(10, t))
            .label(param.label())
            .when(param == DynamicsParam::Range, NumberField::signed);
        let row = FormRow::new(param.label());
        if dynamics.is_none() {
            return row.child(field.disabled());
        }
        row.child(as_gesture(field, app, move |model, value| {
            let current = model
                .state()
                .and_then(|state| state.bands.get(index)?.dynamics);
            if let Some(mut dynamics) = current {
                param.set(&mut dynamics, value);
                model.set_band_dynamics(index, Some(dynamics));
            }
        }))
    });
    popover_body("Dynamics", t)
        .w(t.size.tooltip_max_w)
        .child(div().flex().child(toggle))
        .children(rows)
}

fn channels_body(app: &AppHandle, index: usize, cx: &App) -> Div {
    let t = cx.theme();
    let boxes = app
        .model(cx)
        .state()
        .and_then(|state| Some((state, state.bands.get(index)?)))
        .into_iter()
        .flat_map(|(state, band)| {
            (0..state.channels).map(move |channel| {
                let label = state
                    .channel_layout
                    .get(channel)
                    .cloned()
                    .unwrap_or_else(|| format!("ch{channel}"));
                let app = app.clone();
                div().flex().child(
                    Checkbox::new(("channel", channel), label, band.channels.contains(channel))
                        .on_change(move |_, _, cx| {
                            app.update(cx, |session| {
                                session.model.toggle_band_channel(index, channel);
                            });
                        }),
                )
            })
        });
    popover_body("Channels", t).children(boxes)
}

pub(crate) struct BandEditor {
    app: AppHandle,
    frequency: FocusHandle,
}

impl BandEditor {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE | Changes::PREFS | Changes::CONNECTION, cx);
        let frequency = cx.focus_handle().tab_stop(true);
        cx.set_global(FrequencyFocus(frequency.clone()));
        Self { app, frequency }
    }

    /// A handler that makes one model change.
    fn on<T: 'static>(
        &self,
        change: impl Fn(&mut Model, &T) + 'static,
    ) -> impl Fn(&T, &mut Window, &mut App) + 'static {
        let app = self.app.clone();
        move |value, _, cx| app.update(cx, |session| change(&mut session.model, value))
    }

    fn add_button(&self) -> Button {
        Button::new("band-add", "Add band")
            .primary()
            .icon(Icon::Plus)
            .tooltip("Add a new peaking band")
            .on_click(self.on(|model, _| model.add_default_band()))
    }

    /// Number, switch, type and the three values.
    fn basics(&self, index: usize, band: &BandState, cx: &App) -> Div {
        let t = cx.theme();
        let name = |field: &'static str| ElementId::from((field, index));
        let kind = TYPES.iter().position(|kind| *kind == band.band_type);
        let freq = NumberField::new(name("freq"), band.freq, freq_range(band.freq))
            .decimals(0)
            .format(format::freq)
            .color(freq_color(band.freq))
            .drag_speed(2.0)
            .min_width(value_width(9, t))
            .label("Frequency")
            .focus(&self.frequency);
        let gain = NumberField::new(name("gain"), band.gain_db, stepped(&GAIN_DB, 0.1, 0.1))
            .signed()
            .format(format::gain)
            .min_width(value_width(8, t))
            .label("Gain");
        let gain = if uses_gain(band.band_type) {
            as_gesture(gain, &self.app, move |model, db| {
                model.set_band_gain(index, db);
            })
            .into_any_element()
        } else {
            explained(
                "gain-unused",
                "This filter type has no gain",
                gain.disabled(),
                cx,
            )
            .into_any_element()
        };
        let q = NumberField::new(name("q"), band.q, q_range(band.q))
            .decimals(2)
            .drag_speed(0.02)
            .min_width(value_width(6, t))
            .label("Q");
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s10)
            .child(Badge::new((index + 1).to_string()))
            .child(div().debug_selector(|| "band-enabled".into()).child(
                Toggle::new("band-enabled", "Band enabled", band.enabled).on_change(self.on(
                    move |model, on: &bool| {
                        model.set_band_enabled(index, Switch::from(*on));
                    },
                )),
            ))
            .child(
                Select::new("band-type", kind)
                    .kind(SelectStyle::Mono)
                    .label("Filter type")
                    .items(TYPES.map(BandType::full))
                    .min_w(value_width(13, t))
                    .on_change(self.on(move |model, choice: &usize| {
                        if let Some(kind) = TYPES.get(*choice) {
                            model.set_band_type(index, *kind);
                        }
                    })),
            )
            .child(
                Field::new("Freq").child(div().debug_selector(|| "band-freq".into()).child(
                    as_gesture(freq, &self.app, move |model, hz| {
                        model.set_band_freq(index, hz);
                    }),
                )),
            )
            .child(
                Field::new("Gain").child(div().debug_selector(|| "band-gain".into()).child(gain)),
            )
            .child(
                Field::new("Q").child(as_gesture(q, &self.app, move |model, q| {
                    model.set_band_q(index, q);
                })),
            )
    }

    fn slope(&self, index: usize, band: &BandState, cx: &App) -> AnyElement {
        let width = value_width(12, cx.theme());
        let select = |selected| {
            Select::new("band-slope", selected)
                .kind(SelectStyle::MonoQuiet)
                .label("Filter slope")
                .placeholder(NOT_APPLICABLE)
                .min_w(width)
        };
        if !band.band_type.uses_slope() {
            return explained(
                "slope-unused",
                "Slope is for shelves and pass filters",
                select(None).disabled(),
                cx,
            )
            .into_any_element();
        }
        let chosen = SLOPES.iter().position(|slope| *slope == band.slope_db_oct);
        select(chosen)
            .items(SLOPES.map(|slope| format!("{slope} dB/oct")))
            .on_change(self.on(move |model, choice: &usize| {
                if let Some(slope) = SLOPES.get(*choice) {
                    model.set_band_slope(index, *slope);
                }
            }))
            .into_any_element()
    }

    fn scope(&self, index: usize, band: &BandState, cx: &App) -> Select {
        let chosen = SCOPES.iter().position(|scope| *scope == band.scope);
        Select::new("band-scope", chosen)
            .kind(SelectStyle::MonoQuiet)
            .label("Stereo scope")
            .items(SCOPES.map(BandScope::full))
            .min_w(value_width(9, cx.theme()))
            .on_change(self.on(move |model, choice: &usize| {
                if let Some(scope) = SCOPES.get(*choice) {
                    model.set_band_scope(index, *scope);
                }
            }))
    }

    fn dynamics(
        &self,
        index: usize,
        band: &BandState,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if !band.band_type.uses_dynamics() {
            return Button::new("band-dynamics-unused", "Dyn")
                .mono(cx.theme().text_muted)
                .trailing_icon(Icon::CaretDown)
                .tooltip("Dynamic EQ is available on peaking bands only")
                .disabled()
                .into_any_element();
        }
        let state =
            window.use_keyed_state(("dynamics-open", index), cx, |_, cx| PopoverState::new(cx));
        let t = cx.theme();
        let armed = band.dynamics.is_some();
        let color = if armed { t.accent } else { t.text_secondary };
        let trigger = opener("band-dynamics", "Dyn", color, DYNAMICS_HELP, &state, cx)
            .when(armed, Button::primary);
        let app = self.app.clone();
        Popover::new(("dynamics", index), trigger)
            .state(&state)
            .side(Side::Above)
            .content(move |_, cx| dynamics_body(&app, index, cx))
            .into_any_element()
    }

    fn channels(
        &self,
        index: usize,
        band: &BandState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Popover> {
        let (label, first) = {
            let state = self.app.model(cx).state()?;
            let targeted = (0..state.channels).find(|channel| band.channels.contains(*channel));
            (
                channel_tag(band.channels, &state.channel_layout, state.channels),
                targeted.filter(|_| !band.channels.is_global(state.channels)),
            )
        };
        let state =
            window.use_keyed_state(("channels-open", index), cx, |_, cx| PopoverState::new(cx));
        let t = cx.theme();
        let color = first.map_or(t.text_secondary, |channel| t.channel_color(channel));
        let trigger = opener(
            "band-channels",
            label,
            color,
            "Channels this band works on",
            &state,
            cx,
        );
        let app = self.app.clone();
        Some(
            Popover::new(("channels", index), trigger)
                .state(&state)
                .side(Side::Above)
                .content(move |_, cx| channels_body(&app, index, cx)),
        )
    }

    /// The settings that can be hidden in Setup, and a hint when a hidden one is in use.
    fn advanced(
        &self,
        index: usize,
        band: &BandState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Div> {
        let model = self.app.model(cx);
        let hint = model.band_hint(index);
        let slope = model
            .shows(AdvancedFeature::Slope)
            .then(|| self.slope(index, band, cx));
        let stereo = model
            .shows(AdvancedFeature::Scope)
            .then(|| self.scope(index, band, cx));
        let dynamics = model.shows(AdvancedFeature::Dynamics);
        let channels = model.shows(AdvancedFeature::Channels);
        if slope.is_none() && stereo.is_none() && !dynamics && !channels && hint.is_none() {
            return None;
        }
        let (gap, between) = (cx.theme().space.s10, cx.theme().space.s8);
        let group = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(between)
            .child(div().absolute().left(-gap).child(Divider::vertical()))
            .children(slope)
            .children(stereo)
            .when(dynamics, |group| {
                group.child(self.dynamics(index, band, window, cx))
            })
            .when(channels, |group| {
                group.children(self.channels(index, band, window, cx))
            })
            .children(hint.map(|hint| {
                explained(
                    "band-hint",
                    "In use on this band, but its control is hidden. Turn it on in Setup.",
                    Tag::new(hint).tone(TagTone::Boost),
                    cx,
                )
            }));
        Some(group)
    }

    fn audition_button(&self, index: usize, mode: AuditionMode, cx: &App) -> IconButton {
        let on = self.app.model(cx).audition() == Some(BandAudition { band: index, mode });
        let (id, tooltip) = match (mode, on) {
            (AuditionMode::Solo, false) => ("band-solo", "Solo: hear only this band"),
            (AuditionMode::Solo, true) => ("band-solo", "Stop the solo"),
            (AuditionMode::Listen, false) => (
                "band-listen",
                "Listen: hear only the frequencies this band works on",
            ),
            (AuditionMode::Listen, true) => ("band-listen", "Stop listening"),
        };
        IconButton::new(id, audition_icon(mode), tooltip)
            .bordered()
            .when(on, IconButton::selected)
            .on_click(self.on(move |model, _| model.toggle_audition(index, mode)))
    }

    fn actions(&self, index: usize, cx: &App) -> Div {
        let t = cx.theme();
        let app = self.app.clone();
        div()
            .flex()
            .flex_none()
            .ml_auto()
            .items_center()
            .gap(t.space.s8)
            .child(self.audition_button(index, AuditionMode::Solo, cx))
            .child(self.audition_button(index, AuditionMode::Listen, cx))
            .child(
                div().debug_selector(|| "band-remove".into()).child(
                    IconButton::new("band-remove", Icon::X, "Remove this band")
                        .bordered()
                        .danger()
                        .on_click(move |_, _, cx| {
                            if !in_gesture(cx) {
                                app.update(cx, |session| session.model.remove_band(index));
                            }
                        }),
                ),
            )
            .child(self.add_button())
    }

    fn empty(&self, cx: &App) -> Div {
        let t = cx.theme();
        let connected = self.app.model(cx).state().is_some();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(t.space.s10)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_spec(t.role(TextRole::Help))
                    .child(if connected {
                        "No bands yet. Add one here, or double-click the graph."
                    } else {
                        "Not connected"
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "band-add".into())
                    .child(self.add_button().when(!connected, Button::disabled)),
            )
    }
}

impl Render for BandEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self
            .app
            .model(cx)
            .selected_band()
            .map(|(index, band)| (index, band.clone()));
        let content = match selected {
            None => self.empty(cx),
            Some((index, band)) => {
                let advanced = self.advanced(index, &band, window, cx);
                let t = cx.theme();
                // Clipping just outside the content hides the divider of a group that
                // wrapped to the start of a line, and leaves room for focus rings.
                let room = t.space.s4;
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(t.space.s16)
                    .gap_y(t.space.s8)
                    .m(-room)
                    .p(room)
                    .overflow_hidden()
                    .child(self.basics(index, &band, cx))
                    .children(advanced)
                    .child(self.actions(index, cx))
            }
        };
        let t = cx.theme();
        div()
            .debug_selector(|| "equalize-band-editor".into())
            .px(t.space.s16)
            .py(t.space.s10)
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use resonance_ipc::ChannelMask;

    use super::*;
    use crate::model::prefs::UiMode;
    use crate::model::session::Session;
    use crate::testing::{self, click, press, shown};

    fn band(app: &AppHandle, index: usize, cx: &mut VisualTestContext) -> BandState {
        cx.read(|cx| app.model(cx).state().expect("connected").bands[index].clone())
    }

    fn double_click(cx: &mut VisualTestContext, selector: &'static str) {
        let position = testing::bounds(cx, selector).center();
        for click_count in 1..=2 {
            cx.simulate_event(gpui::MouseDownEvent {
                position,
                modifiers: gpui::Modifiers::none(),
                button: gpui::MouseButton::Left,
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(gpui::MouseUpEvent {
                position,
                modifiers: gpui::Modifiers::none(),
                button: gpui::MouseButton::Left,
                click_count,
            });
        }
        cx.run_until_parked();
    }

    #[test]
    fn steps_follow_what_the_field_shows() {
        assert!((freq_range(41.0).step() - 1.0).abs() < 1e-9);
        assert!((freq_range(1000.0).step() - 10.0).abs() < 1e-9);
        assert!((q_range(0.55).step() - 0.01).abs() < 1e-9);
        assert!((q_range(2.0).step() - 0.05).abs() < 1e-9);
        assert!((q_range(40.0).step() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn dynamics_parameters_read_back_what_they_set() {
        let mut dynamics = BandDynamics::DEFAULT;
        for (param, value) in DynamicsParam::ALL
            .into_iter()
            .zip([-42.0, 3.5, 12.0, 300.0])
        {
            param.set(&mut dynamics, value);
            assert!((param.get(&dynamics) - value).abs() < 1e-9, "{param:?}");
        }
        assert_eq!(
            dynamics,
            BandDynamics {
                threshold_db: -42.0,
                range_db: 3.5,
                attack_ms: 12.0,
                release_ms: 300.0,
            }
        );
    }

    #[gpui::test]
    fn a_typed_frequency_is_one_undo_step_and_escape_drops_it(cx: &mut TestAppContext) {
        let (app, _editor, cx) = testing::open(cx, Session::sample(), BandEditor::new);
        let before = band(&app, 0, cx).freq;
        double_click(cx, "band-freq");
        cx.simulate_input("1.5k");
        press(cx, "enter");
        cx.run_until_parked();
        assert!((band(&app, 0, cx).freq - 1500.0).abs() < 1e-9);

        double_click(cx, "band-freq");
        cx.simulate_input("333");
        press(cx, "escape");
        cx.run_until_parked();
        assert!((band(&app, 0, cx).freq - 1500.0).abs() < 1e-9);

        cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
        assert!((band(&app, 0, cx).freq - before).abs() < 1e-9);
        assert!(!cx.read(|cx| app.model(cx).can_undo()));
    }

    #[gpui::test]
    fn typing_never_lands_on_a_band_selected_meanwhile(cx: &mut TestAppContext) {
        let (app, _editor, cx) = testing::open(cx, Session::sample(), BandEditor::new);
        let other = band(&app, 2, cx).freq;
        double_click(cx, "band-freq");
        cx.simulate_input("333");
        cx.update(|window, cx| {
            window.blur(cx);
            app.update(cx, |session| session.model.select_band(2));
        });
        cx.run_until_parked();
        assert!((band(&app, 2, cx).freq - other).abs() < 1e-9);
    }

    #[gpui::test]
    fn the_switch_and_the_remove_button_act_on_the_selected_band(cx: &mut TestAppContext) {
        let (app, _editor, cx) = testing::open(cx, Session::sample(), BandEditor::new);
        cx.update(|_, cx| app.update(cx, |session| session.model.select_band(1)));
        cx.run_until_parked();
        click(cx, "band-enabled");
        assert!(!band(&app, 1, cx).enabled);
        assert!(band(&app, 0, cx).enabled);

        let third = band(&app, 2, cx);
        click(cx, "band-remove");
        assert_eq!(band(&app, 1, cx), third);
    }

    #[gpui::test]
    fn gain_is_locked_for_types_without_gain(cx: &mut TestAppContext) {
        let (app, _editor, cx) = testing::open(cx, Session::sample(), BandEditor::new);
        cx.update(|_, cx| {
            app.update(cx, |session| {
                session.model.set_band_type(0, BandType::Notch);
            });
        });
        cx.run_until_parked();
        let before = band(&app, 0, cx).gain_db;
        double_click(cx, "band-gain");
        cx.simulate_input("9");
        press(cx, "enter");
        assert!((band(&app, 0, cx).gain_db - before).abs() < 1e-9);
    }

    #[gpui::test]
    fn removing_every_band_leaves_the_empty_state(cx: &mut TestAppContext) {
        let (app, _editor, cx) = testing::open(cx, Session::sample(), BandEditor::new);
        let count = cx.read(|cx| app.model(cx).state().map_or(0, |state| state.bands.len()));
        for _ in 0..count {
            click(cx, "band-remove");
            cx.run_until_parked();
        }
        assert!(!shown(cx, "band-remove"));
        click(cx, "band-add");
        cx.run_until_parked();
        assert!(shown(cx, "band-remove"));
        assert_eq!(band(&app, 0, cx).band_type, BandType::Peaking);
    }

    #[gpui::test]
    fn the_hint_names_what_is_hidden_on_this_band(cx: &mut TestAppContext) {
        let app = testing::app(cx, Session::sample());
        cx.update(|cx| {
            app.update(cx, |session| {
                session.set_mode(UiMode::Advanced);
                session.model.set_band_channels(0, ChannelMask::ALL);
                session.model.set_band_slope(0, 24);
                session.model.set_band_scope(0, BandScope::Side);
            });
        });
        let hint = |index| cx.read(|cx| app.model(cx).band_hint(index));
        assert_eq!(hint(0).as_deref(), Some("adv: slope scope"));
        assert_eq!(hint(1), None);
        cx.update(|cx| {
            app.update(cx, |session| {
                session.model.update_prefs(|prefs| prefs.show_slope = true);
            });
        });
        let hint = cx.read(|cx| app.model(cx).band_hint(0));
        assert_eq!(hint.as_deref(), Some("adv: scope"));
    }

    #[test]
    fn solo_and_listen_have_their_own_icons() {
        assert_ne!(
            audition_icon(AuditionMode::Solo),
            audition_icon(AuditionMode::Listen)
        );
    }

    #[gpui::test]
    fn the_frequency_is_tinted_by_its_pitch(cx: &mut TestAppContext) {
        struct Underlined(Entity<BandEditor>);
        impl Render for Underlined {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                // An underline has the colour of its text.
                div().underline().child(self.0.clone())
            }
        }
        let (app, _editor, cx) = testing::open(cx, Session::sample(), |app, window, cx| {
            Underlined(cx.new(|cx| BandEditor::new(app, window, cx)))
        });
        for index in [0, 5] {
            cx.update(|_, cx| app.update(cx, |session| session.model.select_band(index)));
            cx.run_until_parked();
            let tint = freq_color(band(&app, index, cx).freq);
            let drawn = cx.update(|window, _| window.painted_underlines());
            assert!(drawn.iter().any(|line| line.color == tint), "{index}");
        }
    }
}
