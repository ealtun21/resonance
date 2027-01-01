//! The Mixer page. At the left what plays and how loud: the output in use with its levels,
//! then the applications. At the right where it goes: the outputs, and in Advanced mode the
//! channel controls and what the EQ does to each channel.

use std::collections::BTreeSet;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FocusHandle, Focusable, Hsla, IntoElement,
    Pixels, Render, Role, SharedString, Stateful, Window, div, prelude::*, px,
};
use resonance_ipc::{AppStream, DaemonState, RoutingMatrix, SinkVolume};

use super::{Columns, WidthClass, WindowClass, page_frame, section};
use crate::app::AppHandle;
use crate::curve::{Response, ViewRange, display_range};
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Button, EmptyState, IconButton, Meter, MiniPlot, ScrollArea, SectionHead, Select,
    SelectItem, Series, Slider, SliderRow, SliderStyle, Tag, TagTone, Toggle, ValueRange,
};
use crate::model::Model;
use crate::model::actions::Switch;
use crate::model::event::Changes;
use crate::model::prefs::UiMode;
use crate::model::{format, labels};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt, Tint};

/// 0 to 100 %. A boost above that is set elsewhere and shows as its number.
const VOLUME: ValueRange = ValueRange::new(0.0, 1.0, 0.01);
/// The quiet end of the level bars.
const METER_FLOOR_DB: f32 = -60.0;
const CURVE_POINTS: usize = 240;
/// The plot of the channels takes the spare height of its column between these two; in
/// one column it has the lower one.
const PLOT_H: (Pixels, Pixels) = (px(120.0), px(320.0));

/// How the page is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// One column, and the page scrolls.
    Single,
    /// Two columns that scroll on their own.
    Split,
}

impl Layout {
    fn of(window: &Window, cx: &App) -> Self {
        match WindowClass::of(window, cx).width {
            WidthClass::Compact => Self::Single,
            WidthClass::Regular | WidthClass::Wide => Self::Split,
        }
    }
}

/// The part of the "Output" section a view of the meters draws.
#[derive(Debug, Clone, Copy)]
enum MeterPart {
    /// The rows "Level in" and "Level out" under the master row.
    Levels,
    /// The tag in the heading: clipping or not.
    Clip,
}

/// Input and output level, or the clip tag. A view of its own because it changes 30 times
/// a second.
struct MasterMeters {
    app: AppHandle,
    part: MeterPart,
}

impl MasterMeters {
    fn new(app: AppHandle, part: MeterPart, cx: &mut Context<Self>) -> Self {
        cx.observe(app.meters(), |_, _, cx| cx.notify()).detach();
        Self { app, part }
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
        let row = |id: &'static str, name: &'static str, peak: f32| {
            SliderRow::new(id, name)
                // Blank where a volume has its icon and its mute button, so that the bar
                // stands under the sliders.
                .leading(div().w(t.size.icon_nav))
                .slider(
                    div()
                        .debug_selector(move || id.to_owned())
                        .child(Meter::new(lit(peak))),
                )
                // The value has a column of its own here and needs no padding.
                .value(format::level(peak).trim_start().to_owned())
                .trailing(div().w(t.size.icon_button))
                .compact()
        };
        match self.part {
            MeterPart::Levels => div()
                .debug_selector(|| "master-meters".into())
                .child(row("level-in", "Level in", levels.in_peak))
                .child(row("level-out", "Level out", levels.out_peak).last())
                .into_any_element(),
            MeterPart::Clip if meters.clipping => {
                Tag::new("clipping").tone(TagTone::Warn).into_any_element()
            }
            MeterPart::Clip => Tag::new("no clipping")
                .tone(TagTone::Boost)
                .into_any_element(),
        }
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

/// One volume row: what it is and how loud.
struct Strip {
    /// Stable while the list around it changes, so that a drag stays on its row.
    key: String,
    icon: Icon,
    name: String,
    volume: f64,
    muted: bool,
    tag: Option<AnyElement>,
}

pub(crate) struct Mixer {
    app: AppHandle,
    focus: FocusHandle,
    levels: Entity<MasterMeters>,
    clip: Entity<MasterMeters>,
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
        let meters = |part, cx: &mut Context<Self>| {
            let app = app.clone();
            cx.new(|cx| MasterMeters::new(app, part, cx))
        };
        Self {
            curves: app.model(cx).state().map_or_default(Curves::of),
            levels: meters(MeterPart::Levels, cx),
            clip: meters(MeterPart::Clip, cx),
            app,
            focus: cx.focus_handle(),
            hidden: BTreeSet::new(),
        }
    }

    /// The output in use: the picker in the name's place, then its volume like any other.
    fn master(&self, state: &DaemonState, cx: &App) -> SliderRow {
        let t = cx.theme();
        let row = SliderRow::new("master", "Output")
            .icon(Icon::SpeakerHigh)
            .name_slot(self.output_picker(state, cx));
        let sink = state
            .sinks
            .iter()
            .find(|sink| Some(&sink.name) == state.active_output.as_ref());
        let Some(sink) = sink else {
            // The sentence starts where the rows below have their sliders, so the value and
            // the button keep their room; it may run on into the empty value column.
            return row
                .slider(
                    div()
                        .whitespace_nowrap()
                        .text_spec(t.role(TextRole::Help))
                        .child("This output has no volume control"),
                )
                .value("")
                .trailing(div().w(t.size.icon_button));
        };
        let (label, mute) = (output_label(sink), Switch::from(sink.muted));
        row.when(sink.muted, |row| {
            row.muted().tag(
                div()
                    .debug_selector(|| "master-muted".into())
                    .child(Tag::new("muted").tone(TagTone::Warn)),
            )
        })
        .slider(
            div()
                .debug_selector(|| "master-volume".into())
                .child(self.volume_slider(
                    label,
                    sink.volume,
                    mute,
                    &sink.name,
                    Model::set_sink_volume,
                )),
        )
        .value(format::volume(sink.volume))
        .trailing(
            div()
                .debug_selector(|| "master-mute".into())
                .child(self.mute_button(label, mute, &sink.name, Model::set_sink_mute)),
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
            // As wide as the name column lets it be.
            .w(t.size.tooltip_max_w)
            .max_w_full()
            .child(select)
    }

    fn volume_slider(
        &self,
        label: &str,
        volume: f64,
        mute: Switch,
        key: &str,
        set: fn(&mut Model, &str, f64),
    ) -> Slider {
        let (app, key) = (self.app.clone(), key.to_owned());
        Slider::new("volume", volume.min(VOLUME.max()), VOLUME)
            .kind(SliderStyle::Standard)
            .label(format!("{label} volume"))
            .default_value(VOLUME.max())
            // Silenced, but it can still be set.
            .when(mute.is_on(), Slider::muted)
            .on_change(move |volume, _, cx| {
                app.update(cx, |session| set(&mut session.model, &key, *volume));
            })
    }

    fn mute_button(
        &self,
        name: &str,
        mute: Switch,
        key: &str,
        set: fn(&mut Model, &str, Switch),
    ) -> IconButton {
        let (glyph, verb, next) = match mute {
            Switch::On => (Icon::SpeakerSlashFill, "Unmute", Switch::Off),
            Switch::Off => (Icon::SpeakerHigh, "Mute", Switch::On),
        };
        let (app, key) = (self.app.clone(), key.to_owned());
        IconButton::new("mute", glyph, format!("{verb} {name}"))
            .when(mute.is_on(), IconButton::alert)
            .on_click(move |_, _, cx| {
                app.update(cx, |session| set(&mut session.model, &key, next));
            })
    }

    fn volume_row(
        &self,
        strip: Strip,
        set_volume: fn(&mut Model, &str, f64),
        set_mute: fn(&mut Model, &str, Switch),
    ) -> SliderRow {
        let mute = Switch::from(strip.muted);
        let slider = self.volume_slider(&strip.name, strip.volume, mute, &strip.key, set_volume);
        let button = self.mute_button(&strip.name, mute, &strip.key, set_mute);
        let (volume_selector, mute_selector) = (strip.key.clone(), strip.key.clone());
        SliderRow::new(SharedString::from(strip.key), strip.name)
            .icon(strip.icon)
            .when_some(strip.tag, SliderRow::tag)
            .slider(
                div()
                    .debug_selector(move || format!("volume-{volume_selector}"))
                    .child(slider),
            )
            .value(format::volume(strip.volume))
            .trailing(
                div()
                    .debug_selector(move || format!("mute-{mute_selector}"))
                    .child(button),
            )
            .when(strip.muted, SliderRow::muted)
    }

    fn applications(&self, state: &DaemonState, cx: &App) -> Div {
        if state.apps.is_empty() {
            return list(cx).child(
                div()
                    .debug_selector(|| "no-applications".into())
                    .child(EmptyState::line("Nothing is playing")),
            );
        }
        let rows = state.apps.iter().map(|app: &AppStream| {
            let strip = Strip {
                key: app.key.clone(),
                icon: app_icon(&app.display_name),
                name: app.display_name.clone(),
                volume: app.volume,
                muted: app.muted,
                tag: None,
            };
            let row = self.volume_row(strip, Model::set_app_volume, Model::set_app_mute);
            if app.active || app.muted {
                row
            } else {
                row.name_slot(idle_name(&app.display_name, cx))
            }
        });
        list(cx).children(last_without_line(rows))
    }

    fn outputs(&self, state: &DaemonState, cx: &App) -> Div {
        if state.sinks.is_empty() {
            return list(cx).child(
                div()
                    .debug_selector(|| "no-outputs".into())
                    .child(EmptyState::line("No output volumes")),
            );
        }
        let rows = state.sinks.iter().map(|sink| {
            let active = Some(&sink.name) == state.active_output.as_ref();
            let label = output_label(sink);
            let strip = Strip {
                key: sink.name.clone(),
                icon: output_icon(&sink.name, label),
                name: label.to_owned(),
                volume: sink.volume,
                muted: sink.muted,
                // Only the one in use says so: a tag on every other row would say nothing.
                tag: active.then(|| {
                    div()
                        .debug_selector(|| "output-active".into())
                        .child(Tag::new("active").tone(TagTone::Boost))
                        .into_any_element()
                }),
            };
            self.volume_row(strip, Model::set_sink_volume, Model::set_sink_mute)
        });
        list(cx).children(last_without_line(rows))
    }

    fn channels(&self, state: &DaemonState, cx: &App) -> Div {
        let t = cx.theme();
        let summary = std::iter::once(labels::channel_count_label(
            state.channels,
            state.out_channels,
        ))
        .chain((!state.channel_layout.is_empty()).then(|| state.channel_layout.join(" ")))
        .collect::<Vec<_>>()
        .join(" · ");
        let head = SectionHead::new("Channels").note(summary);
        if state.channels < 2 {
            return section(head, cx).child(
                list(cx).child(EmptyState::line("Stereo or multichannel output required.")),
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
        let head = if state.routing.is_some() {
            let app = self.app.clone();
            head.action(
                div().debug_selector(|| "clear-routing".into()).child(
                    Button::new("clear-routing", "Clear routing")
                        .size(ControlSize::H28)
                        .icon(Icon::X)
                        .tooltip("Remove channel routing (straight passthrough)")
                        .on_click(move |_, _, cx| {
                            app.update(cx, |session| session.model.clear_routing());
                        }),
                ),
            )
        } else {
            head
        };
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
        section(head, cx).child(
            list(cx)
                .child(switch_row(
                    kit::with_tooltip(swap, Some(swap_hint.into()), cx),
                    "Swap L / R",
                    custom.then(|| "other routing is active".into()),
                    cx,
                ))
                .child(
                    switch_row(
                        div().debug_selector(|| "per-channel".into()).child(split),
                        "Per-channel EQ",
                        Some(hint.into()),
                        cx,
                    )
                    .border_t(t.size.border)
                    .border_color(t.border),
                ),
        )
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

    /// What the EQ does to each channel: the heading, the plot and the legend under it.
    fn response(
        &self,
        state: &DaemonState,
        layout: Layout,
        cx: &mut Context<Self>,
    ) -> (SectionHead, Div, Div) {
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
                    .h_full()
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
        let (least, most) = (t.scaled(PLOT_H.0), t.scaled(PLOT_H.1));
        let plot = div()
            .debug_selector(|| "channel-plot".into())
            .map(|frame| match layout {
                Layout::Single => frame.flex_none().h(least),
                // The spare height of the column, within limits.
                Layout::Split => frame
                    .flex_grow(1.0)
                    .flex_shrink_0()
                    .flex_basis(least)
                    .max_h(most),
            })
            .child(plot);
        let legend: Vec<(usize, SharedString, Hsla)> = curves
            .channels
            .iter()
            .enumerate()
            .map(|(channel, curve)| (channel, curve.label.clone().into(), color(channel)))
            .collect();
        let legend = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap_x(t.space.s8)
            // The first eye stands on the plot's left edge; its padding is for the hover.
            .ml(-t.space.s6)
            .children(legend.into_iter().map(|(channel, label, color)| LegendEye {
                channel,
                label,
                color,
                shown: Switch::from(!self.hidden.contains(&channel)),
                page: cx.entity(),
            }));
        let head = SectionHead::new("Per-channel response")
            .note(format!("{about} \u{b7} \u{b1}{range:.0} dB"));
        (head, plot, legend)
    }
}

/// An eye, a sample of the line and a channel name: shows or hides that channel's curve.
/// The legend of the graph has the same form.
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
        // The eye stays neutral: the line beside it carries the colour.
        let (glyph, tone, verb) = match shown {
            Switch::On => (Icon::Eye, t.text_secondary, "Hide"),
            Switch::Off => (Icon::EyeSlash, t.text_muted, "Show"),
        };
        let radius = t.radius.small;
        let tooltip = SharedString::from(format!("{verb} {label}"));
        let line = div()
            .flex_none()
            .w(t.space.s16)
            .h(t.size.curve)
            .rounded(t.radius.track)
            .bg(color)
            .when(!shown.is_on(), |line| line.opacity(t.disabled_opacity));
        let eye: Stateful<Div> = div()
            .id(id)
            .debug_selector(move || format!("eye-{channel}"))
            .track_focus(&focus)
            .relative()
            .flex()
            .items_center()
            .gap(t.space.s6)
            .h(t.size.slider_box)
            .px(t.space.s6)
            .rounded(radius)
            .text_spec(t.role(TextRole::Legend))
            .text_color(tone)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|s| s.bg(t.accent_tint(Tint::Hover)))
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
            .child(icon(glyph).size(t.size.icon_sm).color(tone))
            .child(line)
            .child(label)
            .children(kit::focus_ring(&focus, radius, window, cx));
        kit::with_tooltip(eye, Some(tooltip), cx)
    }
}

/// The rows of a section, under the line that closes its heading.
fn list(cx: &App) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_col()
        .border_t(t.size.border)
        .border_color(t.border)
}

/// `rows` with the line under the last one left out: nothing follows it.
fn last_without_line(
    rows: impl ExactSizeIterator<Item = SliderRow>,
) -> impl Iterator<Item = SliderRow> {
    let last = rows.len().saturating_sub(1);
    rows.enumerate()
        .map(move |(index, row)| row.when(index == last, SliderRow::last))
}

/// The name of an application that is listed but plays nothing: quieter than one that
/// plays. `SliderRow` has no tone for it.
fn idle_name(name: &str, cx: &App) -> impl IntoElement + use<> {
    let t = cx.theme();
    let name = SharedString::from(name.to_owned());
    kit::with_tooltip(
        div()
            .id("name")
            .truncate()
            .text_spec(t.role(TextRole::RowTitle))
            .text_color(t.text_secondary)
            .child(name.clone()),
        Some(name),
        cx,
    )
}

/// A row that switches one thing: its name, a quiet note after it on the same line, and
/// the switch at the right end.
fn switch_row(
    toggle: impl IntoElement,
    label: &'static str,
    hint: Option<SharedString>,
    cx: &App,
) -> Div {
    let t = cx.theme();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(t.space.s12)
        .h(t.height.row)
        .px(t.space.s12)
        .child(
            div()
                .flex_none()
                .text_spec(t.role(TextRole::RowTitle))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_spec(t.role(TextRole::Caption))
                .children(hint),
        )
        .child(toggle)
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
        let layout = Layout::of(window, cx);
        let advanced = self.app.read(cx).mode() == UiMode::Advanced;
        let response = (advanced && self.has_channel_curves(&state, cx))
            .then(|| self.response(&state, layout, cx));
        let t = cx.theme();
        let margin = WindowClass::of(window, cx).margin(t);
        let output = section(
            SectionHead::new("Output")
                .note("what plays, and how loud")
                .action(self.clip.clone()),
            cx,
        )
        .flex_none()
        .child(
            list(cx)
                .child(self.master(&state, cx))
                .child(self.levels.clone()),
        );
        let applications_head = SectionHead::new("Applications").note("per-app volume");
        let applications = self.applications(&state, cx);
        let outputs = section(
            SectionHead::new("Outputs").note("device volume, synced with the system"),
            cx,
        )
        .flex_none()
        .child(self.outputs(&state, cx));
        let channels = advanced.then(|| self.channels(&state, cx).flex_none());
        let sections = || div().flex().flex_col().gap(t.space.section);
        match layout {
            Layout::Split => {
                // Down to the lower edge of the page: a row cut there says that there is more.
                let scroll = |id: &'static str| ScrollArea::new(id).flex_1().min_h_0().mb(-margin);
                // The output stays, and the applications scroll under their heading.
                let left = sections().flex_1().min_h_0().child(output).child(
                    section(applications_head, cx)
                        .flex_1()
                        .min_h_0()
                        .child(scroll("mixer-applications").child(applications.pb(margin))),
                );
                // Sections stand further apart than the parts of one.
                let (between, apart) = (t.space.s12, t.space.section - t.space.s12);
                let right = div()
                    .flex()
                    .flex_col()
                    // At least as high as the column, so that the plot has a spare height.
                    .min_h_full()
                    .gap(between)
                    .pb(margin)
                    .child(outputs)
                    .children(channels.map(|channels| channels.mt(apart)))
                    .children(
                        response
                            .map(|(head, plot, legend)| {
                                [
                                    div().flex_none().mt(apart).child(head).into_any_element(),
                                    plot.into_any_element(),
                                    legend.into_any_element(),
                                ]
                            })
                            .into_iter()
                            .flatten(),
                    );
                page.child(
                    page_frame(window, cx).child(
                        Columns::new()
                            .column(left)
                            .column(scroll("mixer-side").child(right)),
                    ),
                )
            }
            Layout::Single => page.child(
                ScrollArea::new("mixer").size_full().child(
                    div().p(margin).child(
                        Columns::new().column(
                            sections()
                                .child(output)
                                .child(section(applications_head, cx).child(applications))
                                .child(outputs)
                                .children(channels)
                                .children(response.map(|(head, plot, legend)| {
                                    section(head, cx).child(plot).child(legend)
                                })),
                        ),
                    ),
                ),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Modifiers, MouseButton, MouseDownEvent, ScrollDelta, ScrollEvent, TestAppContext,
        VisualTestContext, point, px, size,
    };
    use resonance_ipc::Command;

    use super::*;
    use crate::model::demo;
    use crate::model::session::Session;
    use crate::testing::{self, bounds, click, press, shown};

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
        resize(cx, 1400.0, 1200.0);
        (app, page, cx)
    }

    fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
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
        // Two columns at their narrowest: the tag must not cut the name of the output.
        resize(cx, 1240.0, 760.0);
        let picker = bounds(cx, "output-picker").size.width;
        sample.sinks[1].muted = true;
        cx.update(|_, cx| app.update(cx, |session| session.connect(sample)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("master-muted").is_some());
        assert!((bounds(cx, "output-picker").size.width - picker).abs() < px(1.0));
    }

    #[gpui::test]
    fn the_master_row_mutes_the_output_in_use(cx: &mut TestAppContext) {
        let mut sample = demo::state();
        sample.active_output = Some(sample.sinks[1].name.clone());
        let (app, _, cx) = open(cx, UiMode::Simple, sample);
        click(cx, "master-mute");
        let now = state(&app, cx);
        assert!(now.sinks[1].muted && !now.sinks[0].muted);
        assert!(shown(cx, "master-muted"));
        click(cx, "master-mute");
        assert!(!state(&app, cx).sinks[1].muted);
    }

    #[gpui::test]
    fn only_the_output_in_use_carries_a_tag(cx: &mut TestAppContext) {
        // The output of the sample has no volume of its own: no row is the one in use.
        let mut sample = demo::state();
        let (app, _, cx) = open(cx, UiMode::Simple, sample.clone());
        assert!(!shown(cx, "output-active"));
        sample.active_output = Some(sample.sinks[2].name.clone());
        cx.update(|_, cx| app.update(cx, |session| session.connect(sample)));
        cx.run_until_parked();
        let (tag, row) = (bounds(cx, "output-active"), bounds(cx, HDMI_VOLUME));
        assert!((tag.center().y - row.center().y).abs() < px(1.0));
        assert!(tag.right() < row.left());
    }

    #[gpui::test]
    fn the_page_has_two_columns_in_a_regular_window_and_one_below(cx: &mut TestAppContext) {
        let (_, _, cx) = open(cx, UiMode::Advanced, demo::state());
        // What plays at the left, where it goes at the right.
        resize(cx, 1240.0, 680.0);
        let (picker, apps) = (bounds(cx, "output-picker"), bounds(cx, "volume-spotify.88"));
        assert!(picker.bottom() < apps.top());
        for right in [HDMI_VOLUME, "swap", "channel-plot", "eye-0"] {
            assert!(bounds(cx, right).left() > apps.right(), "{right}");
        }
        // One column: output, applications, outputs, channels, response.
        resize(cx, 900.0, 600.0);
        let order = [
            "output-picker",
            "volume-spotify.88",
            HDMI_VOLUME,
            "swap",
            "channel-plot",
            "eye-0",
        ]
        .map(|selector| bounds(cx, selector).top());
        assert!(order.is_sorted(), "{order:?}");
        assert_eq!(
            bounds(cx, "volume-spotify.88").left(),
            bounds(cx, HDMI_VOLUME).left()
        );
    }

    #[gpui::test]
    fn every_volume_and_level_has_its_slider_in_one_column(cx: &mut TestAppContext) {
        let mut sample = demo::state();
        sample.active_output = Some(sample.sinks[0].name.clone());
        let (_, _, cx) = open(cx, UiMode::Simple, sample);
        let t = cx.update(|_, cx| cx.theme().size);
        let near = |a: Pixels, b: Pixels| (a - b).abs() < px(0.6);
        for (width, height) in [(720.0, 480.0), (1240.0, 680.0), (1920.0, 1040.0)] {
            resize(cx, width, height);
            let master = bounds(cx, "master-volume");
            for other in [
                "volume-firefox.41",
                "volume-discord.12",
                "level-in",
                "level-out",
            ] {
                let other = bounds(cx, other);
                assert!(
                    near(other.left(), master.left()) && near(other.right(), master.right()),
                    "{width}: {other:?} under {master:?}"
                );
            }
            // No slider is longer than its limit or shorter than it may get.
            let long = master.size.width;
            assert!(
                long > t.slider_min_w && long < t.slider_max_w + px(0.6),
                "{long:?}"
            );
            // The mute button ends the row inside the window.
            let mute = bounds(cx, "mute-firefox.41");
            assert!(master.right() < mute.left() && mute.right() < px(width));
        }
        // The widest window gives a slider its full length, and a row no more than its own.
        assert!(near(bounds(cx, "master-volume").size.width, t.slider_max_w));
        let outputs = bounds(cx, HDMI_MUTE).right() - bounds(cx, "volume-firefox.41").left();
        assert!(outputs > t.row_max_w, "two columns: {outputs:?}");
    }

    #[gpui::test]
    fn a_section_without_rows_says_so_in_one_line(cx: &mut TestAppContext) {
        let mut sample = demo::state();
        sample.apps.clear();
        sample.sinks.clear();
        let (_, _, cx) = open(cx, UiMode::Simple, sample);
        let row = cx.update(|_, cx| cx.theme().height.row);
        assert_eq!(bounds(cx, "no-applications").size.height, row);
        assert_eq!(bounds(cx, "no-outputs").size.height, row);
    }

    #[gpui::test]
    fn many_applications_scroll_under_the_output_and_their_heading(cx: &mut TestAppContext) {
        let mut sample = demo::state();
        sample.apps = (0..15)
            .map(|n| AppStream {
                key: format!("app.{n}"),
                display_name: format!("Application {n}"),
                pid: None,
                volume: 1.0,
                muted: false,
                active: true,
            })
            .collect();
        let (_, _, cx) = open(cx, UiMode::Simple, sample);
        resize(cx, 1240.0, 680.0);
        let places = |cx: &mut VisualTestContext| {
            ["output-picker", "level-out", HDMI_VOLUME, "volume-app.0"]
                .map(|selector| bounds(cx, selector).top())
        };
        let before = places(cx);
        assert!(bounds(cx, "volume-app.14").top() > px(680.0));
        let position = bounds(cx, "volume-app.3").center();
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
            ..ScrollEvent::default()
        });
        cx.run_until_parked();
        let after = places(cx);
        assert_eq!(after[..3], before[..3]);
        assert_eq!(after[3], before[3] - px(120.0));
    }

    #[gpui::test]
    fn the_channel_plot_takes_the_spare_height_of_its_column_within_limits(
        cx: &mut TestAppContext,
    ) {
        let (_, _, cx) = open(cx, UiMode::Advanced, demo::state());
        let (least, most) = PLOT_H;
        let height = |cx: &mut VisualTestContext| bounds(cx, "channel-plot").size.height;
        // More room than the plot may take.
        assert_eq!(height(cx), most);
        // Some room: the plot takes it, and the legend ends at the page margin.
        resize(cx, 1240.0, 680.0);
        let some = height(cx);
        assert!(least < some && some < most, "{some:?}");
        let margin = cx.update(|_, cx| cx.theme().space.page);
        let end = bounds(cx, "eye-0").bottom();
        assert!((end - (px(680.0) - margin)).abs() < px(1.0), "{end:?}");
        // No room, or one column: its least height.
        resize(cx, 1240.0, 480.0);
        assert_eq!(height(cx), least);
        resize(cx, 900.0, 600.0);
        assert_eq!(height(cx), least);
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
