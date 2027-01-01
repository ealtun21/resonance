//! The Mixer page: the active output with its levels, application and output volumes, and
//! in Advanced mode the channel controls and what the EQ does to each channel.

use std::collections::BTreeSet;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, Focusable, Hsla, IntoElement,
    Render, Role, SharedString, Stateful, Window, div, prelude::*,
};
use resonance_ipc::{AppStream, DaemonState, RoutingMatrix, SinkVolume};

use super::card_columns;
use crate::app::AppHandle;
use crate::curve::{Response, ViewRange, display_range};
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Button, Card, Divider, EmptyState, IconButton, Kicker, Meter, MiniPlot, ScrollArea,
    Select, SelectItem, Series, Slider, SliderStyle, Tag, TagTone, Toggle, ValueRange,
};
use crate::model::Model;
use crate::model::actions::Switch;
use crate::model::event::Changes;
use crate::model::prefs::UiMode;
use crate::model::{format, labels};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

/// 0 to 100 %. A boost above that is set elsewhere and shows as its number.
const VOLUME: ValueRange = ValueRange::new(0.0, 1.0, 0.01);
/// Above this a volume counts as boosted.
const FULL: f64 = 1.0001;
/// The quiet end of the level bars.
const METER_FLOOR_DB: f32 = -60.0;
const CURVE_POINTS: usize = 240;

/// Input and output level and the clip light. A view of its own because it changes 30
/// times a second.
struct MasterMeters {
    app: AppHandle,
}

impl MasterMeters {
    fn new(app: AppHandle, cx: &mut Context<Self>) -> Self {
        cx.observe(app.meters(), |_, _, cx| cx.notify()).detach();
        Self { app }
    }
}

/// How much of a level bar is lit.
fn lit(peak: f32) -> f32 {
    if peak <= 0.0 {
        return 0.0;
    }
    (1.0 - 20.0 * peak.log10() / METER_FLOOR_DB).clamp(0.0, 1.0)
}

impl Render for MasterMeters {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let meters = self.app.meters().read(cx);
        let levels = &meters.frame.meters;
        let tag = if meters.clipping {
            Tag::new("clipping").tone(TagTone::Warn)
        } else {
            Tag::new("no clipping").tone(TagTone::Boost)
        };
        let row = |name: &'static str, peak: f32| {
            div()
                .flex()
                .items_center()
                .gap(t.space.s8)
                .child(div().w(t.size.divider).flex_none().child(name))
                .child(Meter::new(lit(peak)).flex_1())
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .child(format::level(peak)),
                )
        };
        div()
            .debug_selector(|| "master-meters".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s16)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(t.space.s4)
                    .w(t.size.menu_min_w)
                    .text_spec(t.role(TextRole::MonoMeter))
                    .child(row("in", levels.in_peak))
                    .child(row("out", levels.out_peak)),
            )
            .child(tag)
    }
}

/// The response of one channel's EQ, ready to draw.
struct ChannelCurve {
    label: String,
    points: Vec<(f32, f32)>,
}

#[derive(Default)]
struct Curves {
    channels: Vec<ChannelCurve>,
    /// The plot shows plus and minus this many dB.
    range_db: f64,
}

impl Curves {
    fn of(state: &DaemonState) -> Self {
        let view = ViewRange::FULL;
        let mut peak = 0.0_f64;
        let channels = (0..state.channels)
            .map(|channel| {
                let response = Response::of_channel(&state.bands, channel, state.sample_rate);
                let points = response
                    .trace(view, CURVE_POINTS)
                    .into_iter()
                    .map(|(log_f, db)| {
                        peak = peak.max(db.abs());
                        (((log_f - view.lo()) / view.span()) as f32, db as f32)
                    })
                    .collect();
                ChannelCurve {
                    label: channel_name(state, channel).to_owned(),
                    points,
                }
            })
            .collect();
        Self {
            channels,
            range_db: display_range(peak).0,
        }
    }
}

fn channel_name(state: &DaemonState, channel: usize) -> &str {
    state
        .channel_layout
        .get(channel)
        .map_or("?", String::as_str)
}

/// A picture for the kind of program, guessed from its name.
fn app_icon(name: &str) -> Icon {
    let name = name.to_lowercase();
    let has = |hints: &[&str]| hints.iter().any(|hint| name.contains(hint));
    if has(&[
        "speech", "discord", "vesktop", "telegram", "signal", "teams", "slack", "zoom",
    ]) {
        Icon::ChatCircleText
    } else if has(&["java", "minecraft", "prism"]) {
        Icon::Coffee
    } else if has(&["shell", "term", "kitty", "konsole", "foot", "alacritty"]) {
        Icon::TerminalWindow
    } else if has(&[
        "chrom", "firefox", "browser", "zen", "brave", "edge", "safari", "opera",
    ]) {
        Icon::Globe
    } else if has(&[
        "spotify",
        "music",
        "tidal",
        "audacious",
        "rhythmbox",
        "strawberry",
    ]) {
        Icon::MusicNotes
    } else if has(&["mpv", "vlc", "video", "celluloid", "totem", "haruna"]) {
        Icon::PlayCircle
    } else {
        Icon::AppWindow
    }
}

pub(super) fn output_icon(node: &str, label: &str) -> Icon {
    let label = label.to_lowercase();
    if label.contains("headphone") || label.contains("headset") {
        return Icon::Headphones;
    }
    match labels::device_transport(node) {
        "Bluetooth" => Icon::Bluetooth,
        "USB" => Icon::Usb,
        "HDMI" => Icon::Monitor,
        _ => Icon::SpeakerHifi,
    }
}

/// Adds the first entry of an output picker: follow the system's choice, and while that is
/// so, show what it is. The top bar has the same.
pub(crate) fn follow_system(select: Select, state: Option<&DaemonState>) -> Select {
    const AUTOMATIC: &str = "Automatic";
    let followed = state
        .filter(|state| state.preferred_output.is_none())
        .and_then(|state| Some(state.sink_label(state.active_output.as_ref()?)));
    match followed {
        Some(output) => select.prefix("Auto · ").item(
            SelectItem::new(AUTOMATIC)
                .meta(format!("Follows the system: {output}"))
                .closed(output),
        ),
        None => select.item(SelectItem::new(AUTOMATIC)),
    }
}

fn output_label(sink: &SinkVolume) -> &str {
    if sink.description.is_empty() {
        &sink.name
    } else {
        &sink.description
    }
}

/// One volume row: what it is, how loud, and what its controls do.
struct Strip {
    /// Stable while the list around it changes, so that a drag stays on its row.
    key: String,
    icon: Icon,
    icon_color: Hsla,
    name: String,
    name_color: Hsla,
    volume: f64,
    muted: bool,
    tag: Option<Tag>,
}

pub(crate) struct Mixer {
    app: AppHandle,
    focus: FocusHandle,
    meters: Entity<MasterMeters>,
    curves: Curves,
    /// Channels whose curve is switched off in the legend.
    hidden: BTreeSet<usize>,
}

impl Mixer {
    pub(crate) fn new(app: AppHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        app.subscribe_in(window, cx, |this, changes, _, cx| {
            // Sampling the filters is too slow for the 30 redraws a second the meters ask for.
            if changes.intersects(Changes::STATE | Changes::CONNECTION) {
                this.curves = this.app.model(cx).state().map_or_default(Curves::of);
            }
            if changes.intersects(Changes::STATE | Changes::CONNECTION | Changes::PREFS) {
                cx.notify();
            }
        })
        .detach();
        Self {
            curves: app.model(cx).state().map_or_default(Curves::of),
            meters: cx.new(|cx| MasterMeters::new(app.clone(), cx)),
            app,
            focus: cx.focus_handle(),
            hidden: BTreeSet::new(),
        }
    }

    fn master(&self, state: &DaemonState, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let sink = state
            .sinks
            .iter()
            .find(|sink| Some(&sink.name) == state.active_output.as_ref());
        let volume = match sink {
            Some(sink) => div()
                .flex()
                .flex_1()
                .items_center()
                .gap(t.space.s10)
                .min_w(t.size.menu_min_w)
                .child(
                    div()
                        .debug_selector(|| "master-volume".into())
                        .flex_1()
                        .max_w(t.size.slider_max_w)
                        .child(self.volume_slider(
                            "master",
                            output_label(sink),
                            sink.volume,
                            &sink.name,
                            Model::set_sink_volume,
                        )),
                )
                .child(percent(sink.volume, sink.muted.into(), cx))
                .children(sink.muted.then(|| {
                    div()
                        .debug_selector(|| "master-muted".into())
                        .child(Tag::new("muted").tone(TagTone::Warn))
                })),
            None => div()
                .flex_1()
                .min_w(t.size.menu_min_w)
                .text_spec(t.role(TextRole::Help))
                .child("This output has no volume control"),
        };
        // The narrowest page area that holds everything in one row.
        let one_row = window.viewport_size().width - t.height.rail >= t.size.column_min_w * 2.5;
        Card::new().child(
            div()
                .flex()
                .when(!one_row, Styled::flex_wrap)
                .items_center()
                .gap(t.space.s16)
                .child(Kicker::new("Master"))
                .child(self.output_picker(state, cx))
                .child(volume)
                .children(one_row.then(Divider::vertical))
                .child(self.meters.clone()),
        )
    }

    /// Pins an output, or follows the one the system uses.
    fn output_picker(&self, state: &DaemonState, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        let sinks = state.available_sinks.clone();
        let selected = match &state.preferred_output {
            None => Some(0),
            Some(node) => sinks.iter().position(|sink| sink == node).map(|at| at + 1),
        };
        let app = self.app.clone();
        let select = Select::new("output", selected)
            .label("Output device")
            .leading_icon(Icon::SpeakerHigh)
            .placeholder(
                state
                    .preferred_output
                    .as_ref()
                    .map_or_default(|node| state.sink_label(node)),
            )
            .map(|select| follow_system(select, Some(state)));
        let select = sinks
            .iter()
            .fold(select, |select, node| {
                // How it is connected, not the system's own name for it.
                select.item(
                    SelectItem::new(state.sink_label(node)).meta(labels::device_transport(node)),
                )
            })
            .w_full()
            .on_change(move |index, _, cx| {
                let node = index.checked_sub(1).and_then(|at| sinks.get(at)).cloned();
                app.update(cx, |session| match node {
                    Some(node) => session.model.set_output(node),
                    None => session.model.follow_default_output(),
                });
            });
        div()
            .debug_selector(|| "output-picker".into())
            .w(t.size.tooltip_max_w)
            .min_w(t.size.menu_min_w)
            .flex_shrink_1()
            .child(select)
    }

    fn volume_slider(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        volume: f64,
        key: &str,
        set: fn(&mut Model, &str, f64),
    ) -> Slider {
        let (app, key) = (self.app.clone(), key.to_owned());
        Slider::new(id, volume.min(VOLUME.max()), VOLUME)
            .kind(SliderStyle::Standard)
            .label(format!("{label} volume"))
            .default_value(VOLUME.max())
            .on_change(move |volume, _, cx| {
                app.update(cx, |session| set(&mut session.model, &key, *volume));
            })
    }

    fn strip(
        &self,
        strip: Strip,
        set_volume: fn(&mut Model, &str, f64),
        set_mute: fn(&mut Model, &str, Switch),
        cx: &App,
    ) -> impl IntoElement + use<> {
        let t = cx.theme();
        let slider =
            self.volume_slider("volume", &strip.name, strip.volume, &strip.key, set_volume);
        let (glyph, verb, next) = if strip.muted {
            (Icon::SpeakerSlashFill, "Unmute", Switch::Off)
        } else {
            (Icon::SpeakerHigh, "Mute", Switch::On)
        };
        let mute = {
            let (app, key) = (self.app.clone(), strip.key.clone());
            IconButton::new("mute", glyph, format!("{verb} {}", strip.name))
                .when(strip.muted, IconButton::alert)
                .on_click(move |_, _, cx| {
                    app.update(cx, |session| set_mute(&mut session.model, &key, next));
                })
        };
        let selector = strip.key.clone();
        let (volume_selector, mute_selector) = (selector.clone(), selector);
        div()
            .id(SharedString::from(strip.key))
            .flex()
            .items_center()
            .gap(t.space.s12)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(t.size.icon_nav)
                    .child(
                        icon(strip.icon)
                            .size(t.size.icon_lg)
                            .color(strip.icon_color),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(t.size.icon_button_small)
                            .gap(t.space.s8)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_spec(t.role(TextRole::RowTitle))
                                    .text_color(strip.name_color)
                                    .child(strip.name),
                            )
                            .children(strip.tag)
                            .child(div().flex_1())
                            .child(percent(strip.volume, strip.muted.into(), cx)),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("volume-{volume_selector}"))
                            .max_w(t.size.slider_max_w)
                            .child(slider),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("mute-{mute_selector}"))
                    .child(mute),
            )
    }

    fn applications(&self, state: &DaemonState, cx: &App) -> Card {
        let t = cx.theme();
        let card = Card::new()
            .kicker(Kicker::new("Applications"))
            .head_right(note("per-app volume", cx))
            .body_gap(t.space.s6)
            .flex_1()
            .min_w_0();
        if state.apps.is_empty() {
            return card.child(
                EmptyState::new(Icon::MusicNotes, "Nothing is playing")
                    .hint("Applications show up here while they play sound."),
            );
        }
        card.children(state.apps.iter().map(|app: &AppStream| {
            let strip = Strip {
                key: app.key.clone(),
                icon: app_icon(&app.display_name),
                icon_color: if app.muted {
                    t.neutral.s600
                } else {
                    t.neutral.s300
                },
                name: app.display_name.clone(),
                name_color: if app.muted {
                    t.text_muted
                } else if app.active {
                    t.text
                } else {
                    t.text_secondary
                },
                volume: app.volume,
                muted: app.muted,
                tag: None,
            };
            self.strip(strip, Model::set_app_volume, Model::set_app_mute, cx)
        }))
    }

    fn outputs(&self, state: &DaemonState, cx: &App) -> Card {
        let t = cx.theme();
        let card = Card::new()
            .kicker(Kicker::new("Outputs"))
            .head_right(note("device volume · two-way synced", cx))
            .body_gap(t.space.s6)
            .min_w_0();
        if state.sinks.is_empty() {
            return card.child(
                EmptyState::new(Icon::SpeakerNone, "No output volumes")
                    .hint("Outputs show up here when the sound system reports them."),
            );
        }
        card.children(state.sinks.iter().map(|sink| {
            let active = Some(&sink.name) == state.active_output.as_ref();
            let label = output_label(sink);
            let strip = Strip {
                key: sink.name.clone(),
                icon: output_icon(&sink.name, label),
                icon_color: if active { t.accent } else { t.neutral.s400 },
                name: label.to_owned(),
                name_color: if sink.muted { t.text_muted } else { t.text },
                volume: sink.volume,
                muted: sink.muted,
                tag: Some(if active {
                    Tag::new("active").tone(TagTone::Boost)
                } else {
                    Tag::new("idle")
                }),
            };
            self.strip(strip, Model::set_sink_volume, Model::set_sink_mute, cx)
        }))
    }

    fn channels(&self, state: &DaemonState, cx: &App) -> Card {
        let t = cx.theme();
        let summary = std::iter::once(labels::channel_count_label(
            state.channels,
            state.out_channels,
        ))
        .chain((!state.channel_layout.is_empty()).then(|| state.channel_layout.join(" ")))
        .collect::<Vec<_>>()
        .join(" · ");
        let card = Card::new()
            .kicker(Kicker::new("Channels"))
            .head_right(note(summary, cx))
            .body_gap(t.space.s12)
            .flex_1()
            .min_w_0();
        if state.channels < 2 {
            return card.child(
                div()
                    .text_spec(t.role(TextRole::Help))
                    .child("Stereo or multichannel output required."),
            );
        }
        let swapped = state.routing == Some(RoutingMatrix::swap(state.channels, 0, 1));
        let swap = {
            let app = self.app.clone();
            Toggle::new("swap", "Swap left and right", swapped).on_change(move |on, _, cx| {
                let on = *on;
                app.update(cx, |session| {
                    if on {
                        session.model.swap_channels(0, 1);
                    } else {
                        session.model.clear_routing();
                    }
                });
            })
        };
        let clear = state.routing.is_some().then(|| {
            let app = self.app.clone();
            div().debug_selector(|| "clear-routing".into()).child(
                Button::new("clear-routing", "Clear routing")
                    .size(ControlSize::H28)
                    .icon(Icon::X)
                    .tooltip("Remove channel routing (straight passthrough)")
                    .on_click(move |_, _, cx| {
                        app.update(cx, |session| session.model.clear_routing());
                    }),
            )
        });
        let custom = state.routing.is_some() && !swapped;
        let multichannel = state.channels > 2;
        let per_channel = self.app.model(cx).prefs().per_channel_eq;
        let split = {
            let app = self.app.clone();
            Toggle::new("per-channel", "Per-channel EQ", multichannel || per_channel)
                .when(multichannel, Toggle::disabled)
                .on_change(move |on, _, cx| {
                    let on = *on;
                    app.update(cx, |session| {
                        session
                            .model
                            .update_prefs(|prefs| prefs.per_channel_eq = on);
                    });
                })
        };
        let hint = if multichannel {
            "always on for multichannel".to_owned()
        } else {
            format!(
                "aim bands at {} / {} only",
                channel_name(state, 0),
                channel_name(state, 1)
            )
        };
        let swap = div()
            .id("swap-hint")
            .debug_selector(|| "swap".into())
            .child(swap);
        let swap_hint = "Swap the front-left and front-right channels";
        card.child(
            switch_row(
                kit::with_tooltip(swap, Some(swap_hint.into()), cx),
                "Swap L / R",
                custom.then(|| "other routing is active".into()),
                cx,
            )
            .child(div().flex_1())
            .children(clear),
        )
        .child(switch_row(
            div().debug_selector(|| "per-channel".into()).child(split),
            "Per-channel EQ",
            Some(hint.into()),
            cx,
        ))
    }

    /// Whether the channels have curves of their own to show: not while per-channel EQ is off
    /// and every band goes to all of them.
    fn has_channel_curves(&self, state: &DaemonState, cx: &App) -> bool {
        state.channels > 2
            || (state.channels == 2
                && (self.app.model(cx).prefs().per_channel_eq
                    || state
                        .bands
                        .iter()
                        .any(|band| !band.channels.is_global(state.channels))))
    }

    fn response(&self, state: &DaemonState, cx: &mut Context<Self>) -> Card {
        let on = state.enabled && state.eq_enabled;
        let curves = &self.curves;
        let range = curves.range_db;
        let about = if on {
            "what each channel's EQ is doing right now"
        } else {
            "the EQ is off: this is what it does when on"
        };
        let t = cx.theme();
        let color = |channel| {
            if on {
                t.channel_color(channel)
            } else {
                t.neutral.s500
            }
        };
        let plot = curves
            .channels
            .iter()
            .enumerate()
            .filter(|(channel, _)| !self.hidden.contains(channel))
            // One that runs exactly under another would only tint its soft edge.
            .filter(|(channel, curve)| {
                let mut before = curves.channels.iter().enumerate().take(*channel);
                !before.any(|(c, over)| over.points == curve.points && !self.hidden.contains(&c))
            })
            // The first channel, in the accent, goes on top.
            .rev()
            .fold(
                MiniPlot::new("channel-response")
                    .h(t.size.channel_plot)
                    .range_db(-range as f32, range as f32)
                    .guides([0.233, 0.566, 0.9])
                    .mark(0.233, "100")
                    .mark(0.566, "1k")
                    .mark(0.9, "10k")
                    .label("EQ response of each channel"),
                |plot, (channel, curve)| {
                    plot.series(Series::new(curve.points.clone()).color(color(channel)))
                },
            );
        let legend: Vec<(usize, SharedString, Hsla)> = curves
            .channels
            .iter()
            .enumerate()
            .map(|(channel, curve)| (channel, curve.label.clone().into(), color(channel)))
            .collect();
        let head = note(format!("{about} · ±{range:.0} dB"), cx);
        let gaps = (t.space.s12, t.space.s16);
        Card::new()
            .kicker(Kicker::new("Per-channel response"))
            .head_right(head)
            .body_gap(gaps.0)
            .child(plot)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(gaps.1)
                    .children(legend.into_iter().map(|(channel, label, color)| LegendEye {
                        channel,
                        label,
                        color,
                        shown: Switch::from(!self.hidden.contains(&channel)),
                        page: cx.entity(),
                    })),
            )
    }
}

/// An eye and a channel name: shows or hides that channel's curve.
#[derive(IntoElement)]
struct LegendEye {
    channel: usize,
    label: SharedString,
    color: Hsla,
    shown: Switch,
    page: Entity<Mixer>,
}

impl RenderOnce for LegendEye {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            channel,
            label,
            color,
            shown,
            page,
        } = self;
        let id = ElementId::from(("eye", channel));
        let focus = kit::focus_handle(&id, window, cx);
        let t = cx.theme();
        let (glyph, tint, text, verb) = match shown {
            Switch::On => (Icon::EyeFill, color, t.text, "Hide"),
            Switch::Off => (Icon::EyeSlash, t.neutral.s600, t.text_muted, "Show"),
        };
        let (radius, lit) = (t.radius.small, t.text);
        let tooltip = SharedString::from(format!("{verb} {label}"));
        let eye: Stateful<Div> = div()
            .id(id)
            .debug_selector(move || format!("eye-{channel}"))
            .track_focus(&focus)
            .relative()
            .flex()
            .items_center()
            .gap(t.space.s6)
            .px(t.space.s4)
            .py(t.space.s2)
            .rounded(radius)
            .text_spec(t.role(TextRole::Control))
            .text_color(text)
            .cursor_pointer()
            .hover(|s| s.text_color(lit).bg(t.accent_tint(Tint::Hover)))
            .role(Role::Button)
            .aria_label(tooltip.clone())
            .on_click(move |_, _, cx| {
                page.update(cx, |page, cx| {
                    if !page.hidden.remove(&channel) {
                        page.hidden.insert(channel);
                    }
                    cx.notify();
                });
            })
            .child(icon(glyph).size(t.size.icon_md).color(tint))
            .child(label)
            .children(kit::focus_ring(&focus, radius, window, cx));
        kit::with_tooltip(eye, Some(tooltip), cx)
    }
}

/// The quiet words at the right of a card head.
fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_spec(cx.theme().role(TextRole::Caption))
        .child(text.into())
}

/// A volume in per cent, lit when it is a boost.
fn percent(volume: f64, mute: Switch, cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex_none()
        .text_spec(t.role(TextRole::MonoSmall))
        .text_color(if mute.is_on() {
            t.text_muted
        } else if volume > FULL {
            t.boost
        } else {
            t.text_secondary
        })
        // Padded so that the slider beside it keeps its length.
        .child(format!("{:>4}", format::volume(volume)))
}

fn switch_row(
    toggle: impl IntoElement,
    label: &'static str,
    hint: Option<SharedString>,
    cx: &App,
) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .items_center()
        .gap(t.space.s10)
        .min_h(t.size.badge)
        .child(toggle)
        .child(
            div()
                .flex_none()
                .text_spec(t.role(TextRole::RowTitle))
                .child(label),
        )
        .children(hint.map(|hint| note(hint, cx).min_w_0().truncate()))
}

impl Focusable for Mixer {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Mixer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .track_focus(&self.focus)
            .key_context("Mixer")
            .debug_selector(|| "page-mixer".into())
            .size_full();
        let Some(state) = self.app.model(cx).state().cloned() else {
            return page;
        };
        let advanced = self.app.read(cx).mode() == UiMode::Advanced;
        let split = advanced && self.has_channel_curves(&state, cx);
        let gap = cx.theme().space.card_gap;
        let columns = div().flex().gap(gap).map(|columns| {
            if card_columns(window, cx) > 1 {
                columns
            } else {
                columns.flex_col()
            }
        });
        let side: AnyElement = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(gap)
            .child(self.outputs(&state, cx))
            .children(advanced.then(|| self.channels(&state, cx)))
            .into_any_element();
        page.child(
            ScrollArea::new("mixer").size_full().child(
                div()
                    .flex()
                    .flex_col()
                    .gap(gap)
                    .p(cx.theme().space.page)
                    .child(self.master(&state, window, cx))
                    .child(columns.child(self.applications(&state, cx)).child(side))
                    .children(split.then(|| self.response(&state, cx))),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Modifiers, MouseButton, MouseDownEvent, TestAppContext, VisualTestContext, px, size,
    };
    use resonance_ipc::Command;

    use super::*;
    use crate::model::demo;
    use crate::model::session::Session;
    use crate::testing::{self, click, press, shown};

    #[test]
    fn the_automatic_output_is_called_that_in_the_list_and_by_its_device_when_closed() {
        let mut state = demo::state();
        state.preferred_output = None;
        let device = state.sink_label(state.active_output.as_deref().expect("an output"));
        let picker = follow_system(Select::new("output", Some(0)), Some(&state));
        assert_eq!(
            picker.closed_text(),
            (format!("Auto · {device}").into(), true)
        );
        // Pinned, the first entry is only the offer.
        state.preferred_output.clone_from(&state.active_output);
        let picker = follow_system(Select::new("output", Some(0)), Some(&state));
        assert_eq!(picker.closed_text(), ("Automatic".into(), true));
    }

    const HDMI_VOLUME: &str = "volume-alsa_output.pci-0000_5c_00.1.hdmi-surround71";
    const HDMI_MUTE: &str = "mute-alsa_output.pci-0000_5c_00.1.hdmi-surround71";

    fn open(
        cx: &mut TestAppContext,
        mode: UiMode,
        state: DaemonState,
    ) -> (AppHandle, Entity<Mixer>, &mut VisualTestContext) {
        let mut session = Session::sample();
        session.model.update_prefs(|prefs| prefs.ui_mode = mode);
        session.connect(state);
        let (app, page, cx) = testing::open(cx, session, Mixer::new);
        cx.simulate_resize(size(px(1400.0), px(1200.0)));
        cx.run_until_parked();
        (app, page, cx)
    }

    fn state(app: &AppHandle, cx: &mut VisualTestContext) -> DaemonState {
        cx.update(|_, cx| app.model(cx).state().cloned().expect("connected"))
    }

    #[gpui::test]
    fn volumes_and_mutes_change_only_their_row_and_leave_no_undo_step(cx: &mut TestAppContext) {
        let (app, _, cx) = open(cx, UiMode::Simple, demo::state());
        click(cx, "volume-spotify.88");
        let half = state(&app, cx).apps[1].volume;
        assert!(
            (half - 0.5).abs() < 0.02,
            "a click in the middle gives {half}"
        );
        press(cx, "right");
        assert!(state(&app, cx).apps[1].volume > half);
        click(cx, "mute-spotify.88");
        click(cx, "mute-discord.12");
        click(cx, HDMI_VOLUME);
        click(cx, HDMI_MUTE);

        let now = state(&app, cx);
        let muted: Vec<bool> = now.apps.iter().map(|app| app.muted).collect();
        assert_eq!(muted, [false, true, false]);
        assert!((now.apps[0].volume - 1.0).abs() < 1e-9);
        assert!((now.sinks[2].volume - 0.5).abs() < 0.02);
        assert!(now.sinks[2].muted && !now.sinks[0].muted);
        assert!(!cx.update(|_, cx| app.model(cx).can_undo()));
    }

    #[gpui::test]
    fn the_master_slider_moves_the_active_output(cx: &mut TestAppContext) {
        let mut sample = demo::state();
        sample.active_output = Some(sample.sinks[1].name.clone());
        let (app, _, cx) = open(cx, UiMode::Simple, sample);
        click(cx, "master-volume");
        let now = state(&app, cx);
        assert!((now.sinks[1].volume - 0.5).abs() < 0.02);
        assert!((now.sinks[0].volume - 0.85).abs() < 1e-9);
    }

    #[gpui::test]
    fn a_double_click_sets_a_volume_to_full(cx: &mut TestAppContext) {
        let mut sample = demo::state();
        sample.active_output = Some(sample.sinks[0].name.clone());
        for sink in &mut sample.sinks {
            sink.volume = 0.3;
        }
        for app in &mut sample.apps {
            app.volume = 0.3;
        }
        let (app, _, cx) = open(cx, UiMode::Simple, sample);
        for slider in ["volume-spotify.88", HDMI_VOLUME, "master-volume"] {
            let at = testing::bounds(cx, slider).center();
            for click_count in [1, 2] {
                cx.simulate_event(MouseDownEvent {
                    position: at,
                    modifiers: Modifiers::none(),
                    button: MouseButton::Left,
                    click_count,
                    first_mouse: false,
                });
                cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            }
        }
        let now = state(&app, cx);
        for volume in [now.apps[1].volume, now.sinks[2].volume, now.sinks[0].volume] {
            assert!((volume - 1.0).abs() < 1e-9, "{volume}");
        }
    }

    #[gpui::test]
    fn the_master_row_says_that_the_output_is_muted(cx: &mut TestAppContext) {
        let mut sample = demo::state();
        sample.active_output = Some(sample.sinks[1].name.clone());
        let (app, _, cx) = open(cx, UiMode::Simple, sample.clone());
        assert!(cx.debug_bounds("master-muted").is_none());
        sample.sinks[1].muted = true;
        cx.update(|_, cx| app.update(cx, |session| session.connect(sample)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("master-muted").is_some());
    }

    /// What the page sends to a daemon that is in `state`.
    fn sent_by(
        cx: &mut TestAppContext,
        state: DaemonState,
        act: impl FnOnce(&mut VisualTestContext),
    ) -> Vec<Command> {
        let mut session = Session::offline();
        session
            .model
            .update_prefs(|prefs| prefs.ui_mode = UiMode::Advanced);
        session.connect(state);
        let (app, _, cx) = testing::open(cx, session, Mixer::new);
        cx.simulate_resize(size(px(1400.0), px(1200.0)));
        cx.run_until_parked();
        cx.update(|_, cx| app.update(cx, Session::sent));
        act(cx);
        cx.update(|_, cx| app.update(cx, Session::sent))
    }

    #[gpui::test]
    fn the_picker_pins_an_output(cx: &mut TestAppContext) {
        let sent = sent_by(cx, demo::state(), |cx| {
            click(cx, "output-picker");
            press(cx, "down");
            press(cx, "enter");
        });
        assert!(
            matches!(&sent[..], [Command::SetOutputTarget { node_name }] if node_name == "alsa_output.usb-D1"),
            "{sent:?}"
        );
    }

    #[gpui::test]
    fn the_picker_follows_the_system_again(cx: &mut TestAppContext) {
        let mut pinned = demo::state();
        pinned.preferred_output = pinned.active_output.clone();
        let sent = sent_by(cx, pinned, |cx| {
            click(cx, "output-picker");
            press(cx, "home");
            press(cx, "enter");
        });
        assert!(
            matches!(&sent[..], [Command::FollowSystemOutput]),
            "{sent:?}"
        );
    }

    #[gpui::test]
    fn channel_tools_need_advanced_mode(cx: &mut TestAppContext) {
        let (app, _, cx) = open(cx, UiMode::Simple, demo::state());
        assert!(!shown(cx, "swap") && !shown(cx, "eye-0"));
        cx.update(|_, cx| {
            app.update(cx, |session| {
                session
                    .model
                    .update_prefs(|prefs| prefs.ui_mode = UiMode::Advanced);
            });
        });
        cx.run_until_parked();
        assert!(shown(cx, "swap") && shown(cx, "per-channel") && shown(cx, "eye-1"));
    }

    #[gpui::test]
    fn the_channel_curves_show_only_where_channels_can_differ(cx: &mut TestAppContext) {
        let mut sample = demo::state();
        for band in &mut sample.bands {
            band.channels = resonance_ipc::ChannelMask::ALL;
        }
        let (app, _, cx) = open(cx, UiMode::Advanced, sample.clone());
        let split = |on: bool, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                app.update(cx, |session| {
                    session
                        .model
                        .update_prefs(|prefs| prefs.per_channel_eq = on);
                });
            });
            cx.run_until_parked();
        };
        split(false, cx);
        assert!(shown(cx, "per-channel") && !shown(cx, "eye-0"));
        split(true, cx);
        assert!(shown(cx, "eye-0"));
        // A band for one channel makes a difference even while the switch is off.
        split(false, cx);
        sample.bands[0].channels = resonance_ipc::ChannelMask::single(0);
        cx.update(|_, cx| app.update(cx, |session| session.connect(sample)));
        cx.run_until_parked();
        assert!(shown(cx, "eye-0"));
    }

    #[gpui::test]
    fn the_swap_switch_swaps_a_straight_routing(cx: &mut TestAppContext) {
        let sent = sent_by(cx, demo::state(), |cx| {
            assert!(!shown(cx, "clear-routing"));
            click(cx, "swap");
        });
        assert!(
            matches!(&sent[..], [Command::SwapChannels { a: 0, b: 1 }]),
            "{sent:?}"
        );
    }

    #[gpui::test]
    fn a_swapped_routing_is_cleared_by_the_switch_and_the_button(cx: &mut TestAppContext) {
        let mut swapped = demo::state();
        swapped.routing = Some(RoutingMatrix::swap(2, 0, 1));
        let sent = sent_by(cx, swapped, |cx| {
            click(cx, "swap");
            click(cx, "clear-routing");
        });
        assert!(
            matches!(&sent[..], [Command::ClearRouting, Command::ClearRouting]),
            "{sent:?}"
        );
    }

    #[gpui::test]
    fn an_eye_hides_and_shows_its_curve(cx: &mut TestAppContext) {
        let (_, page, cx) = open(cx, UiMode::Advanced, demo::state());
        click(cx, "eye-1");
        assert!(page.read_with(cx, |page, _| page.hidden.contains(&1)));
        press(cx, "enter");
        assert!(page.read_with(cx, |page, _| page.hidden.is_empty()));
    }

    #[test]
    fn level_bars_span_the_floor_to_full_scale() {
        assert!(lit(0.0).abs() < f32::EPSILON);
        assert!(lit(0.001).abs() < 1e-5);
        assert!((lit(0.031_622_8) - 0.5).abs() < 1e-3);
        assert!((lit(2.0) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn pictures_follow_the_name_and_the_connection() {
        assert_eq!(app_icon("Firefox"), Icon::Globe);
        assert_eq!(app_icon("Spotify"), Icon::MusicNotes);
        assert_eq!(app_icon("something else"), Icon::AppWindow);
        assert_eq!(
            output_icon("alsa_output.pci", "My Headphones"),
            Icon::Headphones
        );
        assert_eq!(output_icon("bluez_output.AC", "Kitchen"), Icon::Bluetooth);
    }
}
