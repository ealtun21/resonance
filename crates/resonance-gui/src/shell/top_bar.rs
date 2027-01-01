//! The top bar, which is the title bar too: brand, power, preamp, output device, mode,
//! undo and redo, the profile switcher and the window buttons.

use gpui::{
    App, Context, Decorations, Div, ElementId, IntoElement, Pixels, Point, Role, SharedString,
    Window, div, point, prelude::*, px,
};

use resonance_ipc::DaemonState;

use super::{MODIFIER, Shell, save};
use crate::dialogs::confirm;
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Align, Divider, Fill, IconButton, Menu, MenuItem, NumberField, Segmented, Select, Slider,
    SliderStyle, ValueRange, chrome,
};
use crate::model::actions::{PREAMP_DB, Switch};
use crate::model::prefs::UiMode;
use crate::model::{Connection, format};
use crate::pages::mixer::follow_system;
use crate::theme::{ActiveTheme, TextRole, TextStyleExt, Tint, Tokens};

const POWER_H: Pixels = px(32.0);
/// The preamp slider: at the least, and in full.
const PREAMP_SLIDER_W: (Pixels, Pixels) = (px(64.0), px(120.0));
const PREAMP_STEP_DB: f64 = 0.1;
/// The device and profile boxes at the least, with some ten letters of the name, and in full.
const DEVICE_W: (Pixels, Pixels) = (px(170.0), px(228.0));
const PROFILE_W: (Pixels, Pixels) = (px(124.0), px(200.0));
pub(super) const NOT_CONNECTED: &str = "Not connected to the daemon";
/// macOS draws its three window buttons on the left of the bar: their height, and the
/// room they take with the gap after them. The system draws them: the zoom does not apply.
const TRAFFIC_LIGHT_H: Pixels = px(16.0);
const TRAFFIC_LIGHTS_W: f32 = 68.0;

/// Where macOS puts its window buttons: centred on the bar, in line with the page edge.
pub(crate) fn traffic_lights(cx: &App) -> Point<Pixels> {
    let t = cx.theme();
    point(t.space.card_x, (t.height.top_bar - TRAFFIC_LIGHT_H) / 2.0)
}

/// What the bar has given up to fit the window, in the order it gives things up. The
/// device and profile boxes shrink to their least width before any of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Squeeze {
    Nothing,
    /// The word "Preamp".
    PreampLabel,
    /// And "Resonance" next to the glyph.
    Wordmark,
    /// And the dividers, with smaller gaps.
    Dividers,
    /// And half the preamp slider.
    LongSlider,
    /// And the rest of it: its number field stays.
    PreampSlider,
    /// And "ON" or "OFF" next to the power light.
    PowerWord,
    /// And the glyph.
    Glyph,
    /// And the name of the device: its icon stays.
    DeviceName,
    /// And the name of the profile: its icon stays.
    ProfileName,
    /// And undo and redo, which keep their shortcuts.
    History,
}

impl Squeeze {
    const ALL: [Self; 11] = [
        Self::Nothing,
        Self::PreampLabel,
        Self::Wordmark,
        Self::Dividers,
        Self::LongSlider,
        Self::PreampSlider,
        Self::PowerWord,
        Self::Glyph,
        Self::DeviceName,
        Self::ProfileName,
        Self::History,
    ];

    /// Whether the bar still has `part`.
    fn keeps(self, part: Self) -> bool {
        self < part
    }

    /// The width the bar needs, with the device and profile boxes at their smallest.
    /// `chrome` is what the window buttons take. The text widths are those of the
    /// bundled font, rounded up.
    fn needs(self, chrome: f32) -> f32 {
        const PAD: f32 = 16.0;
        const GLYPH: f32 = 19.0;
        const WORDMARK: f32 = 9.0 + 76.0;
        const POWER: f32 = 38.0;
        const POWER_WORD: f32 = 38.0;
        const PREAMP_LABEL: f32 = 46.0 + 8.0;
        const PREAMP_FIELD: f32 = 76.0;
        const MODE: f32 = 164.0;
        const HISTORY: f32 = 28.0 + 6.0 + 28.0;
        const DIVIDER: f32 = 1.0;
        const DEVICE_ICON: f32 = 58.0;
        const PROFILE_ICON: f32 = 74.0;

        let width = |part: Self, width: f32| if self.keeps(part) { width } else { 0.0 };
        let either = |part: Self, full: Pixels, least: f32| {
            if self.keeps(part) {
                f32::from(full)
            } else {
                least
            }
        };
        let gap = if self.keeps(Self::Dividers) {
            14.0
        } else {
            8.0
        };
        let slider = self
            .slider_width()
            .map_or(0.0, |slider| f32::from(slider) + 8.0);
        // Power, preamp, device, spacer, mode and profile are always there.
        let mut parts = 6.0;
        let mut total = 2.0 * PAD
            + width(Self::Wordmark, WORDMARK)
            + POWER
            + width(Self::PowerWord, POWER_WORD)
            + width(Self::PreampLabel, PREAMP_LABEL)
            + slider
            + PREAMP_FIELD
            + either(Self::DeviceName, DEVICE_W.0, DEVICE_ICON)
            + MODE
            + either(Self::ProfileName, PROFILE_W.0, PROFILE_ICON);
        if self.keeps(Self::Glyph) {
            parts += 1.0;
            total += GLYPH;
        }
        if self.keeps(Self::History) {
            parts += 1.0;
            total += HISTORY;
        }
        if chrome > 0.0 {
            parts += 1.0;
            total += chrome;
        }
        if self.keeps(Self::Dividers) {
            parts += 3.0;
            total += 3.0 * DIVIDER;
        }
        total + (parts - 1.0) * gap
    }

    fn slider_width(self) -> Option<Pixels> {
        if self.keeps(Self::LongSlider) {
            Some(PREAMP_SLIDER_W.1)
        } else {
            self.keeps(Self::PreampSlider).then_some(PREAMP_SLIDER_W.0)
        }
    }

    /// The least squeezed bar that fits into `width`; both widths as at 100 % zoom.
    fn for_width(width: f32, chrome: f32) -> Self {
        Self::ALL
            .into_iter()
            .find(|squeeze| squeeze.needs(chrome) <= width)
            .unwrap_or(Self::History)
    }
}

/// The width of the bar that the window system's buttons take, ours or its own.
fn chrome_width(window: &Window, cx: &App) -> f32 {
    let t = cx.theme();
    if cfg!(target_os = "macos") {
        TRAFFIC_LIGHTS_W
    } else if cfg!(target_os = "linux")
        && matches!(window.window_decorations(), Decorations::Client { .. })
    {
        // Close, and what else `chrome::WindowButtons` draws on this desktop.
        let controls = window.window_controls();
        let extra = [controls.minimize, controls.maximize]
            .into_iter()
            .filter(|shown| *shown)
            .map(|_| t.size.icon_button + t.space.s2)
            .sum::<Pixels>();
        f32::from(t.size.icon_button + extra)
    } else {
        0.0
    }
}

/// A box that is between two widths, as the room allows, or as wide as its icons.
fn sized(content: Div, widths: Option<(Pixels, Pixels)>, t: &Tokens) -> Div {
    match widths {
        Some((least, full)) => content
            .flex_basis(t.scaled(full))
            .flex_shrink_1()
            .min_w(t.scaled(least)),
        None => content.flex_none(),
    }
}

/// An action that cannot be done without the daemon, and says so.
fn needs_daemon(item: MenuItem, connection: &Connection) -> MenuItem {
    match connection {
        Connection::Connected(_) => item,
        Connection::Connecting | Connection::Reconnecting(_) | Connection::Disconnected => {
            item.disabled().tooltip(NOT_CONNECTED)
        }
    }
}

/// What the output box shows while the pinned output is not there.
#[derive(Debug, PartialEq)]
struct Unplugged {
    text: String,
    icon: Icon,
}

fn unplugged(state: &DaemonState) -> Option<Unplugged> {
    let pinned = state.preferred_output.as_ref()?;
    if state.available_sinks.contains(pinned) {
        return None;
    }
    let pinned = state.sink_label(pinned);
    let playing = state.active_output.as_ref();
    Some(
        match playing.filter(|node| state.available_sinks.contains(node)) {
            // The daemon went on to another output: the sound is not gone, and must not look so.
            Some(node) => Unplugged {
                text: format!("{} · {pinned} missing", state.sink_label(node)),
                icon: Icon::SpeakerHigh,
            },
            None => Unplugged {
                text: format!("{pinned} · not connected"),
                icon: Icon::SpeakerSlashFill,
            },
        },
    )
}

impl Shell {
    fn brand(squeeze: Squeeze, cx: &App) -> impl IntoElement + use<> {
        let t = cx.theme();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s9)
            .text_spec(t.role(TextRole::Wordmark))
            .child(icon(Icon::BrandWave).size(t.size.icon_nav).color(t.accent))
            .children(squeeze.keeps(Squeeze::Wordmark).then_some("Resonance"))
    }

    fn power(
        &self,
        squeeze: Squeeze,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = ElementId::from("power");
        let focus = kit::focus_handle(&id, window, cx);
        let t = cx.theme();
        let model = self.app.model(cx);
        let live = model.connection().is_connected();
        let on = live && model.state().is_some_and(|state| state.enabled);
        let (label, color, hint) = match (live, on) {
            (true, true) => ("ON", t.boost, "Sound processing is on"),
            (true, false) => ("OFF", t.cut, "Sound processing is off"),
            // Without the daemon nothing is processed, and nobody switched it off.
            (false, _) => ("OFF", t.neutral.s500, NOT_CONNECTED),
        };
        let dot = div()
            .flex_none()
            .size(t.space.s8)
            .rounded(t.space.s8)
            .border(t.size.border)
            .border_color(color)
            .when(on, |dot| dot.bg(color));
        let button = div()
            .id(id)
            .debug_selector(|| "power".into())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .h(t.scaled(POWER_H))
            .px(t.space.s14)
            .rounded(t.radius.control)
            .border(t.size.border)
            .border_color(Tint::Outline.of(color))
            .bg(Tint::Hover.of(color))
            .text_spec(t.role(TextRole::Power))
            .text_color(color)
            .role(Role::Switch)
            .aria_label("Power")
            .aria_value(label)
            .child(dot)
            // As wide as the longer word, so that nothing moves when it changes.
            .children(
                squeeze
                    .keeps(Squeeze::PowerWord)
                    .then(|| div().min_w(t.size.icon_button).child(label)),
            );
        if !live {
            let button = button.opacity(t.disabled_opacity);
            return kit::with_tooltip(button, Some(hint.into()), cx);
        }
        let button = button
            .track_focus(&focus)
            .cursor_pointer()
            .hover(|s| s.bg(Tint::Pressed.of(color)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.app
                    .update(cx, |session| session.model.set_power(Switch::from(!on)));
            }))
            .children(kit::focus_ring(&focus, t.radius.control, window, cx));
        kit::with_tooltip(button, Some(hint.into()), cx)
    }

    fn preamp(&self, squeeze: Squeeze, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let state = self.app.model(cx).state();
        let live = self.app.model(cx).connection().is_connected();
        let db = state.map_or(0.0, |state| state.preamp_db);
        let range = ValueRange::new(*PREAMP_DB.start(), *PREAMP_DB.end(), PREAMP_STEP_DB)
            // The smallest step is the smallest one shown.
            .fine_step(PREAMP_STEP_DB);
        // A drag is one step for undo.
        let begin = || {
            cx.listener(|this, _: &f64, _, cx| {
                this.app.update(cx, |session| session.model.begin_gesture());
            })
        };
        let change = || {
            cx.listener(|this, db: &f64, _, cx| {
                this.app.update(cx, |session| session.model.set_preamp(*db));
            })
        };
        let end = || {
            cx.listener(|this, _: &f64, _, cx| {
                this.app.update(cx, |session| session.model.end_gesture());
            })
        };
        let slider = squeeze.slider_width().map(|width| {
            Slider::new("preamp", db, range)
                .kind(SliderStyle::Glow)
                .fill(Fill::FromZero)
                .default_value(0.0)
                .label("Preamp")
                .when(!live, Slider::disabled)
                .on_begin(begin())
                .on_change(change())
                .on_end(end())
                .w(t.scaled(width))
        });
        let field = NumberField::new("preamp-value", db, range)
            .format(format::gain)
            .label("Preamp")
            .when(!live, NumberField::disabled)
            .on_begin(begin())
            .on_change(change())
            .on_end(end());
        div()
            .debug_selector(|| "preamp".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s8)
            .children(squeeze.keeps(Squeeze::PreampLabel).then(|| {
                div()
                    .text_spec(t.role(TextRole::Control))
                    .text_color(t.neutral.s300)
                    .child("Preamp")
            }))
            .children(slider)
            .child(field)
    }

    /// The output device. The first entry follows the system's choice and shows what
    /// that is; the others pin one device, which may be unplugged now.
    fn device(&self, squeeze: Squeeze, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let live = self.app.model(cx).connection().is_connected();
        let state = self.app.model(cx).state();
        let sinks = state.map_or(&[][..], |state| &state.available_sinks);
        let pinned = state.and_then(|state| state.preferred_output.as_ref());
        let selected = match pinned {
            Some(node) => sinks.iter().position(|sink| sink == node).map(|at| at + 1),
            None => state.map(|_| 0),
        };
        let unplugged = state.and_then(unplugged);
        let named = squeeze.keeps(Squeeze::DeviceName);
        let nodes: Vec<String> = sinks.to_vec();
        let (placeholder, speaker) = match unplugged {
            Some(unplugged) => (unplugged.text, unplugged.icon),
            None if live => ("No output device".to_owned(), Icon::SpeakerHigh),
            None => ("Not connected".to_owned(), Icon::SpeakerHigh),
        };
        let select = Select::new("output", selected)
            .label("Output device")
            .leading_icon(speaker)
            .placeholder(placeholder)
            .when(!named, Select::icon_only)
            .map(|select| follow_system(select, state))
            .items(
                sinks
                    .iter()
                    .filter_map(|node| state.map(|state| state.sink_label(node))),
            )
            .when(!live, Select::disabled)
            .on_change(cx.listener(move |this, index: &usize, window, cx| {
                this.app.update(cx, |session| match index.checked_sub(1) {
                    None => session.model.follow_default_output(),
                    Some(pin) => {
                        if let Some(node) = nodes.get(pin) {
                            session.model.set_output(node.clone());
                        }
                    }
                });
                this.release_focus(window, cx);
            }));
        let device = chrome::no_drag(select.flex_1().min_w_0()).debug_selector(|| "output".into());
        sized(device, named.then_some(DEVICE_W), t)
    }

    fn mode(mode: UiMode, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = match mode {
            UiMode::Simple => 0,
            UiMode::Advanced => 1,
        };
        let switch = Segmented::new("mode", selected)
            .label("Mode")
            .option("Simple")
            .option("Advanced")
            .on_change(cx.listener(|this, index: &usize, window, cx| {
                let mode = if *index == 0 {
                    UiMode::Simple
                } else {
                    UiMode::Advanced
                };
                this.set_mode(mode, window, cx);
            }));
        chrome::no_drag(div().debug_selector(|| "mode".into()).child(switch)).flex_none()
    }

    fn history(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let model = self.app.model(cx);
        let undo = IconButton::new(
            "undo",
            Icon::ArrowCounterClockwise,
            format!("Undo ({MODIFIER}+Z)"),
        )
        .when(!model.can_undo(), IconButton::disabled)
        .on_click(cx.listener(|this, _, window, cx| this.undo(window, cx)));
        let redo = IconButton::new("redo", Icon::ArrowClockwise, format!("Redo ({MODIFIER}+Y)"))
            .when(!model.can_redo(), IconButton::disabled)
            .on_click(cx.listener(|this, _, window, cx| this.redo(window, cx)));
        chrome::no_drag(
            div()
                .debug_selector(|| "history".into())
                .flex()
                .items_center()
                .gap(t.space.s6)
                .child(undo)
                .child(redo),
        )
        .flex_none()
    }

    /// The profile that is loaded, with a dot that lights up while it has unsaved
    /// changes, and behind it the saved profiles to switch to.
    fn profile(
        &self,
        squeeze: Squeeze,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = ElementId::from("profile");
        let focus = kit::focus_handle(&id, window, cx);
        let t = cx.theme();
        let model = self.app.model(cx);
        let current = model.current_profile();
        let dirty = model.is_dirty();
        let named = squeeze.keeps(Squeeze::ProfileName);
        let name: SharedString = current.unwrap_or("No profile").to_owned().into();
        let hint = match (current, dirty) {
            (Some(name), true) => format!("Profile: {name} (unsaved changes)"),
            (Some(name), false) => format!("Profile: {name}"),
            (None, true) => "Unsaved changes, not saved as a profile yet".to_owned(),
            (None, false) => "No profile loaded".to_owned(),
        };
        let hover = t.accent_ramp.s700;
        // Always there, so that the bar does not shift with the first edit. The hint is
        // on the dot alone: on the whole box it would lie over the open list.
        let dot = div()
            .id("unsaved")
            .flex()
            .flex_none()
            .items_center()
            .h_full()
            .child(
                div()
                    .size(t.size.dot)
                    .rounded(t.size.dot)
                    .bg(if dirty { t.warn } else { t.neutral.s700 })
                    .when(dirty, |dot| dot.debug_selector(|| "unsaved".into())),
            );
        let dot = kit::with_tooltip(dot, dirty.then(|| "Unsaved changes".into()), cx);
        let label = if named {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(name)
                .into_any_element()
        } else {
            let glyph = div()
                .id("profile-icon")
                .flex()
                .items_center()
                .h_full()
                .child(icon(Icon::BookmarkSimple).size(t.size.icon_md));
            kit::with_tooltip(glyph, Some(hint.clone().into()), cx).into_any_element()
        };
        let trigger = div()
            .id(id)
            .track_focus(&focus)
            .debug_selector(|| "profile".into())
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(t.space.s8)
            .h(t.height.input)
            .px(t.space.s11)
            .rounded(t.radius.control)
            .border(t.size.border)
            .border_color(t.border)
            .hover(|s| s.border_color(hover))
            .cursor_pointer()
            .text_spec(t.role(TextRole::Control))
            .text_color(if current.is_some() {
                t.neutral.s200
            } else {
                t.text_muted
            })
            .when(!model.connection().is_connected(), |trigger| {
                trigger.opacity(t.disabled_opacity)
            })
            .role(Role::Button)
            .aria_label(SharedString::from(hint.clone()))
            .child(dot)
            .child(label)
            .child(
                icon(Icon::CaretDown)
                    .size(t.size.icon_xs)
                    .color(t.neutral.s500),
            )
            .children(kit::focus_ring(&focus, t.radius.control, window, cx));
        let profiles = model.profiles().iter().map(|profile| {
            let glyph = if Some(profile.as_str()) == current {
                Icon::BookmarkSimpleFill
            } else {
                Icon::BookmarkSimple
            };
            let (app, name) = (self.app.clone(), profile.clone());
            needs_daemon(MenuItem::new(profile.clone()), model.connection())
                .icon(glyph)
                .on_click(move |window, cx| {
                    let action = app.update(cx, |session| session.model.load_profile(&name));
                    confirm::resolve(&app, action, window, cx);
                })
        });
        let menu = profiles
            .fold(Menu::new("profile-menu", trigger), Menu::item)
            .footer(
                needs_daemon(MenuItem::new("Save current…"), model.connection())
                    .icon(Icon::FloppyDisk)
                    .on_click({
                        let app = self.app.clone();
                        move |window, cx| save::ask_for_name(&app, window, cx)
                    }),
            )
            .align(Align::End);
        sized(
            chrome::no_drag(menu.flex_1().min_w_0()),
            named.then_some(PROFILE_W),
            t,
        )
    }

    pub(super) fn top_bar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mode = self.app.read(cx).mode();
        let chrome_w = chrome_width(window, cx);
        let width = f32::from(window.viewport_size().width);
        let scale = cx.theme().scale;
        let squeeze = Squeeze::for_width(width / scale, chrome_w / scale);
        let power = self.power(squeeze, window, cx);
        let profile = self.profile(squeeze, window, cx);
        // A copy: the parts below need the context for their listeners.
        let t = cx.theme().clone();
        let divider = || {
            squeeze
                .keeps(Squeeze::Dividers)
                .then(|| Divider::vertical().length(t.size.divider))
        };
        let history = squeeze.keeps(Squeeze::History).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(t.space.s14)
                .children(divider())
                .child(self.history(cx))
        });
        let lead = if cfg!(target_os = "macos") {
            t.space.card_x + px(TRAFFIC_LIGHTS_W)
        } else {
            t.space.card_x
        };
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(if squeeze.keeps(Squeeze::Dividers) {
                t.space.s14
            } else {
                t.space.s8
            })
            .h(t.height.top_bar)
            .pl(lead)
            .pr(t.space.card_x)
            .border_b(t.size.border)
            .border_color(t.border)
            .overflow_hidden();
        chrome::drag_region("top-bar", bar, window, cx)
            .children(
                squeeze
                    .keeps(Squeeze::Glyph)
                    .then(|| Self::brand(squeeze, cx)),
            )
            .child(chrome::no_drag(power).flex_none())
            .children(divider())
            .child(chrome::no_drag(self.preamp(squeeze, cx)).flex_none())
            .children(divider())
            .child(self.device(squeeze, cx))
            .child(div().flex_1())
            .child(Self::mode(mode, cx))
            .children(history)
            .child(profile)
            .child(chrome::WindowButtons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::demo;

    #[test]
    fn a_pinned_output_that_is_gone_keeps_its_name_beside_the_one_that_plays() {
        let mut state = demo::state();
        assert_eq!(unplugged(&state), None);
        state.preferred_output = Some("bluez.hd660s".into());
        assert_eq!(unplugged(&state), None);
        state.available_sinks.retain(|sink| sink != "bluez.hd660s");
        // The daemon plays on the output it fell back to.
        let playing = state.sink_label(state.active_output.as_deref().unwrap());
        assert_eq!(
            unplugged(&state),
            Some(Unplugged {
                text: format!("{playing} · Sennheiser HD 660S missing"),
                icon: Icon::SpeakerHigh,
            })
        );
        // Only without any output nothing plays.
        for nowhere in [None, Some("bluez.hd660s".to_owned())] {
            state.active_output = nowhere;
            assert_eq!(
                unplugged(&state),
                Some(Unplugged {
                    text: "Sennheiser HD 660S · not connected".to_owned(),
                    icon: Icon::SpeakerSlashFill,
                })
            );
        }
    }

    #[test]
    fn a_narrower_window_never_gets_a_fuller_bar() {
        for chrome in [0.0, 88.0] {
            let mut last = Squeeze::Nothing;
            for width in (300..=1500).rev().step_by(10) {
                let width = f32::from(u16::try_from(width).expect("small"));
                let squeeze = Squeeze::for_width(width, chrome);
                assert!(squeeze >= last, "{squeeze:?} after {last:?} at {width}");
                last = squeeze;
            }
        }
    }

    #[test]
    fn the_bar_fits_the_smallest_window_and_is_whole_in_the_default_one() {
        // Our own three buttons take 88 px. With them the smallest window has no room for
        // the device name; without them it has.
        let smallest = Squeeze::for_width(720.0, 88.0);
        assert!(smallest.needs(88.0) <= 720.0);
        assert_eq!(smallest, Squeeze::DeviceName);
        assert!(Squeeze::for_width(720.0, 0.0).keeps(Squeeze::DeviceName));
        assert!(Squeeze::for_width(900.0, 88.0).keeps(Squeeze::DeviceName));
        assert_eq!(Squeeze::for_width(1240.0, 88.0), Squeeze::Nothing);
        // Tiled next to another window, undo and redo go last.
        assert_eq!(Squeeze::for_width(400.0, 0.0), Squeeze::History);
    }
}
