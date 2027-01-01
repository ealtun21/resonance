//! The bands of the Equalize page: the tools for the selected band, and a table with every
//! band in a row that is edited in place.

use std::ops::RangeInclusive;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, IntoElement, KeyBinding,
    Keystroke, Pixels, Render, Role, ScrollHandle, SharedString, Stateful, Window, actions, canvas,
    div, prelude::*, px,
};
use resonance_ipc::{AuditionMode, BandAudition, BandDynamics, BandScope, BandState, BandType};

use super::graph::in_gesture;
use crate::app::AppHandle;
use crate::curve::uses_gain;
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Badge, Button, Checkbox, FormRow, NumberField, Popover, PopoverState, ScrollArea,
    SectionHead, Select, SelectStyle, Tag, TagTone, Toggle, ValueRange, with_tooltip,
};
use crate::model::Model;
use crate::model::actions::{
    ATTACK_MS, FREQ_HZ, GAIN_DB, Q, RANGE_DB, RELEASE_MS, Switch, THRESHOLD_DB,
};
use crate::model::event::Changes;
use crate::model::format;
use crate::model::labels::{AdvancedFeature, MODIFIER, channel_tag};
use crate::pages::{HeightClass, WidthClass, WindowClass};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint, Tokens, freq_color};

actions!(
    band_table,
    [
        SelectPrevious,
        SelectNext,
        SelectFirst,
        SelectLast,
        RemoveSelected,
        EditFrequency
    ]
);

const CONTEXT: &str = "BandTable";
/// Around the cells of a row: the arrows and Enter are theirs there.
const CELL_CONTEXT: &str = "BandCell";
/// Where the keys of the table work: on a row, not in one of its cells.
const KEYS: &str = "BandTable && !BandCell";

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
/// The longest a value of each column gets: `14.22 kHz`, `+12.5 dB`, `12.50`.
const FREQ_CHARS: u8 = 9;
const GAIN_CHARS: u8 = 8;
const Q_CHARS: u8 = 5;
/// Rows the table shows under the graph, and the fewest a low window leaves of them.
const ROWS_UNDER_GRAPH: f32 = 5.0;
const ROWS_AT_LEAST: f32 = 2.0;
/// Narrowest the tools get in a column beside the table: the band bar in one line.
const TOOLS_MIN_W: Pixels = px(320.0);

const DYNAMICS_HELP: &str = "Dynamic EQ: the band's gain moves toward gain + range while the \
                             level in the band is above the threshold (de-esser, resonance tamer)";

const fn audition_icon(mode: AuditionMode) -> Icon {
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

/// `0.71`, `12.50`. The one value that is longer than its column gives up a digit.
fn q_text(q: f64) -> String {
    let text = format::q(q);
    if text.chars().count() > usize::from(Q_CHARS) {
        format!("{q:.1}")
    } else {
        text
    }
}

/// `text` at the right end of a cell of `chars` characters. The face is monospaced and the
/// field centres what it shows, so the figures of a column line up at their last digit.
fn at_right(text: &str, chars: u8) -> String {
    format!("{text:>width$}", width = usize::from(chars))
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

/// Where the text of a cell starts and ends inside its box.
fn cell_inset(t: &Tokens) -> Pixels {
    t.space.s8 + t.size.border
}

/// The widths of the columns with a width of their own; the type takes what is left.
#[derive(Debug, Clone, Copy)]
struct Columns {
    number: Pixels,
    switch: Pixels,
    freq: Pixels,
    gain: Pixels,
    q: Pixels,
}

impl Columns {
    fn of(t: &Tokens) -> Self {
        Self {
            number: t.space.s16 + t.space.s4,
            switch: t.size.toggle_w,
            freq: value_width(FREQ_CHARS, t),
            gain: value_width(GAIN_CHARS, t),
            q: value_width(Q_CHARS, t),
        }
    }
}

/// A line of the table: the header and every row share its paddings and gaps.
fn table_line(t: &Tokens) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(t.space.s4)
        .px(t.space.s12)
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
    help: &'static str,
    state: &Entity<PopoverState>,
    cx: &App,
) -> Button {
    let button = Button::new(id, label).size(ControlSize::H28);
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
        .child(SectionHead::new(title))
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

/// The space under the band bar. A low window has less to give.
fn tools_gap(window: &Window, cx: &App) -> Pixels {
    let t = cx.theme();
    match WindowClass::of(window, cx).height {
        HeightClass::Low => t.space.s4,
        HeightClass::Regular | HeightClass::Tall => t.space.s8,
    }
}

/// A flat EQ, as one undo step.
fn remove_all_bands(model: &mut Model) {
    if let Some(mut chain) = model.chain_snapshot() {
        chain.bands.clear();
        if model.restore("removed all bands".into(), chain) {
            model.say(format!("Removed all bands: {MODIFIER}+Z brings them back"));
        }
    }
}

/// How the tools and the table stand to each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrangement {
    /// Beside the graph: tools, table and foot in one column.
    Panel,
    /// Under the graph, the tools in a column at the right of the table.
    ToolsBeside,
    /// Under the graph of a window too narrow for that: the tools in a bar over the table.
    ToolsAbove,
}

impl Arrangement {
    fn of(window: &Window, cx: &App) -> Self {
        let t = cx.theme();
        let class = WindowClass::of(window, cx);
        match class.width {
            WidthClass::Regular | WidthClass::Wide => Self::Panel,
            WidthClass::Compact => {
                let content = window.viewport_size().width - t.height.rail - class.margin(t) * 2.0;
                let tools = content - t.size.panel_w - t.space.gutter;
                if tools >= t.scaled(TOOLS_MIN_W) {
                    Self::ToolsBeside
                } else {
                    Self::ToolsAbove
                }
            }
        }
    }
}

pub(crate) struct BandTable {
    app: AppHandle,
    /// One per row. Only the selected row is a tab stop; the arrows move between them.
    rows: Vec<FocusHandle>,
    /// The frequency field of the selected row, to open it for typing.
    frequency: FocusHandle,
    scroll: ScrollHandle,
    /// The selection and band count the table last scrolled to.
    revealed: Option<(usize, usize)>,
}

impl BandTable {
    pub(crate) fn new(app: AppHandle, cx: &mut Context<Self>) -> Self {
        app.redraw_on(Changes::STATE | Changes::PREFS | Changes::CONNECTION, cx);
        let keys = Some(KEYS);
        cx.bind_keys([
            KeyBinding::new("up", SelectPrevious, keys),
            KeyBinding::new("left", SelectPrevious, keys),
            KeyBinding::new("down", SelectNext, keys),
            KeyBinding::new("right", SelectNext, keys),
            KeyBinding::new("home", SelectFirst, keys),
            KeyBinding::new("end", SelectLast, keys),
            KeyBinding::new("delete", RemoveSelected, keys),
            KeyBinding::new("enter", EditFrequency, keys),
            KeyBinding::new("f2", EditFrequency, keys),
        ]);
        Self {
            app,
            rows: Vec::new(),
            frequency: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            revealed: None,
        }
    }

    /// A handler that makes one model change.
    fn on<T: 'static>(
        &self,
        change: impl Fn(&mut Model, &T) + 'static,
    ) -> impl Fn(&T, &mut Window, &mut App) + 'static {
        let app = self.app.clone();
        move |value, _, cx| app.update(cx, |session| change(&mut session.model, value))
    }

    /// Changes the selection from its index, and keeps the keyboard on the selected row.
    fn act(
        &self,
        change: impl FnOnce(&mut Model, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((index, _)) = self.app.model(cx).selected_band() else {
            return;
        };
        self.app
            .update(cx, |session| change(&mut session.model, index));
        let selected = self.app.model(cx).selected_band().map(|(index, _)| index);
        if let Some(row) = selected.and_then(|index| self.rows.get(index)).cloned() {
            window.focus(&row, cx);
        }
    }

    /// Opens the frequency of the selected band for typing.
    fn edit_frequency(&mut self, _: &EditFrequency, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.frequency, cx);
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

    /// How many bands there are and how their phase is kept.
    fn note(&self, cx: &App) -> String {
        let Some(state) = self.app.model(cx).state() else {
            return String::new();
        };
        let bands = match state.bands.len() {
            1 => "1 band".to_owned(),
            count => format!("{count} bands"),
        };
        let phase = if state.phase_mode_linear {
            "linear phase"
        } else {
            "minimum phase"
        };
        format!("{bands} · {phase}")
    }

    // ── The tools of the selected band ───────────────────────────────────

    fn add_button(&self, cx: &App) -> Div {
        let connected = self.app.model(cx).state().is_some();
        let add = Button::new("band-add", "Add band")
            .primary()
            .icon(Icon::Plus)
            .tooltip("Add a new peaking band")
            .on_click(self.on(|model, _| model.add_default_band()))
            .when(!connected, Button::disabled);
        div()
            .flex()
            .flex_none()
            .debug_selector(|| "band-add".into())
            .child(add)
    }

    /// Nothing while there is no band to remove.
    fn remove_all_button(&self, cx: &App) -> Option<Div> {
        let bands = self.app.model(cx).state()?.bands.len();
        let app = self.app.clone();
        let remove = Button::new("bands-remove-all", "Remove all bands")
            .ghost()
            .icon(Icon::Trash)
            .tooltip(format!("Remove all bands: {MODIFIER}+Z brings them back"))
            .on_click(move |_, _, cx| {
                if !in_gesture(cx) {
                    app.update(cx, |session| remove_all_bands(&mut session.model));
                }
            });
        (bands > 0).then(|| {
            div()
                .flex()
                .flex_none()
                .debug_selector(|| "bands-remove-all".into())
                .child(remove)
        })
    }

    fn audition_button(&self, selected: Option<usize>, mode: AuditionMode, cx: &App) -> Button {
        let (id, label) = match mode {
            AuditionMode::Solo => ("band-solo", "Solo"),
            AuditionMode::Listen => ("band-listen", "Listen"),
        };
        let button = Button::new(id, label).ghost().icon(audition_icon(mode));
        let Some(index) = selected else {
            return button.disabled();
        };
        let on = self.app.model(cx).audition() == Some(BandAudition { band: index, mode });
        let tooltip = match (mode, on) {
            (AuditionMode::Solo, false) => "Solo: hear only this band",
            (AuditionMode::Solo, true) => "Stop the solo",
            (AuditionMode::Listen, false) => "Listen: hear only the frequencies this band works on",
            (AuditionMode::Listen, true) => "Stop listening",
        };
        button
            .tooltip(tooltip)
            .when(on, Button::primary)
            .on_click(self.on(move |model, _| model.toggle_audition(index, mode)))
    }

    /// The number of the selected band and what is done with the band as a whole.
    fn bar(&self, selected: Option<usize>, cx: &App) -> Div {
        let t = cx.theme();
        let remove = Button::new("band-remove", "Remove")
            .ghost()
            .icon(Icon::X)
            .tooltip("Remove this band");
        let remove = match selected {
            Some(index) => {
                let app = self.app.clone();
                remove.on_click(move |_, _, cx| {
                    if !in_gesture(cx) {
                        app.update(cx, |session| session.model.remove_band(index));
                    }
                })
            }
            None => remove.disabled(),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s4)
            .h(t.size.icon_button)
            .children(selected.map(|index| {
                div()
                    .flex_none()
                    .mr(t.space.s4)
                    .child(Badge::new((index + 1).to_string()))
            }))
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "band-solo".into())
                    .child(self.audition_button(selected, AuditionMode::Solo, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "band-listen".into())
                    .child(self.audition_button(selected, AuditionMode::Listen, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "band-remove".into())
                    .child(remove),
            )
    }

    fn slope(&self, index: usize, band: &BandState, cx: &App) -> AnyElement {
        let select = |selected| {
            Select::new("band-slope", selected)
                .kind(SelectStyle::Quiet)
                .framed()
                .label("Filter slope")
                .prefix("Slope · ")
                .placeholder(NOT_APPLICABLE)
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

    fn scope(&self, index: usize, band: &BandState) -> Select {
        let chosen = SCOPES.iter().position(|scope| *scope == band.scope);
        Select::new("band-scope", chosen)
            .kind(SelectStyle::Quiet)
            .framed()
            .label("Stereo scope")
            .prefix("Scope · ")
            .items(SCOPES.map(BandScope::full))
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
                .size(ControlSize::H28)
                .trailing_icon(Icon::CaretDown)
                .tooltip("Dynamic EQ is available on peaking bands only")
                .disabled()
                .into_any_element();
        }
        let state =
            window.use_keyed_state(("dynamics-open", index), cx, |_, cx| PopoverState::new(cx));
        let trigger = opener("band-dynamics", "Dyn", DYNAMICS_HELP, &state, cx)
            .when(band.dynamics.is_some(), Button::primary);
        let app = self.app.clone();
        Popover::new(("dynamics", index), trigger)
            .state(&state)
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
        let label = {
            let state = self.app.model(cx).state()?;
            let tag = channel_tag(band.channels, &state.channel_layout, state.channels);
            format!("Channels · {tag}")
        };
        let state =
            window.use_keyed_state(("channels-open", index), cx, |_, cx| PopoverState::new(cx));
        let trigger = opener(
            "band-channels",
            label,
            "Channels this band works on",
            &state,
            cx,
        );
        let app = self.app.clone();
        Some(
            Popover::new(("channels", index), trigger)
                .state(&state)
                .content(move |_, cx| channels_body(&app, index, cx)),
        )
    }

    /// The settings that can be hidden in Setup, and a hint when a hidden one is in use.
    fn optional(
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
            .then(|| self.scope(index, band));
        let dynamics = model.shows(AdvancedFeature::Dynamics);
        let channels = model.shows(AdvancedFeature::Channels);
        if slope.is_none() && stereo.is_none() && !dynamics && !channels && hint.is_none() {
            return None;
        }
        let marked = |selector: &'static str, control: AnyElement| {
            div()
                .flex()
                .flex_none()
                .debug_selector(|| selector.into())
                .child(control)
        };
        let gap = cx.theme().space.s8;
        let line = div()
            .debug_selector(|| "band-optional".into())
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap(gap)
            .children(slope.map(|slope| marked("band-slope", slope)))
            .children(stereo.map(|scope| marked("band-scope", scope.into_any_element())))
            .when(dynamics, |line| {
                line.child(marked(
                    "band-dynamics",
                    self.dynamics(index, band, window, cx),
                ))
            })
            .when(channels, |line| {
                line.children(
                    self.channels(index, band, window, cx)
                        .map(|channels| marked("band-channels", channels.into_any_element())),
                )
            })
            .children(hint.map(|hint| {
                explained(
                    "band-hint",
                    "In use on this band, but its control is hidden. Turn it on in Setup.",
                    Tag::new(hint).tone(TagTone::Boost),
                    cx,
                )
            }));
        Some(line)
    }

    /// The band bar and, under it, the line of settings that Setup can hide.
    fn tools(&self, add: Option<Div>, window: &mut Window, cx: &mut App) -> Div {
        let selected = self
            .app
            .model(cx)
            .selected_band()
            .map(|(index, band)| (index, band.clone()));
        let optional = selected
            .as_ref()
            .and_then(|(index, band)| self.optional(*index, band, window, cx));
        let bar = self.bar(selected.map(|(index, _)| index), cx);
        div()
            .debug_selector(|| "equalize-band-editor".into())
            .flex()
            .flex_col()
            .flex_none()
            .gap(tools_gap(window, cx))
            .child(bar.children(add.map(|add| div().flex_none().ml_auto().child(add))))
            .children(optional)
    }

    // ── The table ────────────────────────────────────────────────────────

    fn header(columns: Columns, t: &Tokens) -> Div {
        let inset = cell_inset(t);
        let figure = |name: &'static str, width: Pixels| {
            div()
                .flex_none()
                .w(width)
                .pr(inset)
                .text_right()
                .child(name)
        };
        table_line(t)
            .h(t.space.s24)
            .border_b(t.size.border)
            .border_color(t.border)
            .text_spec(t.role(TextRole::Tag))
            .child(div().flex_none().w(columns.number).child("#"))
            .child(div().flex_none().w(columns.switch).child("On"))
            .child(div().flex_1().min_w_0().pl(inset).child("Type"))
            .child(figure("Freq", columns.freq))
            .child(figure("Gain", columns.gain))
            .child(figure("Q", columns.q))
    }

    /// The number of a band, or how it is being listened to.
    fn number(&self, index: usize, selected: bool, cx: &App) -> Div {
        let t = cx.theme();
        let heard = self
            .app
            .model(cx)
            .audition()
            .filter(|heard| heard.band == index);
        let cell = div()
            .flex()
            .flex_none()
            .items_center()
            .text_spec(t.role(TextRole::MonoSmall))
            .text_color(if selected { t.text } else { t.text_muted });
        match heard {
            Some(heard) => cell.debug_selector(|| "band-heard".into()).child(
                icon(audition_icon(heard.mode))
                    .size(t.size.icon_sm)
                    .color(t.accent),
            ),
            None => cell.child((index + 1).to_string()),
        }
    }

    /// The type and the three values of a band, each edited where it stands.
    fn values(&self, index: usize, band: &BandState, selected: bool, cx: &App) -> [AnyElement; 4] {
        let t = cx.theme();
        let columns = Columns::of(t);
        let name = |field: &'static str| ElementId::from((field, index));
        let cell = |field: NumberField| field.quiet().when(selected, NumberField::framed);
        // The old selectors stay on the cells of the selected row.
        let marked = |selector: &'static str, width: Pixels, field: AnyElement| {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(width)
                .when(selected, |cell| cell.debug_selector(|| selector.into()))
                .child(field)
                .into_any_element()
        };
        let kind = TYPES.iter().position(|kind| *kind == band.band_type);
        let kind = Select::new("band-type", kind)
            .kind(SelectStyle::Quiet)
            .when(selected, Select::framed)
            .label("Filter type")
            .items(TYPES.map(BandType::full))
            .flex_1()
            .min_w_0()
            .on_change(self.on(move |model, choice: &usize| {
                if let Some(kind) = TYPES.get(*choice) {
                    model.set_band_type(index, *kind);
                }
            }));
        let freq = cell(NumberField::new(
            name("freq"),
            band.freq,
            freq_range(band.freq),
        ))
        .decimals(0)
        .format(|hz| at_right(&format::freq(hz), FREQ_CHARS))
        .color(freq_color(band.freq))
        .drag_speed(2.0)
        .min_width(columns.freq)
        .label("Frequency")
        .when(selected, |field| field.focus(&self.frequency));
        let gain = cell(NumberField::new(
            name("gain"),
            band.gain_db,
            stepped(&GAIN_DB, 0.1, 0.1),
        ))
        .signed()
        .format(|db| at_right(&format::gain(db), GAIN_CHARS))
        .min_width(columns.gain)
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
        let q = cell(NumberField::new(name("q"), band.q, q_range(band.q)))
            .decimals(2)
            .format(|q| at_right(&q_text(q), Q_CHARS))
            .drag_speed(0.02)
            .min_width(columns.q)
            .label("Q");
        [
            kind.into_any_element(),
            marked(
                "band-freq",
                columns.freq,
                as_gesture(freq, &self.app, move |model, hz| {
                    model.set_band_freq(index, hz);
                })
                .into_any_element(),
            ),
            marked("band-gain", columns.gain, gain),
            marked(
                "band-q",
                columns.q,
                as_gesture(q, &self.app, move |model, q| {
                    model.set_band_q(index, q);
                })
                .into_any_element(),
            ),
        ]
    }

    fn row(
        &self,
        index: usize,
        band: &BandState,
        selected: bool,
        window: &Window,
        cx: &App,
    ) -> Stateful<Div> {
        let t = cx.theme();
        let columns = Columns::of(t);
        let focus = self.rows.get(index);
        let switch = Toggle::new(
            "band-enabled",
            format!("Band {} enabled", index + 1),
            band.enabled,
        )
        .on_change(self.on(move |model, on: &bool| {
            model.set_band_enabled(index, Switch::from(*on));
        }));
        // A bypassed band steps back; its switch stays as it is, to bring it back.
        let dim = |cell: Div| cell.when(!band.enabled, |cell| cell.opacity(t.disabled_opacity));
        let select = {
            let app = self.app.clone();
            move |cx: &mut App| app.update(cx, |session| session.model.select_band(index))
        };
        table_line(t)
            .id(("band-row", index))
            .debug_selector(move || format!("band-chip-{index}"))
            .when_some(focus, Stateful::track_focus)
            .relative()
            .w_full()
            .h(t.height.row_compact)
            .border_b(t.size.border)
            .border_color(t.border)
            .role(Role::ListItem)
            .aria_label(format!("Band {}", index + 1))
            .aria_selected(selected)
            .when(selected, |row| {
                row.bg(t.accent_tint(Tint::Hover)).child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(t.size.rail_mark)
                        .bg(t.accent),
                )
            })
            // A press anywhere on the row selects its band, and the cell under it still gets it.
            .capture_any_mouse_down(move |_, _, cx| select(cx))
            .child(dim(self.number(index, selected, cx).w(columns.number)))
            .child(
                div()
                    .key_context(CELL_CONTEXT)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(t.space.s4)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .w(columns.switch)
                            .when(selected, |cell| {
                                cell.debug_selector(|| "band-enabled".into())
                            })
                            .child(switch),
                    )
                    .child(
                        dim(div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(t.space.s4))
                        .children(self.values(index, band, selected, cx)),
                    ),
            )
            .when(
                focus.is_some_and(|focus| kit::focus_visible(focus, window)),
                |row| {
                    row.child(
                        div()
                            .absolute()
                            .top(t.size.border)
                            .left(t.size.border)
                            .right(t.size.border)
                            .bottom(t.size.border)
                            .rounded(t.radius.small)
                            .border(t.size.focus_ring)
                            .border_color(t.focus_ring),
                    )
                },
            )
    }

    /// The header and the rows, which scroll under it.
    fn table(
        &mut self,
        arrangement: Arrangement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let model = self.app.model(cx);
        let selected = model.selected_band().map(|(index, _)| index);
        let connected = model.state().is_some();
        let bands = model.state().map_or_default(|state| state.bands.clone());
        self.rows.resize_with(bands.len(), || cx.focus_handle());
        self.rows = std::mem::take(&mut self.rows)
            .into_iter()
            .enumerate()
            .map(|(index, row)| row.tab_stop(Some(index) == selected))
            .collect();
        let wanted = selected.map(|index| (index, bands.len()));
        let reveal = std::mem::replace(&mut self.revealed, wanted) != wanted;
        // The keyboard does not stay behind on a row that is no longer the selected one.
        if reveal
            && self.rows.iter().any(|row| row.is_focused(window))
            && let Some(row) = selected.and_then(|index| self.rows.get(index)).cloned()
        {
            window.defer(cx, move |window, cx| window.focus(&row, cx));
        }

        let t = cx.theme();
        let row_h = t.height.row_compact;
        let rows: Vec<_> = bands
            .iter()
            .enumerate()
            .map(|(index, band)| {
                let is_selected = Some(index) == selected;
                self.row(index, band, is_selected, window, cx)
                    // Selected somewhere else, on the graph for one: scroll to it.
                    .when(reveal && is_selected, |row| {
                        row.child(
                            canvas(
                                |bounds, window, _| window.request_autoscroll(bounds),
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .size_full(),
                        )
                    })
            })
            .collect();
        let empty = bands.is_empty().then(|| {
            div()
                .debug_selector(|| "bands-empty".into())
                .flex()
                .items_center()
                .min_h(row_h)
                .px(t.space.s12)
                .text_spec(t.role(TextRole::Help))
                .child(if connected {
                    "No bands yet. Add one here, or double-click the graph."
                } else {
                    "Not connected"
                })
        });
        let body = ScrollArea::new("band-rows")
            .track(&self.scroll)
            .map(|body| match arrangement {
                Arrangement::Panel => body.flex_1().min_h_0(),
                // Five rows, and in a low window what the graph leaves of them.
                Arrangement::ToolsBeside | Arrangement::ToolsAbove => body
                    .h(row_h * ROWS_UNDER_GRAPH)
                    .min_h(row_h * ROWS_AT_LEAST),
            })
            .children(rows)
            .children(empty);
        div()
            .debug_selector(|| "equalize-band-strip".into())
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &SelectPrevious, window, cx| {
                this.act(
                    |model, index| model.select_band(index.saturating_sub(1)),
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.act(|model, index| model.select_band(index + 1), window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectFirst, window, cx| {
                this.act(|model, _| model.select_band(0), window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLast, window, cx| {
                this.act(
                    |model, _| {
                        let count = model.state().map_or(0, |state| state.bands.len());
                        model.select_band(count.saturating_sub(1));
                    },
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &RemoveSelected, window, cx| {
                if !in_gesture(cx) {
                    this.act(Model::remove_band, window, cx);
                }
            }))
            .on_action(cx.listener(Self::edit_frequency))
            .flex()
            .flex_col()
            .min_h_0()
            .child(Self::header(Columns::of(t), t))
            .child(body)
    }
}

impl Render for BandTable {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let arrangement = Arrangement::of(window, cx);
        let table = self.table(arrangement, window, cx);
        let (add, remove_all) = (self.add_button(cx), self.remove_all_button(cx));
        let note = div()
            .flex_none()
            .truncate()
            .text_spec(cx.theme().role(TextRole::Caption))
            .child(self.note(cx));
        let root = div()
            .debug_selector(|| "equalize-bands".into())
            .flex()
            .min_w_0()
            .min_h_0();
        match arrangement {
            Arrangement::Panel => {
                let tools = self.tools(Some(add), window, cx);
                let t = cx.theme();
                root.flex_col()
                    .flex_1()
                    .child(tools.mb(t.space.s12))
                    .child(table.flex_1())
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_between()
                            .gap(t.space.s8)
                            .h(t.height.row_compact)
                            .children(remove_all)
                            .child(note.ml_auto()),
                    )
            }
            Arrangement::ToolsBeside => {
                let tools = self.tools(None, window, cx);
                let t = cx.theme();
                root.gap(t.space.gutter)
                    .child(table.flex_none().w(t.size.panel_w))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(tools)
                            .child(div().flex_1().min_h(t.space.s8))
                            // The first to go where the column is too short.
                            .child(div().min_h_0().overflow_hidden().child(note.mb(t.space.s8)))
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(t.space.s8)
                                    .child(add)
                                    .children(remove_all),
                            ),
                    )
            }
            Arrangement::ToolsAbove => {
                let tools = self.tools(Some(add), window, cx);
                let gap = tools_gap(window, cx);
                let t = cx.theme();
                root.flex_col().gap(gap).child(tools).child(
                    div()
                        .flex()
                        .min_h_0()
                        .gap(t.space.gutter)
                        .child(table.flex_none().w(t.size.panel_w))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().flex().items_center().h(t.space.s24).child(note))
                                .children(remove_all),
                        ),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests;
