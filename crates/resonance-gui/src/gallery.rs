//! The kit gallery: every widget, in every state and size, on one scrolling page.
//!
//! It opens instead of the app when `RESONANCE_KIT_GALLERY` is set. It is the visual test
//! bed of the kit and the usage reference for the pages: each section builds its widgets
//! the way a page should.

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, Hsla, IntoElement, ParentElement, Pixels,
    Render, RenderOnce, ScrollHandle, ScrollStrategy, SharedString, Size, Styled, TaskExt,
    TitlebarOptions, UniformListScrollHandle, Window, WindowBounds, WindowDecorations,
    WindowOptions, div, point, prelude::FluentBuilder, px, size,
};

use crate::app::AppHandle;
use crate::icons::{Icon, icon};
use crate::kit::{
    Accordion, Align, Badge, Button, ButtonStyle, Card, Checkbox, Chip, Dialog, DialogAction,
    DialogLayer, Divider, EmptyState, Field, Fill, FormRow, IconButton, Kicker, Link, ListRow,
    Menu, MenuItem, Meter, MiniPlot, NumberField, Pill, PlotFill, Popover, PopoverState,
    ProgressBar, ScrollArea, SearchBox, SectionHead, Segmented, Select, SelectItem, SelectStyle,
    Series, Side, Sign, Slider, SliderRow, SliderStyle, Spinner, Tag, TagTone, TextInput,
    TextInputState, ToastTone, Toggle, VSlider, ValueRange, VirtualList, chrome, dialog,
    format_number, parse_number,
};
use crate::model::session::Startup;
use crate::model::startup::RunMode;
use crate::pages::levels::Levels;
use crate::pages::{Columns, WidthClass, WindowClass, columns_that_fit, page_frame, section};
use crate::theme::{self, ActiveTheme, ControlSize, TextRole, TextStyleExt, Theme, Tint, Tokens};

/// The mockup's render size.
const DEFAULT_SIZE: Size<Pixels> = size(px(1400.0), px(900.0));
/// Width of the caption at the left of a demo row.
const CAPTION_W: Pixels = px(92.0);
/// Height of the long lists.
const LIST_H: Pixels = px(212.0);

const PREAMP: ValueRange = ValueRange::new(-20.0, 20.0, 0.1);
const PERCENT: ValueRange = ValueRange::new(0.0, 100.0, 1.0);
/// Steps of 5, of 1 with Shift held.
const WIDTH: ValueRange = ValueRange::new(-100.0, 100.0, 5.0).fine_step(1.0);
const TONE: ValueRange = ValueRange::new(-8.0, 8.0, 1.0);
const HZ: ValueRange = ValueRange::new(20.0, 20_000.0, 1.0);
const GAIN: ValueRange = ValueRange::new(-40.0, 40.0, 0.1);
const Q: ValueRange = ValueRange::new(0.1, 10.0, 0.01);
const RECENT: ValueRange = ValueRange::new(1.0, 20.0, 1.0);

/// Filter types: name and chip code.
const KINDS: [(&str, &str); 7] = [
    ("Peaking", "PK"),
    ("Low shelf", "LS"),
    ("High shelf", "HS"),
    ("Low pass", "LP"),
    ("High pass", "HP"),
    ("Notch", "NO"),
    ("All pass", "AP"),
];

/// The tone columns of "Tune by ear": name, frequency, start value.
const TONES: [(&str, &str, f64); 8] = [
    ("Rumble", "60 Hz", 2.0),
    ("Bass", "150 Hz", 1.0),
    ("Warmth", "400 Hz", 0.0),
    ("Voice", "1 kHz", 0.0),
    ("Presence", "2.4 kHz", -1.0),
    ("Clarity", "6 kHz", 1.0),
    ("Sparkle", "12 kHz", 2.0),
    ("Air", "16 kHz", 1.0),
];

/// Plot heights the pages use: hero, tone curve, per-channel response, effect card.
const PLOT_HERO: Pixels = px(150.0);
const PLOT_TONE: Pixels = px(96.0);
const PLOT_CHANNELS: Pixels = px(120.0);
const PLOT_MINI: Pixels = px(64.0);

/// Saved profiles: name, meta line, tag.
const PROFILES: [(&str, &str, &str); 6] = [
    (
        "HD 650 · evening",
        "10 bands · −6.9 dB preamp · measurement bundled",
        "active",
    ),
    (
        "HD 650 · flat",
        "8 bands · −4.0 dB preamp",
        "mapped to 1 device",
    ),
    ("IEM · Moondrop Blessing", "9 bands · −5.5 dB preamp", ""),
    ("Speakers · room corrected", "6 bands · convolution IR", ""),
    ("FxSound · Music (import)", ".fac import · effects only", ""),
    ("APO · gaming (import)", "APO .txt import", ""),
];

const OVER_EAR: [&str; 22] = [
    "Sennheiser HD 600",
    "Sennheiser HD 650",
    "Sennheiser HD 800 S",
    "Beyerdynamic DT 770 Pro",
    "Beyerdynamic DT 880",
    "Beyerdynamic DT 990 Pro",
    "AKG K371",
    "AKG K701",
    "AKG K712 Pro",
    "Audio-Technica ATH-M50x",
    "Audio-Technica ATH-R70x",
    "Sony MDR-7506",
    "Sony WH-1000XM5",
    "Focal Clear",
    "Focal Utopia",
    "HiFiMAN Sundara",
    "HiFiMAN Arya",
    "Audeze LCD-2",
    "Audeze LCD-X",
    "Meze 99 Classics",
    "Philips SHP9500",
    "Philips Fidelio X2HR",
];

const IN_EAR: [&str; 8] = [
    "Moondrop Blessing 2",
    "Moondrop Aria",
    "Moondrop Kato",
    "7Hz Timeless",
    "Truthear Zero",
    "Etymotic ER2XR",
    "Etymotic ER4XR",
    "Apple AirPods Pro 2",
];

const SIZES: [(ControlSize, &str); 3] = [
    (ControlSize::H28, "Add band"),
    (ControlSize::H32, "Save as…"),
    (ControlSize::H36, "Start the test"),
];

/// Parses `WxH`, as given in `RESONANCE_WINDOW_SIZE`.
pub(crate) fn parse_size(text: &str) -> Option<Size<Pixels>> {
    let (width, height) = text.split_once('x')?;
    let side = |text: &str| {
        let side = text.trim().parse::<u16>().ok()?;
        (side > 0).then(|| px(f32::from(side)))
    };
    Some(size(side(width)?, side(height)?))
}

/// Opens the gallery window.
pub(crate) fn open(cx: &mut App) {
    let size = std::env::var("RESONANCE_WINDOW_SIZE")
        .ok()
        .and_then(|text| parse_size(&text))
        .unwrap_or(DEFAULT_SIZE);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        titlebar: Some(TitlebarOptions {
            title: Some("Resonance kit gallery".into()),
            ..TitlebarOptions::default()
        }),
        window_decorations: Some(WindowDecorations::Client),
        ..WindowOptions::default()
    };
    // Sample data: the gallery starts no daemon and saves no settings.
    let app = AppHandle::start(
        &Startup {
            run: RunMode::Demo,
            ..Startup::from_env()
        },
        cx,
    );
    cx.open_window(options, |window, cx| {
        cx.new(|cx| Gallery::new(app, window, cx))
    })
    .detach_and_log_err(cx);
}

/// Where a frequency sits across a plot: 20 Hz at the left edge, 20 kHz at the right.
fn log_x(hz: f64) -> f32 {
    ((hz / 20.0).log10() / 3.0) as f32
}

/// A made-up response in dB at `x` across a plot, for the curve specimens.
fn sample_db(x: f32) -> f32 {
    let l = 20f32.log10() + 3.0 * x;
    let bump = |centre: f32, width: f32| (-((l - centre) / width).powi(2)).exp();
    5.5 * bump(1.55, 0.45) - 1.2 + 3.5 * bump(3.45, 0.28) - 4.5 * bump(4.1, 0.22)
}

fn hz_text(hz: f64) -> String {
    if hz >= 1000.0 {
        format!("{:.2} kHz", hz / 1000.0)
    } else {
        format!("{hz:.0} Hz")
    }
}

fn db_text(db: f64, decimals: usize) -> String {
    format!("{} dB", format_number(db, decimals, Sign::Always))
}

fn percent_text(value: f64) -> String {
    format!("{value:.0}%")
}

struct Band {
    kind: usize,
    hz: f64,
    gain: f64,
    q: f64,
}

/// The mockup's ten sample bands.
fn sample_bands() -> Vec<Band> {
    [
        (1, 41.0, 4.7, 0.55),
        (2, 14216.0, -3.1, 1.33),
        (0, 285.0, -7.1, 0.40),
        (0, 81.0, 1.5, 1.69),
        (0, 2408.0, -2.8, 2.63),
        (0, 4129.0, 9.9, 3.92),
        (0, 7889.0, -12.6, 0.73),
        (0, 8600.0, 11.6, 2.25),
        (0, 52.0, 1.0, 0.96),
        (0, 1373.0, -3.5, 0.87),
    ]
    .into_iter()
    .map(|(kind, hz, gain, q)| Band { kind, hz, gain, q })
    .collect()
}

/// A labelled row of specimens.
#[derive(IntoElement)]
struct Demo {
    label: SharedString,
    children: Vec<AnyElement>,
}

impl Demo {
    fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            children: Vec::new(),
        }
    }
}

impl ParentElement for Demo {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Demo {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        div()
            .flex()
            .items_center()
            .gap(t.space.s12)
            .child(
                div()
                    .flex_none()
                    .w(CAPTION_W)
                    .text_spec(t.role(TextRole::Caption))
                    .child(self.label),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_wrap()
                    .items_center()
                    .min_w_0()
                    .gap(t.space.s8)
                    .children(self.children),
            )
    }
}

/// The body of the "Save as…" dialog.
struct NameForm {
    input: Entity<TextInputState>,
}

impl Render for NameForm {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Field::new("Profile name").stacked().child(
            TextInput::new(&self.input)
                .placeholder("Name")
                .label("Profile name")
                .select_on_focus(),
        )
    }
}

struct Gallery {
    dialogs: Entity<DialogLayer>,
    name_form: Entity<NameForm>,
    /// The last few callbacks, newest first: shows what the widgets reported.
    events: Vec<SharedString>,

    mode: usize,
    tab: usize,
    ab: usize,
    reference: bool,
    raw: bool,
    bounds: bool,
    dither: usize,
    listening: usize,
    linear_phase: bool,
    tray: bool,
    features: [bool; 5],

    preamp: f64,
    fidelity: f64,
    fidelity_on: bool,
    fidelity_open: bool,
    surround: f64,
    volume: f64,
    tones: [f64; 8],
    recent: f64,

    bands: Vec<Band>,
    band: usize,
    band_on: bool,
    solo: bool,

    name: Entity<TextInputState>,
    model: Entity<TextInputState>,
    filter: Entity<TextInputState>,
    search: Entity<TextInputState>,
    locked: Entity<TextInputState>,
    new_name: Entity<TextInputState>,

    device: Option<usize>,
    target: Option<usize>,
    tray_click: Option<usize>,
    profile: usize,
    speech_muted: bool,
    measurements: UniformListScrollHandle,
    page: ScrollHandle,
    /// Kept here so the trigger can show whether its popover is open.
    width_popover: Entity<PopoverState>,
    /// The shared Levels and A/B block, on sample data.
    levels: Entity<Levels>,
}

impl Gallery {
    fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field =
            |text: &'static str| cx.new(|cx| TextInputState::new(window, cx).with_text(text));
        let name = field("HD 650 · evening");
        let model = field("Sennheiser HD 650");
        let filter = field("");
        let search = field("");
        let locked = field("room-correction-L+R.wav");
        let new_name = field("HD 650 · evening (copy)");
        let name_form = cx.new(|_| NameForm {
            input: new_name.clone(),
        });
        Self {
            dialogs: cx.new(DialogLayer::new),
            name_form,
            events: Vec::new(),
            mode: 1,
            tab: 0,
            ab: 0,
            reference: true,
            raw: false,
            bounds: true,
            dither: 1,
            listening: 0,
            linear_phase: false,
            tray: true,
            features: [true, true, true, false, true],
            preamp: -6.9,
            fidelity: 72.0,
            fidelity_on: true,
            fidelity_open: false,
            surround: 50.0,
            volume: 85.0,
            tones: TONES.map(|(_, _, value)| value),
            recent: 5.0,
            bands: sample_bands(),
            band: 0,
            band_on: true,
            solo: false,
            name,
            model,
            filter,
            search,
            locked,
            new_name,
            device: Some(0),
            target: Some(1),
            tray_click: Some(0),
            profile: 0,
            speech_muted: true,
            measurements: UniformListScrollHandle::new(),
            page: ScrollHandle::new(),
            width_popover: cx.new(PopoverState::new),
            levels: cx.new(|cx| Levels::new(app, None, cx)),
        }
    }

    fn log(&mut self, event: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.events.insert(0, event.into());
        self.events.truncate(4);
        cx.notify();
    }

    fn selected_band(&mut self) -> Option<&mut Band> {
        self.bands.get_mut(self.band)
    }

    fn card(title: &'static str, note: &'static str, t: &Tokens) -> Card {
        Card::new()
            .kicker(Kicker::new(title).note(note))
            .body_gap(t.space.s12)
    }

    fn type_roles(cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let roles: [(TextRole, &str, &str); 21] = [
            (TextRole::Heading, "Heading", "Levels and A/B"),
            (TextRole::Wordmark, "Wordmark", "Resonance"),
            (TextRole::Power, "Power", "ON"),
            (TextRole::Caption, "Caption", "10 bands · minimum phase"),
            (TextRole::CardTitle, "CardTitle", "Listening test"),
            (
                TextRole::DialogTitle,
                "DialogTitle",
                "Shape sound on the graph",
            ),
            (TextRole::RowTitle, "RowTitle", "HD 650 · evening"),
            (
                TextRole::RowMeta,
                "RowMeta",
                "10 bands · −6.9 dB preamp · measurement bundled",
            ),
            (TextRole::Control, "Control", "Reference"),
            (
                TextRole::Help,
                "Help",
                "Restores the sparkle lost to lossy compression.",
            ),
            (
                TextRole::Body,
                "Body",
                "Every dot on the curve is an EQ band. Drag one to move it.",
            ),
            (TextRole::Tag, "Tag", "matched"),
            (TextRole::RailLabel, "RailLabel", "Equalize"),
            (TextRole::AbLetter, "AbLetter", "A"),
            (TextRole::MonoValue, "MonoValue", "+4.7 dB"),
            (TextRole::MonoControl, "MonoControl", "PK 285Hz"),
            (TextRole::MonoSmall, "MonoSmall", "12 dB/oct"),
            (TextRole::MonoMeter, "MonoMeter", "−7 dB"),
            (TextRole::MonoAxis, "MonoAxis", "1k"),
            (TextRole::Legend, "Legend", "treble"),
            (TextRole::Badge, "Badge", "6"),
        ];
        Self::card("Type", "one role per row of the type table", t)
            .body_gap(t.space.s8)
            .child(
                Demo::new("Kicker")
                    .child(Kicker::new("Equalizer").note("a section name and its note")),
            )
            .children(roles.map(|(role, name, sample)| {
                // The badge role is dark text for an accent fill: shown on one.
                if role == TextRole::Badge {
                    return Demo::new(name).child(Badge::new(sample));
                }
                Demo::new(name).child(div().text_spec(t.role(role)).child(sample))
            }))
    }

    fn colours(cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let swatch = |name: SharedString, color: Hsla| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(t.space.s4)
                .child(
                    div()
                        .w(t.size.toggle_w)
                        .h(t.size.icon_md + t.space.s8)
                        .rounded(t.radius.small)
                        .border(t.size.border)
                        .border_color(t.border)
                        .bg(color),
                )
                .child(div().text_spec(t.role(TextRole::MonoAxis)).child(name))
        };
        let steps = [
            "100", "200", "300", "400", "500", "600", "700", "800", "900",
        ];
        let ramp = |ramp: [Hsla; 9]| {
            steps
                .into_iter()
                .zip(ramp)
                .map(|(name, color)| swatch(name.into(), color))
                .collect::<Vec<_>>()
        };
        let named = |colors: &[(&'static str, Hsla)]| {
            colors
                .iter()
                .map(|(name, color)| swatch((*name).into(), *color))
                .collect::<Vec<_>>()
        };
        let tints = [
            ("hover", Tint::Hover),
            ("active", Tint::Active),
            ("pressed", Tint::Pressed),
            ("segment", Tint::Segment),
            ("halo", Tint::Halo),
            ("select", Tint::Selection),
            ("outline", Tint::Outline),
        ];
        Self::card("Colour", "the active theme's tokens", t)
            .child(Demo::new("Neutral").children(ramp(t.neutral.to_array())))
            .child(Demo::new("Accent").children(ramp(t.accent_ramp.to_array())))
            .child(Demo::new("Surfaces").children(named(&[
                ("bg", t.bg),
                ("card", t.card),
                ("surface", t.surface),
                ("well", t.well),
                ("popover", t.popover),
            ])))
            .child(Demo::new("Signals").children(named(&[
                ("accent", t.accent),
                ("boost", t.boost),
                ("cut", t.cut),
                ("result", t.highlight),
                ("warn", t.warn),
            ])))
            .child(Demo::new("Lines, text").children(named(&[
                ("border", t.border),
                ("strong", t.border_strong),
                ("divider", t.divider),
                ("text", t.text),
                ("secondary", t.text_secondary),
                ("muted", t.text_muted),
                ("accent ink", t.accent_ink),
            ])))
            // Each of them reads on the card and on the page at 4.5 to 1 or better.
            .child(
                Demo::new("Text colours").children(
                    [
                        ("Names and values", t.text),
                        ("Labels and help", t.text_secondary),
                        ("Off, empty, placeholder", t.text_muted),
                        ("Accent as text", t.accent_ink),
                    ]
                    .map(|(words, color)| {
                        div()
                            .text_spec(t.role(TextRole::Body))
                            .text_color(color)
                            .child(words)
                    }),
                ),
            )
            .child(
                Demo::new("Accent tints")
                    .children(tints.map(|(name, tint)| swatch(name.into(), t.accent_tint(tint)))),
            )
            .child(
                Demo::new("Gain").children(
                    [-12.0, -6.0, -3.0, 0.0, 3.0, 6.0, 12.0].map(|db| {
                        swatch(format_number(db, 0, Sign::Always).into(), t.gain_color(db))
                    }),
                ),
            )
            .child(
                Demo::new("Frequency").children(
                    [
                        ("31", 31.0),
                        ("125", 125.0),
                        ("500", 500.0),
                        ("2k", 2000.0),
                        ("8k", 8000.0),
                        ("16k", 16000.0),
                    ]
                    .map(|(name, hz)| swatch(name.into(), theme::freq_color(hz))),
                ),
            )
            .child(
                Demo::new("Channels").children(
                    ["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR"]
                        .into_iter()
                        .enumerate()
                        .map(|(index, name)| swatch(name.into(), t.channel_color(index))),
                ),
            )
    }

    fn buttons(cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let styles = [
            ("Primary", ButtonStyle::Primary),
            ("Secondary", ButtonStyle::Secondary),
            ("Ghost", ButtonStyle::Ghost),
            ("Danger", ButtonStyle::Danger),
            ("Danger ghost", ButtonStyle::DangerGhost),
            // An action inside a line of text: the clip line, the status bar.
            ("Text", ButtonStyle::Text),
        ];
        let said = |what: &'static str| {
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.log(what, cx))
        };
        Self::card("Buttons", "six styles · heights 28, 32 and 36", t)
            .children(styles.map(|(name, style)| {
                Demo::new(name).children(SIZES.into_iter().enumerate().map(
                    |(index, (size, label))| {
                        Button::new((name, index), label)
                            .style(style)
                            .size(size)
                            .on_click(said("Button clicked"))
                    },
                ))
            }))
            .child(
                Demo::new("With icons")
                    .child(
                        Button::new("add-band", "Add band")
                            .primary()
                            .icon(Icon::Plus)
                            .on_click(said("Add band")),
                    )
                    .child(
                        Button::new("save", "Save as…")
                            .primary()
                            .size(ControlSize::H32)
                            .icon(Icon::FloppyDisk)
                            .on_click(said("Save as")),
                    )
                    .child(
                        Button::new("import", "Import it")
                            .trailing_icon(Icon::ArrowRight)
                            .on_click(said("Import it")),
                    )
                    .child(
                        Button::new("effects", "Effects")
                            .size(ControlSize::H32)
                            .icon(Icon::SlidersHorizontal)
                            .tooltip("Open the Effects page")
                            .on_click(said("Effects")),
                    ),
            )
            .child(
                Demo::new("Disabled").children(styles.into_iter().enumerate().map(
                    |(index, (name, style))| {
                        Button::new(("disabled", index), name)
                            .style(style)
                            .disabled()
                    },
                )),
            )
            .child(
                Demo::new("Full width").child(
                    div().flex_1().child(
                        Button::new("start", "Start the test")
                            .primary()
                            .size(ControlSize::H36)
                            .icon(Icon::Play)
                            .full_width()
                            .on_click(said("Start the test")),
                    ),
                ),
            )
            .child(
                Demo::new("Icon buttons")
                    .child(
                        IconButton::new("undo", Icon::ArrowCounterClockwise, "Undo")
                            .on_click(said("Undo")),
                    )
                    .child(IconButton::new("redo", Icon::ArrowClockwise, "Redo").disabled())
                    .child(Divider::vertical())
                    .child(
                        IconButton::new("solo", Icon::Ear, "Solo this band")
                            .bordered()
                            .on_click(said("Solo")),
                    )
                    .child(
                        IconButton::new("solo-on", Icon::Ear, "Stop the solo")
                            .bordered()
                            .selected()
                            .on_click(said("Solo off")),
                    )
                    .child(
                        IconButton::new("remove", Icon::X, "Remove band")
                            .bordered()
                            .on_click(said("Remove band")),
                    )
                    .child(
                        IconButton::new("delete", Icon::Trash, "Delete profile")
                            .danger()
                            .on_click(said("Delete")),
                    )
                    .child(Divider::vertical())
                    .child(
                        IconButton::new("plus", Icon::Plus, "Raise")
                            .bordered()
                            .small()
                            .on_click(said("Raise")),
                    )
                    .child(
                        IconButton::new("minus", Icon::Minus, "Lower")
                            .bordered()
                            .small()
                            .on_click(said("Lower")),
                    ),
            )
            .child(
                Demo::new("Links")
                    .child(Link::new(
                        "wiki",
                        "Wiki",
                        concat!(env!("CARGO_PKG_REPOSITORY"), "/wiki"),
                    ))
                    .child(Link::new(
                        "roadmap",
                        "Roadmap",
                        concat!(env!("CARGO_PKG_REPOSITORY"), "/blob/master/docs/ROADMAP.md"),
                    )),
            )
    }

    fn toggles(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let radio = |id: &'static str,
                     labels: &[&'static str],
                     selected: usize,
                     size: ControlSize,
                     set: fn(&mut Self, usize)| {
            labels
                .iter()
                .enumerate()
                .map(|(index, label)| {
                    Pill::new((id, index), *label, index == selected)
                        .size(size)
                        .on_change(cx.listener(move |this, _, _, cx| {
                            set(this, index);
                            cx.notify();
                        }))
                })
                .collect::<Vec<_>>()
        };
        Self::card("Pills, segments, switches", "two-state controls", t)
            .child(
                Demo::new("Pills")
                    .child(
                        Pill::new("reference", "Reference", self.reference)
                            .icon(Icon::Waveform)
                            .on_change(cx.listener(|this, on, _, cx| {
                                this.reference = *on;
                                this.log(format!("Reference {on}"), cx);
                            })),
                    )
                    .child(Pill::new("raw", "Raw", self.raw).on_change(cx.listener(
                        |this, on, _, cx| {
                            this.raw = *on;
                            cx.notify();
                        },
                    )))
                    .child(
                        Pill::new("bounds", "Bounds", self.bounds)
                            .tooltip("Shade the preferred range around the target")
                            .on_change(cx.listener(|this, on, _, cx| {
                                this.bounds = *on;
                                cx.notify();
                            })),
                    )
                    .child(Pill::new("pill-off", "Disabled", false).disabled())
                    .child(Pill::new("pill-on", "Disabled on", true).disabled()),
            )
            .child(Demo::new("Pills, 28").children(radio(
                "dither",
                &["Off", "16", "20", "24"],
                self.dither,
                ControlSize::H28,
                |this, index| this.dither = index,
            )))
            .child(Demo::new("Pills, 32").children(radio(
                "listening",
                &["Headphones", "Speakers"],
                self.listening,
                ControlSize::H32,
                |this, index| this.listening = index,
            )))
            .child(
                Demo::new("Segmented")
                    .child(
                        Segmented::new("mode", self.mode)
                            .label("Mode")
                            .option("Simple")
                            .option("Advanced")
                            .on_change(cx.listener(|this, index, _, cx| {
                                this.mode = *index;
                                this.log(format!("Mode {index}"), cx);
                            })),
                    )
                    .child(
                        Segmented::new("tabs", self.tab)
                            .label("Tune")
                            .size(ControlSize::H32)
                            .icon_option(Icon::MagicWand, "Tune for me")
                            .icon_option(Icon::Faders, "Tune by ear")
                            .on_change(cx.listener(|this, index, _, cx| {
                                this.tab = *index;
                                cx.notify();
                            })),
                    )
                    .child(
                        Segmented::new("segmented-off", 0)
                            .option("A")
                            .option("B")
                            .disabled(),
                    ),
            )
            .child(
                Demo::new("Full width").child(
                    Segmented::new("ab", self.ab)
                        .label("A/B compare")
                        .option("A")
                        .option("B")
                        .option("Bypass")
                        .full_width()
                        .on_change(cx.listener(|this, index, _, cx| {
                            this.ab = *index;
                            cx.notify();
                        })),
                ),
            )
            .child(
                Demo::new("Switch")
                    .child(
                        Toggle::new("linear", "Linear phase", self.linear_phase).on_change(
                            cx.listener(|this, on, _, cx| {
                                this.linear_phase = *on;
                                this.log(format!("Linear phase {on}"), cx);
                            }),
                        ),
                    )
                    .child(
                        Toggle::new("tray", "Start tray at login", self.tray).on_change(
                            cx.listener(|this, on, _, cx| {
                                this.tray = *on;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(Toggle::new("switch-off", "Disabled", false).disabled())
                    .child(Toggle::new("switch-on", "Disabled on", true).disabled()),
            )
            .child(
                Demo::new("Checkbox")
                    .child(Checkbox::new("check-off", "Disabled", false).disabled())
                    .child(Checkbox::new("check-on", "Disabled on", true).disabled()),
            )
            .children(
                [
                    "Filter slope column (12/24/48 dB/oct)",
                    "Stereo scope column (Mid/Side)",
                    "Dynamic EQ (level-driven bands)",
                    "Output dither section",
                    "Convolution (WAV impulse response)",
                ]
                .into_iter()
                .zip(self.features)
                .enumerate()
                .map(|(index, (label, checked))| {
                    Checkbox::new(("feature", index), label, checked).on_change(cx.listener(
                        move |this, checked, _, cx| {
                            if let Some(feature) = this.features.get_mut(index) {
                                *feature = *checked;
                            }
                            cx.notify();
                        },
                    ))
                }),
            )
    }

    fn sliders(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let value = |text: String| {
            div()
                .flex_none()
                .w(t.size.toggle_w + t.space.s8)
                .text_spec(t.role(TextRole::MonoSmall))
                .child(text)
        };
        let columns = TONES.into_iter().zip(self.tones).enumerate().map(
            |(index, ((name, frequency, _), tone))| {
                let nudge = |by: f64| {
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        if let Some(tone) = this.tones.get_mut(index) {
                            *tone = TONE.clamp(*tone + by);
                        }
                        cx.notify();
                    })
                };
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .gap(t.space.s8)
                    .child(
                        div()
                            .text_spec(t.role(TextRole::MonoMeter))
                            .text_color(t.sign_color(tone))
                            .child(db_text(tone, 0)),
                    )
                    .child(
                        IconButton::new(("up", index), Icon::Plus, format!("Raise {name}"))
                            .bordered()
                            .small()
                            .on_click(nudge(1.0)),
                    )
                    .child(
                        VSlider::new(("tone", index), tone, TONE)
                            .label(name)
                            .default_value(0.0)
                            .on_begin(cx.listener(move |this, _, _, cx| {
                                this.log(format!("{name} begin"), cx);
                            }))
                            .on_change(cx.listener(move |this, value, _, cx| {
                                if let Some(tone) = this.tones.get_mut(index) {
                                    *tone = *value;
                                }
                                this.log(format!("{name} change {}", db_text(*value, 0)), cx);
                            }))
                            .on_end(cx.listener(move |this, value, _, cx| {
                                this.log(format!("{name} end {}", db_text(*value, 0)), cx);
                            })),
                    )
                    .child(
                        IconButton::new(("down", index), Icon::Minus, format!("Lower {name}"))
                            .bordered()
                            .small()
                            .on_click(nudge(-1.0)),
                    )
                    .child(
                        div()
                            .text_spec(t.role(TextRole::Control))
                            .text_color(t.text)
                            .child(name),
                    )
                    .child(div().text_spec(t.role(TextRole::MonoAxis)).child(frequency))
            },
        );
        Self::card("Sliders", "drag · wheel · arrows · double-click resets", t)
            .child(
                Demo::new("Preamp")
                    .child(
                        Slider::new("preamp", self.preamp, PREAMP)
                            .fill(Fill::FromZero)
                            .default_value(0.0)
                            .label("Preamp")
                            .w(t.size.vtrack_h)
                            .on_begin(cx.listener(|this, value, _, cx| {
                                this.log(format!("Preamp begin {}", db_text(*value, 1)), cx);
                            }))
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.preamp = *value;
                                this.log(format!("Preamp change {}", db_text(*value, 1)), cx);
                            }))
                            .on_end(cx.listener(|this, value, _, cx| {
                                this.log(format!("Preamp end {}", db_text(*value, 1)), cx);
                            })),
                    )
                    .child(
                        NumberField::new("preamp-value", self.preamp, PREAMP)
                            .unit("dB")
                            .label("Preamp")
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.preamp = *value;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                Demo::new("Effect")
                    .child(
                        Slider::new("fidelity", self.fidelity, PERCENT)
                            .kind(SliderStyle::Large)
                            .default_value(50.0)
                            .label("Fidelity")
                            .flex_1()
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.fidelity = *value;
                                cx.notify();
                            })),
                    )
                    .child(value(percent_text(self.fidelity))),
            )
            .child(
                Demo::new("Width")
                    .child(
                        Slider::new("surround", self.surround, WIDTH)
                            .fill(Fill::FromZero)
                            .default_value(0.0)
                            .label("Surround")
                            .flex_1()
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.surround = *value;
                                cx.notify();
                            })),
                    )
                    .child(value(format!(
                        "{}%",
                        format_number(self.surround, 0, Sign::Always)
                    ))),
            )
            .child(
                Demo::new("Mixer")
                    .child(
                        Slider::new("volume", self.volume, PERCENT)
                            .default_value(100.0)
                            .label("Spotify volume")
                            .flex_1()
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.volume = *value;
                                cx.notify();
                            })),
                    )
                    .child(value(percent_text(self.volume))),
            )
            .child(
                Demo::new("Switched off")
                    .child(
                        Slider::new("loudness", 30.0, PERCENT)
                            .kind(SliderStyle::Large)
                            .muted()
                            .label("Loudness")
                            .flex_1(),
                    )
                    .child(value(percent_text(30.0))),
            )
            .child(
                Demo::new("Disabled")
                    .child(Slider::new("slider-off", 40.0, PERCENT).disabled().flex_1())
                    .child(value(percent_text(40.0))),
            )
            .child(Divider::horizontal())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s4)
                    .children(columns)
                    .child(Divider::vertical().length(t.size.vtrack_h))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .items_center()
                            .gap(t.space.s8)
                            .child(VSlider::new("tone-off", -3.0, TONE).disabled())
                            .child(div().text_spec(t.role(TextRole::Caption)).child("Disabled")),
                    ),
            )
    }

    fn inspector(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let band = self.bands.get(self.band);
        let (kind, hz, gain, q) = band.map_or((0, 1000.0, 0.0, 1.0), |band| {
            (band.kind, band.hz, band.gain, band.q)
        });
        let chips = self.bands.iter().enumerate().map(|(index, band)| {
            let code = KINDS.get(band.kind).map_or("PK", |(_, code)| *code);
            Chip::new(("band", index), format!("{code} {:.0}Hz", band.hz))
                .index(index + 1)
                .value(
                    format_number(band.gain, 1, Sign::Always),
                    t.sign_color(band.gain),
                )
                .when(index == self.band, Chip::selected)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.band = index;
                    this.log(format!("Band {} selected", index + 1), cx);
                }))
        });
        let strip = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(t.space.s10)
            .child(Badge::new((self.band + 1).to_string()))
            .child(
                Toggle::new("band-on", "Band enabled", self.band_on).on_change(cx.listener(
                    |this, on, _, cx| {
                        this.band_on = *on;
                        cx.notify();
                    },
                )),
            )
            .child(
                Select::new("band-kind", Some(kind))
                    .kind(SelectStyle::Mono)
                    .label("Filter type")
                    .items(KINDS.map(|(name, _)| name))
                    .on_change(cx.listener(|this, index, _, cx| {
                        if let Some(band) = this.selected_band() {
                            band.kind = *index;
                        }
                        this.log(format!("Filter type {index}"), cx);
                    })),
            )
            .child(
                Field::new("Freq").child(
                    NumberField::new("band-hz", hz, HZ)
                        .format(hz_text)
                        .drag_speed(2.0)
                        .min_width(t.size.toggle_w * 2.0)
                        .label("Frequency")
                        .on_begin(cx.listener(|this, _, _, cx| this.log("Frequency begin", cx)))
                        .on_change(cx.listener(|this, value, _, cx| {
                            if let Some(band) = this.selected_band() {
                                band.hz = *value;
                            }
                            this.log(format!("Frequency change {}", hz_text(*value)), cx);
                        }))
                        .on_end(cx.listener(|this, _, _, cx| this.log("Frequency end", cx))),
                ),
            )
            .child(
                Field::new("Gain").child(
                    NumberField::new("band-gain", gain, GAIN)
                        .unit("dB")
                        .signed()
                        .label("Gain")
                        .on_change(cx.listener(|this, value, _, cx| {
                            if let Some(band) = this.selected_band() {
                                band.gain = *value;
                            }
                            this.log(format!("Gain change {}", db_text(*value, 1)), cx);
                        })),
                ),
            )
            .child(
                Field::new("Q").child(
                    NumberField::new("band-q", q, Q)
                        .decimals(2)
                        .label("Q")
                        .on_change(cx.listener(|this, value, _, cx| {
                            if let Some(band) = this.selected_band() {
                                band.q = *value;
                            }
                            cx.notify();
                        })),
                ),
            )
            .child(Divider::vertical())
            .child(
                Field::new("Slope").child(
                    NumberField::new("band-slope", 12.0, ValueRange::new(12.0, 48.0, 12.0))
                        .decimals(0)
                        .unit("dB/oct")
                        .disabled(),
                ),
            )
            .child(div().flex_1())
            .child(
                IconButton::new(
                    "band-solo",
                    Icon::Ear,
                    if self.solo {
                        "Stop the solo"
                    } else {
                        "Solo this band"
                    },
                )
                .bordered()
                .when(self.solo, IconButton::selected)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.solo = !this.solo;
                    cx.notify();
                })),
            )
            .child(
                IconButton::new("band-remove", Icon::X, "Remove band")
                    .bordered()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.bands.len() > 1 && this.band < this.bands.len() {
                            this.bands.remove(this.band);
                            this.band = this.band.min(this.bands.len() - 1);
                        }
                        this.log("Band removed", cx);
                    })),
            )
            .child(
                Button::new("band-add", "Add band")
                    .primary()
                    .icon(Icon::Plus)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bands.push(Band {
                            kind: 0,
                            hz: 1000.0,
                            gain: 0.0,
                            q: 1.0,
                        });
                        this.band = this.bands.len() - 1;
                        this.log("Band added", cx);
                    })),
            );
        Card::new()
            .tall_head()
            .kicker(Kicker::new("Equalizer").note("10 bands · minimum phase"))
            .head_right(
                Pill::new("head-reference", "Reference", self.reference)
                    .icon(Icon::Waveform)
                    .on_change(cx.listener(|this, on, _, cx| {
                        this.reference = *on;
                        cx.notify();
                    })),
            )
            .head_right(
                Pill::new("head-bounds", "Bounds", self.bounds).on_change(cx.listener(
                    |this, on, _, cx| {
                        this.bounds = *on;
                        cx.notify();
                    },
                )),
            )
            .head_right(
                Button::new("auto-eq", "Auto-EQ")
                    .primary()
                    .icon(Icon::MagicWand)
                    .on_click(cx.listener(|this, _, _, cx| this.log("Auto-EQ", cx))),
            )
            .body_gap(t.space.s12)
            .child(strip)
            .child(
                ScrollArea::new("chips")
                    .horizontal()
                    .child(div().flex().gap(t.space.s8).pb(t.space.s10).children(chips)),
            )
    }

    fn text_fields(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let typed = self.name.read(cx).text();
        Self::card("Text", "caret · selection · clipboard · IME", t)
            .child(
                Demo::new("Input").child(
                    TextInput::new(&self.name)
                        .placeholder("Profile name")
                        .label("Profile name")
                        .w(t.size.dialog_w / 2.0)
                        .on_change(cx.listener(|this, text, _, cx| {
                            this.log(format!("Name change “{text}”"), cx);
                        }))
                        .on_submit(cx.listener(|this, text, _, cx| {
                            this.log(format!("Name submit “{text}”"), cx);
                        })),
                ),
            )
            .child(
                Demo::new("Typed").child(div().text_spec(t.role(TextRole::MonoSmall)).child(typed)),
            )
            .child(
                Demo::new("Large, 36").child(
                    TextInput::new(&self.model)
                        .size(ControlSize::H36)
                        .leading_icon(Icon::MagnifyingGlass)
                        .placeholder("Type your headphone model")
                        .label("Headphone model")
                        .trailing(Tag::new("matched").tone(TagTone::Boost))
                        .select_on_focus()
                        .flex_1(),
                ),
            )
            .child(
                Demo::new("Search, 36").child(
                    SearchBox::new(&self.search)
                        .size(ControlSize::H36)
                        .placeholder("Search measurements")
                        .on_submit(cx.listener(|this, text, _, cx| {
                            this.log(format!("Search submit “{text}”"), cx);
                        }))
                        .flex_1(),
                ),
            )
            .child(
                Demo::new("Disabled").child(
                    TextInput::new(&self.locked)
                        .label("Impulse response")
                        .disabled()
                        .w(t.size.dialog_w / 2.0),
                ),
            )
    }

    fn status(cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let meter = |name: &'static str, level: f32, peak: f32, text: &'static str| {
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap(t.space.s8)
                .child(div().text_spec(t.role(TextRole::Caption)).child(name))
                .child(Meter::new(level).peak(peak).flex_1())
                .child(div().text_spec(t.role(TextRole::MonoMeter)).child(text))
        };
        Self::card("Status", "tags · meters · progress", t)
            .child(
                Demo::new("Tags")
                    .child(Tag::new("idle"))
                    .child(Tag::new("active").tone(TagTone::Boost))
                    .child(Tag::new("no clipping").tone(TagTone::Boost))
                    .child(Tag::new("measurement bundled").tone(TagTone::Accent))
                    .child(Tag::new("unsaved changes").tone(TagTone::Warn)),
            )
            .child(
                Demo::new("Badges")
                    .child(Badge::new("1"))
                    .child(Badge::new("6"))
                    .child(Badge::new("10"))
                    .child(Divider::vertical().length(t.size.badge))
                    .child(Kicker::new("Applications").note("per-app volume")),
            )
            .child(
                Demo::new("Chips")
                    .child(
                        Chip::new("chip-idle", "PK 285Hz")
                            .index(3)
                            .value("−7.1", t.cut),
                    )
                    .child(
                        Chip::new("chip-selected", "LS 41Hz")
                            .index(1)
                            .value("+4.7", t.boost)
                            .selected(),
                    )
                    .child(
                        Chip::new("chip-off", "PK 81Hz")
                            .index(4)
                            .value("+1.5", t.boost)
                            .disabled(),
                    ),
            )
            .child(
                Demo::new("Meters")
                    .child(meter("in", 0.62, 0.8, "−7 dB"))
                    .child(meter("out", 0.38, 0.55, "−19 dB")),
            )
            .child(
                Demo::new("Progress")
                    .child(ProgressBar::new(0.375).flex_1())
                    .child(div().text_spec(t.role(TextRole::MonoMeter)).child("3 / 8")),
            )
            .child(
                Demo::new("Spinner")
                    .child(Spinner::new())
                    .child(Spinner::new().size(t.size.icon_nav))
                    .child(
                        div()
                            .text_spec(t.role(TextRole::Help))
                            .child("Fetching the measurement…"),
                    ),
            )
            .child(Demo::new("Divider").child(div().flex_1().child(Divider::horizontal())))
    }

    fn curves(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        // A point every few pixels draws as a smooth line.
        let response = |scale: f32| {
            (0..=160_u8).map(move |step| {
                let x = f32::from(step) / 160.0;
                (x, sample_db(x) * scale)
            })
        };
        // One point above each slider column, and the end values out to the edges.
        let columns = self.tones.len() as f32;
        let edge = |x: f32, db: Option<&f64>| db.map(|db| (x, *db as f32));
        let tones = edge(0.0, self.tones.first())
            .into_iter()
            .chain(
                self.tones
                    .iter()
                    .enumerate()
                    .map(move |(column, db)| ((column as f32 + 0.5) / columns, *db as f32)),
            )
            .chain(edge(1.0, self.tones.last()));
        Self::card(
            "Curves",
            "read-only plots · the tone curve follows the sliders",
            t,
        )
        .child(
            Demo::new("Hero").child(
                MiniPlot::new("plot-hero")
                    .label("What the equalizer is doing right now")
                    .series(
                        Series::new(response(1.0))
                            .fill(PlotFill::ToBottom, t.accent_tint(Tint::CurveFill)),
                    )
                    .guides([100.0, 1000.0, 10_000.0].map(log_x))
                    .mark(log_x(60.0), "bass")
                    .mark(log_x(800.0), "mids")
                    .mark(log_x(8000.0), "treble")
                    .flex_1()
                    .h(PLOT_HERO),
            ),
        )
        .child(
            Demo::new("Tone").child(
                MiniPlot::new("plot-tone")
                    .label("Tone curve")
                    .series(
                        Series::new(tones)
                            .smooth()
                            .fill(PlotFill::ToZero, t.accent_tint(Tint::Hover)),
                    )
                    .range_db(-10.0, 10.0)
                    .flex_1()
                    .h(PLOT_TONE),
            ),
        )
        .child(
            Demo::new("Channels").child(
                MiniPlot::new("plot-channels")
                    .label("Per-channel response")
                    .series(Series::new(response(1.0)).color(t.channel_color(0)))
                    .series(
                        Series::new(response(0.85))
                            .color(t.channel_color(1))
                            .dashed(),
                    )
                    .range_db(-14.0, 14.0)
                    .flex_1()
                    .h(PLOT_CHANNELS),
            ),
        )
        .child(
            Demo::new("Mini")
                .child(
                    MiniPlot::new("plot-mini")
                        .label("Fidelity")
                        .series(
                            Series::new([(0.0, 0.0), (0.6, 0.0), (1.0, 5.0)])
                                .width(t.size.curve_thin)
                                .fill(PlotFill::ToBottom, t.accent_ramp.s900),
                        )
                        .range_db(-6.0, 12.0)
                        .flex_1()
                        .h(PLOT_MINI),
                )
                .child(
                    MiniPlot::new("plot-empty")
                        .label("Nothing loaded")
                        .no_zero_line()
                        .flex_1()
                        .h(PLOT_MINI),
                ),
        )
    }

    fn floating(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let said = |what: &'static str| {
            let this = cx.entity();
            move |_: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.log(what, cx))
        };
        let mut targets = Select::new("target", self.target)
            .label("Headphone")
            .leading_icon(Icon::Headphones)
            .placeholder("Pick a headphone")
            .searchable()
            .section("Over-ear");
        targets = targets.items(OVER_EAR).section("In-ear").items(IN_EAR);
        let surround = self.surround;
        let on_surround = cx.listener(|this, value: &f64, _, cx| {
            this.surround = *value;
            cx.notify();
        });
        let bounds = self.bounds;
        let on_bounds = cx.listener(|this, on: &bool, _, cx| {
            this.bounds = *on;
            cx.notify();
        });
        Self::card(
            "Select, menu, popover",
            "open with the mouse or the keyboard",
            t,
        )
        .child(
            Demo::new("Device").child(
                Select::new("device", self.device)
                    .label("Output device")
                    .leading_icon(Icon::SpeakerHigh)
                    .item(
                        SelectItem::new("D1 24-bit DAC")
                            .meta("Digital Stereo (IEC958)")
                            .icon(Icon::Usb),
                    )
                    .item(
                        SelectItem::new("Monitor HDMI/DP Audio")
                            .meta("Digital Stereo")
                            .icon(Icon::Monitor),
                    )
                    .item(
                        SelectItem::new("Scarlett 2i2 USB")
                            .meta("unplugged")
                            .icon(Icon::Usb)
                            .disabled(),
                    )
                    .on_change(cx.listener(|this, index, _, cx| {
                        this.device = Some(*index);
                        this.log(format!("Device {index}"), cx);
                    })),
            ),
        )
        .child(
            Demo::new("Long, search").child(targets.on_change(cx.listener(
                |this, index, _, cx| {
                    this.target = Some(*index);
                    this.log(format!("Headphone {index}"), cx);
                },
            ))),
        )
        .child(
            Demo::new("Plain")
                .child(
                    Select::new("tray-click", self.tray_click)
                        .label("Tray left click")
                        .items(["Toggle window", "Open menu", "Toggle power"])
                        .on_change(cx.listener(|this, index, _, cx| {
                            this.tray_click = Some(*index);
                            cx.notify();
                        })),
                )
                .child(
                    Select::new("select-empty", None)
                        .placeholder("— none —")
                        .items(["HD 650 · evening", "HD 650 · flat"]),
                )
                .child(
                    Select::new("select-off", Some(0))
                        .items(["Disabled"])
                        .disabled(),
                ),
        )
        .child(
            Demo::new("Menu")
                .child(
                    Menu::new(
                        "more",
                        IconButton::new("more-button", Icon::DotsThree, "More actions"),
                    )
                    .item(
                        MenuItem::new("Rename…")
                            .icon(Icon::Pencil)
                            .on_click(said("Menu: rename")),
                    )
                    .item(
                        MenuItem::new("Duplicate")
                            .icon(Icon::Copy)
                            .on_click(said("Menu: duplicate")),
                    )
                    .item(
                        MenuItem::new("Map to this device")
                            .icon(Icon::Usb)
                            .disabled()
                            .tooltip("No device is connected"),
                    )
                    .separator()
                    .item(
                        MenuItem::new("Delete")
                            .icon(Icon::Trash)
                            .danger()
                            .on_click(said("Menu: delete")),
                    ),
                )
                .child(
                    Menu::new(
                        "context",
                        div()
                            .px(t.space.s12)
                            .py(t.space.s8)
                            .rounded(t.radius.control)
                            .border(t.size.border)
                            .border_dashed()
                            .border_color(t.border_strong)
                            .text_spec(t.role(TextRole::Help))
                            .child("Right-click here"),
                    )
                    .context()
                    .item(
                        MenuItem::new("Add band here")
                            .icon(Icon::Plus)
                            .on_click(said("Context: add band")),
                    )
                    .item(
                        MenuItem::new("Reset the view")
                            .icon(Icon::ArrowCounterClockwise)
                            .on_click(said("Context: reset")),
                    ),
                ),
        )
        .child(
            Demo::new("Popover")
                .child(
                    Popover::new(
                        "width",
                        Button::new("width-button", "Stereo width").trailing_icon(
                            if self.width_popover.read(cx).is_open() {
                                Icon::CaretUp
                            } else {
                                Icon::CaretDown
                            },
                        ),
                    )
                    .state(&self.width_popover)
                    .content(move |_, cx| {
                        let t = cx.theme();
                        div()
                            .flex()
                            .flex_col()
                            .gap(t.space.s10)
                            .w(t.size.tooltip_max_w)
                            .p(t.space.s12)
                            .child(Kicker::new("Surround").note("mono to super-wide"))
                            .child(
                                Slider::new("popover-width", surround, WIDTH)
                                    .fill(Fill::FromZero)
                                    .default_value(0.0)
                                    .label("Surround")
                                    .on_change(on_surround),
                            )
                            .child(
                                Checkbox::new("popover-bounds", "Show the bounds", bounds)
                                    .on_change(on_bounds),
                            )
                    }),
                )
                .child(
                    Popover::new("about", Button::new("about-button", "Opens above").ghost())
                        .side(Side::Above)
                        .align(Align::Center)
                        .content(|_, cx| {
                            let t = cx.theme();
                            div()
                                .w(t.size.tooltip_max_w)
                                .p(t.space.s12)
                                .text_spec(t.role(TextRole::Body))
                                .child(
                                    "Reference overlays a target curve and your headphone’s \
                                     measurement.",
                                )
                        }),
                ),
        )
    }

    fn lists(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let query = self.filter.read(cx).text().to_lowercase();
        let rows = PROFILES
            .into_iter()
            .enumerate()
            .filter(|(_, (name, meta, _))| {
                name.to_lowercase().contains(&query) || meta.to_lowercase().contains(&query)
            })
            .map(|(index, (name, meta, tag))| {
                let active = index == self.profile;
                let said = |what: &'static str| {
                    let this = cx.entity();
                    move |_: &mut Window, cx: &mut App| {
                        this.update(cx, |this, cx| this.log(format!("{what} “{name}”"), cx));
                    }
                };
                ListRow::new(("profile", index), name)
                    .meta(meta)
                    .icon(if active {
                        Icon::BookmarkSimpleFill
                    } else {
                        Icon::BookmarkSimple
                    })
                    .when(active, ListRow::active)
                    .when(index + 1 == PROFILES.len(), ListRow::last)
                    .when(!tag.is_empty(), |row| {
                        row.trailing(div().text_spec(t.role(TextRole::RowMeta)).child(tag))
                    })
                    .action(
                        IconButton::new(("export", index), Icon::Export, "Export profile")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.log(format!("Export “{name}”"), cx);
                            })),
                    )
                    .action(
                        Menu::new(
                            ("row-menu", index),
                            IconButton::new(("row-more", index), Icon::DotsThree, "More actions"),
                        )
                        .align(Align::End)
                        .item(
                            MenuItem::new("Rename…")
                                .icon(Icon::Pencil)
                                .on_click(said("Rename")),
                        )
                        .item(
                            MenuItem::new("Duplicate")
                                .icon(Icon::Copy)
                                .on_click(said("Duplicate")),
                        )
                        .separator()
                        .item(
                            MenuItem::new("Delete")
                                .icon(Icon::Trash)
                                .danger()
                                .on_click(said("Delete")),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.profile = index;
                        this.log(format!("Profile “{name}” loaded"), cx);
                    }))
            })
            .collect::<Vec<_>>();
        let empty = rows.is_empty().then(|| {
            EmptyState::new(Icon::MagnifyingGlass, "No profile matches")
                .hint("Try a shorter name, or clear the filter.")
        });
        Card::new()
            .kicker(Kicker::new("Profiles").note("6 saved"))
            .flush()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s8)
                    .px(t.space.card_x)
                    .py(t.space.list_y)
                    .border_b(t.size.border)
                    .border_color(t.border)
                    .child(
                        SearchBox::new(&self.filter)
                            .placeholder("filter profiles…")
                            .on_change(cx.listener(|this, text, _, cx| {
                                this.log(format!("Filter “{text}”"), cx);
                            }))
                            .flex_1(),
                    )
                    .child(
                        Button::new("save-current", "Save as…")
                            .primary()
                            .size(ControlSize::H32)
                            .icon(Icon::FloppyDisk)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_dialog(window, cx);
                            })),
                    ),
            )
            .children(rows)
            .children(empty)
    }

    /// What a page section is made of: its heading, and the line it shows without rows.
    /// The block Equalize, Effects and Presets share, as wide as the narrowest column.
    fn levels_block(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        Self::card(
            "Levels and A/B",
            "pages::levels::Levels, a view of its own",
            t,
        )
        .child(div().max_w(t.size.column_min_w).child(self.levels.clone()))
    }

    fn sections(cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        Self::card(
            "Sections",
            "a heading is 32 high with or without an action",
            t,
        )
        .child(SectionHead::new("Outputs"))
        .child(
            SectionHead::new("Channels")
                .note("2 ch · FL FR")
                .action(Button::new("section-action", "Clear routing")),
        )
        // A section: its heading and, 12 px under it, its rows or the line that says it has none.
        .child(
            section(SectionHead::new("Applications").note("per-app volume"), cx)
                .child(EmptyState::line("Nothing is playing")),
        )
        .child(SectionHead::new("Rows").note("44 · 52 with a meta line · 32 compact"))
        .child(ListRow::new("row-plain", "Built-in speakers").icon(Icon::SpeakerHigh))
        .child(
            ListRow::new("row-current", "HD 650 · evening")
                .meta("the current row: tinted fill and a mark")
                .icon(Icon::BookmarkSimpleFill)
                .active(),
        )
        .child(
            ListRow::new("row-compact", "A compact row")
                .compact()
                .last(),
        )
        .child(
            SectionHead::new("Table cells")
                .note("quiet until hovered or focused; the selected row shows them"),
        )
        .children([false, true].map(|selected| {
            let row = usize::from(selected);
            let cell = |id: &'static str, value: f64, range: ValueRange| {
                NumberField::new((id, row), value, range)
                    .quiet()
                    .when(selected, NumberField::framed)
            };
            div()
                .flex()
                .items_center()
                .gap(t.space.s4)
                .h(t.height.row_compact)
                .px(t.space.s12)
                .when(selected, |row| row.bg(t.accent_tint(Tint::Hover)))
                .child(
                    Select::new(("cell-kind", row), Some(row))
                        .kind(SelectStyle::Quiet)
                        .when(selected, Select::framed)
                        .label("Filter type")
                        .items(KINDS.map(|(name, _)| name)),
                )
                .child(
                    cell("cell-hz", 105.0, HZ)
                        .format(hz_text)
                        .label("Frequency"),
                )
                .child(
                    cell("cell-gain", 4.5, GAIN)
                        .unit("dB")
                        .signed()
                        .label("Gain"),
                )
        }))
    }

    fn effect(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let on = self.fidelity_on;
        Card::new()
            .body_gap(t.space.s10)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.space.s10)
                    .child(icon(Icon::Lightning).size(t.size.icon_lg).color(if on {
                        t.accent
                    } else {
                        t.neutral.s600
                    }))
                    .child(
                        div()
                            .flex_1()
                            .text_spec(t.role(TextRole::CardTitle))
                            .when(!on, |name| name.text_color(t.text_muted))
                            .child("Fidelity"),
                    )
                    .child(
                        div()
                            .text_spec(t.role(TextRole::MonoControl))
                            .text_color(t.text_secondary)
                            .child(percent_text(self.fidelity)),
                    )
                    .child(
                        Toggle::new("fidelity-on", "Fidelity", on).on_change(cx.listener(
                            |this, on, _, cx| {
                                this.fidelity_on = *on;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                Slider::new("fidelity-card", self.fidelity, PERCENT)
                    .kind(SliderStyle::Large)
                    .label("Fidelity")
                    .when(!on, Slider::muted)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.fidelity = *value;
                        cx.notify();
                    })),
            )
            .child(
                Accordion::new("fidelity-details", "Fidelity details", self.fidelity_open)
                    .head(div().flex_1().text_spec(t.role(TextRole::Help)).child(
                        "Restores the sparkle lost to lossy compression — adds harmonics \
                         above the mix.",
                    ))
                    .on_toggle(cx.listener(|this, open, _, cx| {
                        this.fidelity_open = *open;
                        this.log(format!("Details open {open}"), cx);
                    }))
                    .child(
                        div()
                            .mt(t.space.s6)
                            .pt(t.space.s10)
                            .border_t(t.size.border)
                            .border_color(t.border)
                            .text_spec(t.role(TextRole::Help))
                            .child("Harmonics above 4.5 kHz, mixed in at the level set above."),
                    ),
            )
    }

    fn long_list(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let handle = self.measurements.clone();
        Card::new()
            .title("Measurements")
            .head_right(
                Button::new("jump", "Jump to #250")
                    .size(ControlSize::H28)
                    .on_click(move |_, window, _| {
                        handle.scroll_to_item(250, ScrollStrategy::Center);
                        window.refresh();
                    }),
            )
            .flush()
            .child(
                VirtualList::new("measurements", 500, move |range, _, _| {
                    range
                        .map(|index| {
                            let model = OVER_EAR
                                .get(index % OVER_EAR.len())
                                .copied()
                                .unwrap_or_default();
                            let this = this.clone();
                            ListRow::new(("measurement", index), format!("{model} · #{index}"))
                                .icon(Icon::Headphones)
                                .trailing(Tag::new("oratory1990"))
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |this, cx| {
                                        this.log(format!("Measurement #{index}"), cx);
                                    });
                                })
                        })
                        .collect::<Vec<_>>()
                })
                .track(&self.measurements)
                .h(LIST_H),
            )
    }

    fn forms(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        Self::card("Form rows", "label left, control right", t)
            .child(
                FormRow::new("Linear phase")
                    .help("Adds delay and softens attacks for zero phase rotation.")
                    .child(
                        Toggle::new("form-linear", "Linear phase", self.linear_phase).on_change(
                            cx.listener(|this, on, _, cx| {
                                this.linear_phase = *on;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                FormRow::new("Tray left click").child(
                    Select::new("form-tray", self.tray_click)
                        .label("Tray left click")
                        .items(["Toggle window", "Open menu", "Toggle power"])
                        .on_change(cx.listener(|this, index, _, cx| {
                            this.tray_click = Some(*index);
                            cx.notify();
                        })),
                ),
            )
            .child(
                FormRow::new("Recent presets in menu").child(
                    NumberField::new("recent", self.recent, RECENT)
                        .decimals(0)
                        .label("Recent presets in menu")
                        .on_change(cx.listener(|this, value, _, cx| {
                            this.recent = *value;
                            cx.notify();
                        })),
                ),
            )
            .child(Divider::horizontal())
            .child(
                EmptyState::new(Icon::ClockCounterClockwise, "No changes since last save")
                    .hint("Edits to bands, preamp and effects are listed here.")
                    .action(Button::new("empty-action", "Open a profile")),
            )
    }

    fn save_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let input = self.new_name.clone();
        dialog::open(
            Dialog::new("Save the current sound")
                .message("Bands, preamp and effects are stored as a new profile.")
                .content(self.name_form.clone())
                .action(DialogAction::cancel("Cancel"))
                .action(DialogAction::confirm("Save").on_click(move |_, cx| {
                    let name = input.read(cx).text();
                    dialog::toast(format!("Saved “{name}”"), ToastTone::Success, cx);
                    this.update(cx, |this, cx| this.log(format!("Saved “{name}”"), cx));
                })),
            window,
            cx,
        );
        self.new_name
            .update(cx, |input, cx| input.focus(window, cx));
    }

    fn dialogs(cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let toast = |id: &'static str, label: &'static str, text: &'static str, tone| {
            Button::new(id, label).on_click(move |_, _, cx| dialog::toast(text, tone, cx))
        };
        Self::card("Dialogs, toasts", "one layer per window", t)
            .child(
                Demo::new("Dialog")
                    .child(
                        Button::new("open-delete", "Delete profile…")
                            .danger()
                            .on_click(|_, window, cx| {
                                dialog::open(
                                    Dialog::new("Delete “HD 650 · flat”?")
                                        .message(
                                            "The profile and its device mapping are removed. \
                                             This cannot be undone.",
                                        )
                                        .action(DialogAction::cancel("Cancel"))
                                        .action(DialogAction::destroy("Delete").on_click(
                                            |_, cx| {
                                                dialog::toast(
                                                    "Profile deleted",
                                                    ToastTone::Info,
                                                    cx,
                                                );
                                            },
                                        )),
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new("open-save", "Save as…")
                            .primary()
                            .icon(Icon::FloppyDisk)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_dialog(window, cx);
                            })),
                    )
                    .child(
                        Button::new("open-stack", "Two dialogs").on_click(|_, window, cx| {
                            dialog::open(
                                Dialog::new("Import “gaming.txt”")
                                    .message("A profile named “APO · gaming” already exists.")
                                    .action(DialogAction::cancel("Cancel"))
                                    .action(
                                        DialogAction::confirm("Replace…").keep_open().on_click(
                                            |window, cx| {
                                                dialog::open(
                                                    Dialog::new("Replace the profile?")
                                                        .width(cx.theme().size.toast_w)
                                                        .message("Its bands are overwritten.")
                                                        .action(DialogAction::cancel("Keep"))
                                                        .action(
                                                            DialogAction::destroy("Replace")
                                                                .on_click(|window, cx| {
                                                                    dialog::close(window, cx);
                                                                    dialog::toast(
                                                                        "Profile replaced",
                                                                        ToastTone::Success,
                                                                        cx,
                                                                    );
                                                                }),
                                                        ),
                                                    window,
                                                    cx,
                                                );
                                            },
                                        ),
                                    ),
                                window,
                                cx,
                            );
                        }),
                    ),
            )
            .child(
                Demo::new("Toast")
                    .child(toast(
                        "toast-info",
                        "Info",
                        "Profile exported",
                        ToastTone::Info,
                    ))
                    .child(toast(
                        "toast-success",
                        "Success",
                        "Preset imported: 10 bands",
                        ToastTone::Success,
                    ))
                    .child(toast(
                        "toast-warn",
                        "Warning",
                        "The output device was unplugged",
                        ToastTone::Warn,
                    ))
                    .child(toast(
                        "toast-error",
                        "Error",
                        "Could not reach the sound engine",
                        ToastTone::Error,
                    )),
            )
            .child(Demo::new("Window").child(
                div().text_spec(t.role(TextRole::Help)).child(
                    "Drag the bar at the top to move the window; double-click it to maximise.",
                ),
            ))
    }

    fn icons(cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let glyphs = || {
            Icon::ALL
                .iter()
                .map(|glyph| icon(*glyph).size(t.size.icon_lg).color(t.neutral.s300))
        };
        Self::card(
            "Icons",
            "the embedded set · below, an area scrolling both ways",
            t,
        )
        .child(div().flex().flex_wrap().gap(t.space.s10).children(glyphs()))
        .child(
            ScrollArea::new("icon-scroll")
                .both()
                .h(t.size.vtrack_h)
                .rounded(t.radius.control)
                .bg(t.well)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(t.space.s16)
                        .w(t.size.dialog_w * 2.0)
                        .p(t.space.s16)
                        .children(glyphs())
                        .children(glyphs()),
                ),
        )
    }

    /// The row of Effects and of the Mixer: an effect, a volume and a level share its columns.
    fn slider_rows(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let (on, muted) = (self.fidelity_on, self.speech_muted);
        Card::new()
            .kicker(
                Kicker::new("Slider rows")
                    .note("the name gets 180, then the slider grows from 160 to 360"),
            )
            .flush()
            .child(
                SliderRow::new("row-fidelity", "Fidelity")
                    .leading(
                        Toggle::new("row-fidelity-on", "Fidelity", on).on_change(cx.listener(
                            |this, on, _, cx| {
                                this.fidelity_on = *on;
                                cx.notify();
                            },
                        )),
                    )
                    .icon(Icon::Lightning)
                    .slider(
                        Slider::new("row-fidelity-amount", self.fidelity, PERCENT)
                            .kind(SliderStyle::Large)
                            .label("Fidelity")
                            .when(!on, Slider::muted)
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.fidelity = *value;
                                cx.notify();
                            })),
                    )
                    .value(percent_text(self.fidelity))
                    .trailing(IconButton::new(
                        "row-fidelity-detail",
                        Icon::CaretRight,
                        "Show what Fidelity does",
                    ))
                    .note("Restores the sparkle lost to lossy compression.")
                    .when(!on, SliderRow::muted)
                    .current(),
            )
            .child(
                SliderRow::new("row-dither", "Output dither")
                    .leading(div().w(t.size.toggle_w))
                    .icon(Icon::Waveform)
                    // In a row of its own, so that the switch keeps its width in the
                    // slider's place instead of filling it.
                    .slider(
                        div().flex().child(
                            ["Off", "16", "20", "24"]
                                .into_iter()
                                .fold(
                                    Segmented::new("row-dither-depth", self.dither)
                                        .label("Bit depth"),
                                    Segmented::option,
                                )
                                .on_change(cx.listener(|this, index, _, cx| {
                                    this.dither = *index;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .child(
                // A picker in the name's place: the master row of the mixer.
                SliderRow::new("row-master", "Output")
                    .icon(Icon::SpeakerHigh)
                    .name_slot(
                        Select::new("row-output", self.device)
                            .label("Output device")
                            .when(self.device == Some(0), |select| {
                                select.prefix("Auto \u{b7} ")
                            })
                            .placeholder("No output")
                            // In the list the entry says what it does, closed what it
                            // stands for.
                            .item(
                                SelectItem::new("Automatic")
                                    .meta("Follows the system: USB DAC")
                                    .closed("USB DAC"),
                            )
                            .items(["Built-in speakers", "USB DAC", "Display audio"])
                            .on_change(cx.listener(|this, index, _, cx| {
                                this.device = Some(*index);
                                cx.notify();
                            })),
                    )
                    .slider(
                        Slider::new("row-master-volume", self.volume, PERCENT)
                            .label("Output volume")
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.volume = *value;
                                cx.notify();
                            })),
                    )
                    .value(percent_text(self.volume))
                    .trailing(IconButton::new(
                        "row-master-mute",
                        Icon::SpeakerHigh,
                        "Mute the output",
                    )),
            )
            .child(
                SliderRow::new("row-spotify", "Spotify")
                    .icon(Icon::MusicNotes)
                    .slider(
                        Slider::new("row-spotify-volume", self.volume, PERCENT)
                            .default_value(100.0)
                            .label("Spotify volume")
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.volume = *value;
                                cx.notify();
                            })),
                    )
                    .value(percent_text(self.volume))
                    .trailing(IconButton::new(
                        "row-spotify-mute",
                        Icon::SpeakerHigh,
                        "Mute Spotify",
                    )),
            )
            .child(
                SliderRow::new("row-speech", "speech-dispatcher")
                    .icon(Icon::ChatCircleText)
                    .when(muted, |row| row.muted().tag(Tag::new("muted")))
                    .slider(
                        Slider::new("row-speech-volume", 40.0, PERCENT)
                            .label("speech-dispatcher volume")
                            .when(muted, Slider::muted),
                    )
                    .value(percent_text(40.0))
                    .trailing(
                        IconButton::new(
                            "row-speech-mute",
                            if muted {
                                Icon::SpeakerSlashFill
                            } else {
                                Icon::SpeakerHigh
                            },
                            "Mute or unmute speech-dispatcher",
                        )
                        .when(muted, IconButton::alert)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.speech_muted = !this.speech_muted;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                // A level under its row: blank slots keep its columns under the others.
                SliderRow::new("row-level", "Level out")
                    .leading(div().w(t.size.icon_nav))
                    .slider(Meter::new(0.62).peak(0.8))
                    .value("\u{2212}9 dB")
                    .trailing(div().w(t.size.icon_button))
                    .compact()
                    .last(),
            )
    }

    fn applications(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let muted = self.speech_muted;
        Card::new()
            .kicker(Kicker::new("Applications").note("per-app volume"))
            .flush()
            .child(
                ListRow::new("app-spotify", "Spotify")
                    .icon(Icon::MusicNotes)
                    .trailing(
                        Slider::new("spotify-volume", self.volume, PERCENT)
                            .default_value(100.0)
                            .label("Spotify volume")
                            .w(t.size.vtrack_h + t.size.toggle_w)
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.volume = *value;
                                cx.notify();
                            })),
                    )
                    .trailing(
                        NumberField::new("spotify-percent", self.volume, PERCENT)
                            .format(percent_text)
                            .parse(|text| parse_number(text.trim_end_matches('%')))
                            .label("Spotify volume")
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.volume = *value;
                                cx.notify();
                            })),
                    )
                    .trailing(IconButton::new(
                        "spotify-mute",
                        Icon::SpeakerHigh,
                        "Mute Spotify",
                    )),
            )
            .child(
                ListRow::new("app-speech", "speech-dispatcher")
                    .icon(Icon::ChatCircleText)
                    .when(muted, ListRow::muted)
                    .last()
                    .trailing(
                        Slider::new("speech-volume", 40.0, PERCENT)
                            .label("speech-dispatcher volume")
                            .when(muted, Slider::muted)
                            .w(t.size.vtrack_h + t.size.toggle_w),
                    )
                    .trailing(
                        NumberField::new("speech-percent", 40.0, PERCENT)
                            .format(percent_text)
                            .label("speech-dispatcher volume")
                            .disabled(),
                    )
                    .trailing(
                        IconButton::new(
                            "speech-mute",
                            if muted {
                                Icon::SpeakerSlashFill
                            } else {
                                Icon::SpeakerHigh
                            },
                            if muted {
                                "Unmute speech-dispatcher"
                            } else {
                                "Mute speech-dispatcher"
                            },
                        )
                        .when(muted, IconButton::danger)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.speech_muted = !this.speech_muted;
                            cx.notify();
                        })),
                    ),
            )
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let class = WindowClass::of(window, cx);
        let wide = class.width != WidthClass::Compact;
        let frame = format!(
            "{:?} wide \u{b7} {:?} high \u{b7} {} columns of 360 fit",
            class.width,
            class.height,
            columns_that_fit(window, cx, 3),
        );
        let bar = {
            let t = cx.theme();
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(t.space.s8)
                .h(t.height.top_bar)
                .px(t.space.card_x)
                .border_b(t.size.border)
                .border_color(t.border)
        };
        let bar = chrome::drag_region("title-bar", bar, window, cx);
        let t = cx.theme();
        let current = theme::current(cx);
        let themes = Theme::ALL.map(|theme| {
            Pill::new(theme.label(), theme.label(), theme == current)
                .swatch(theme.swatch())
                .on_change(move |_, _, cx| theme::set_theme(theme, cx))
        });
        let column = || {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(t.space.card_gap)
        };
        let left = column()
            .child(Self::type_roles(cx))
            .child(Self::buttons(cx))
            .child(self.toggles(cx))
            .child(self.sliders(cx))
            .child(self.text_fields(cx))
            .child(Self::icons(cx));
        let right = column()
            .child(Self::colours(cx))
            .child(Self::status(cx))
            .child(self.inspector(cx))
            .child(self.curves(cx))
            .child(self.floating(cx))
            .child(Self::sections(cx))
            .child(self.levels_block(cx))
            .child(self.lists(cx))
            .child(self.slider_rows(cx))
            .child(self.applications(cx))
            .child(self.effect(cx))
            .child(self.long_list(cx))
            .child(self.forms(cx))
            .child(Self::dialogs(cx));
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_spec(t.role(TextRole::Body))
            .child(
                bar.child(icon(Icon::BrandWave).size(t.size.icon_nav).color(t.accent))
                    .child(
                        div()
                            .text_spec(t.role(TextRole::Wordmark))
                            .child("Resonance"),
                    )
                    .child(Tag::new("kit gallery").tone(TagTone::Accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_spec(t.role(TextRole::MonoSmall))
                            .child(self.events.join("   ·   ")),
                    )
                    .child(chrome::WindowButtons),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .items_center()
                    .gap(t.space.s8)
                    .px(t.space.page)
                    .py(t.space.s10)
                    .border_b(t.size.border)
                    .border_color(t.border)
                    .child(Kicker::new("Theme"))
                    .children(themes)
                    .child(div().flex_1())
                    .child(div().text_spec(t.role(TextRole::Caption)).child(frame))
                    .child(
                        IconButton::new("to-top", Icon::ArrowUp, "Back to the top").on_click({
                            let page = self.page.clone();
                            move |_, window, _| {
                                page.set_offset(point(px(0.0), px(0.0)));
                                window.refresh();
                            }
                        }),
                    ),
            )
            .child(
                ScrollArea::new("page")
                    .track(&self.page)
                    .flex_1()
                    .min_h_0()
                    // The page frame and the block of columns every page is laid out with.
                    .child(page_frame(window, cx).child(if wide {
                        Columns::new().column(left).column(right)
                    } else {
                        Columns::new().column(column().child(left).child(right))
                    })),
            )
            .child(self.dialogs.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_size_parses_width_by_height() {
        assert_eq!(parse_size("1400x900"), Some(size(px(1400.0), px(900.0))));
        assert_eq!(parse_size(" 900 x 700 "), Some(size(px(900.0), px(700.0))));
        assert_eq!(parse_size("1400"), None);
        assert_eq!(parse_size("0x900"), None);
        assert_eq!(parse_size("widexhigh"), None);
    }

    /// Lays out and paints every specimen in a headless window: catches a widget that
    /// panics or a theme that fails to resolve, not how anything looks.
    #[gpui::test]
    fn every_specimen_draws_in_every_theme(cx: &mut gpui::TestAppContext) {
        // The theme and the kit bindings come with the handle.
        let app = crate::testing::app(cx, crate::model::session::Session::sample());
        let (gallery, cx) = cx.add_window_view(|window, cx| Gallery::new(app, window, cx));
        for theme in Theme::ALL {
            cx.update(|window, cx| {
                theme::set_theme(theme, cx);
                window.refresh();
            });
            cx.run_until_parked();
            assert_eq!(cx.update(|_, cx| theme::current(cx)), theme);
        }
        // Every tab stop on the page takes focus without trouble.
        for _ in 0..400 {
            cx.simulate_keystrokes("tab");
        }
        // The open dialog and toast draw too.
        gallery.update_in(cx, |_, window, cx| {
            dialog::open(Dialog::new("Delete the profile?"), window, cx);
            dialog::toast("Profile exported", ToastTone::Success, cx);
        });
        cx.run_until_parked();
    }
}
