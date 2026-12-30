//! The top bar, which is the title bar too: brand, power, preamp, output device, mode,
//! undo and redo, the profile switcher and the window buttons.

use gpui::{
    App, Context, Decorations, ElementId, IntoElement, Pixels, Point, Role, SharedString, Window,
    div, point, prelude::*, px,
};

use super::{MODIFIER, Shell, save};
use crate::dialogs::confirm;
use crate::icons::{Icon, icon};
use crate::kit::{
    self, Align, Divider, Fill, IconButton, Menu, MenuItem, NumberField, Segmented, Select,
    SelectItem, Slider, SliderStyle, ValueRange, chrome,
};
use crate::model::actions::{PREAMP_DB, Switch};
use crate::model::prefs::UiMode;
use crate::theme::{ActiveTheme, TextRole, TextStyleExt, Tint};

const POWER_H: Pixels = px(32.0);
const PREAMP_SLIDER_W: Pixels = px(120.0);
const PREAMP_STEP_DB: f64 = 0.1;
/// The device and profile boxes hug their text between these widths: icon and caret
/// alone at the least.
const DEVICE_W: (Pixels, Pixels) = (px(64.0), px(228.0));
const PROFILE_W: (Pixels, Pixels) = (px(52.0), px(200.0));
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
/// device and profile names shorten before any of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Squeeze {
    Nothing,
    /// The word "Preamp".
    PreampLabel,
    /// And "Resonance" next to the glyph.
    Wordmark,
    /// And the dividers, with smaller gaps.
    Dividers,
    /// And the preamp slider: its number field stays.
    PreampSlider,
    /// And undo and redo, which keep their shortcuts.
    History,
}

impl Squeeze {
    const ALL: [Self; 6] = [
        Self::Nothing,
        Self::PreampLabel,
        Self::Wordmark,
        Self::Dividers,
        Self::PreampSlider,
        Self::History,
    ];

    /// Whether the bar still has `part`.
    fn keeps(self, part: Self) -> bool {
        self < part
    }

    /// The width the bar needs, with the device and profile boxes at their smallest.
    /// `chrome` is what the window buttons take. The text widths are those of the
    /// bundled font, rounded up.
    fn needs(self, mode: UiMode, chrome: f32) -> f32 {
        const PAD: f32 = 16.0;
        const GLYPH: f32 = 19.0;
        const WORDMARK: f32 = 9.0 + 76.0;
        const POWER: f32 = 76.0;
        const PREAMP_LABEL: f32 = 46.0 + 8.0;
        const PREAMP_SLIDER: f32 = 120.0 + 8.0;
        const PREAMP_FIELD: f32 = 76.0;
        const MODE: f32 = 164.0;
        const HISTORY: f32 = 28.0 + 6.0 + 28.0;
        const DIVIDER: f32 = 1.0;

        let width = |part: Self, width: f32| if self.keeps(part) { width } else { 0.0 };
        let history = mode == UiMode::Advanced && self.keeps(Self::History);
        let gap = if self.keeps(Self::Dividers) {
            14.0
        } else {
            8.0
        };
        // Brand, power, preamp, device, spacer, mode and profile are always there.
        let mut parts = 7.0;
        let mut total = 2.0 * PAD
            + GLYPH
            + width(Self::Wordmark, WORDMARK)
            + POWER
            + width(Self::PreampLabel, PREAMP_LABEL)
            + width(Self::PreampSlider, PREAMP_SLIDER)
            + PREAMP_FIELD
            + f32::from(DEVICE_W.0)
            + MODE
            + f32::from(PROFILE_W.0);
        if history {
            parts += 1.0;
            total += HISTORY;
        }
        if chrome > 0.0 {
            parts += 1.0;
            total += chrome;
        }
        if self.keeps(Self::Dividers) {
            let dividers = if history { 3.0 } else { 2.0 };
            parts += dividers;
            total += dividers * DIVIDER;
        }
        total + (parts - 1.0) * gap
    }

    /// The least squeezed bar that fits into `width`; both widths as at 100 % zoom.
    fn for_width(width: f32, mode: UiMode, chrome: f32) -> Self {
        Self::ALL
            .into_iter()
            .find(|squeeze| squeeze.needs(mode, chrome) <= width)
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

    fn power(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = ElementId::from("power");
        let focus = kit::focus_handle(&id, window, cx);
        let t = cx.theme();
        let state = self.app.model(cx).state();
        let on = state.is_some_and(|state| state.enabled);
        let (label, color, hint) = if on {
            ("ON", t.boost, "Sound processing is on")
        } else {
            ("OFF", t.cut, "Sound processing is off")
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
            .child(div().min_w(t.size.icon_button).child(label));
        if state.is_none() {
            return button.opacity(t.disabled_opacity);
        }
        let button = button
            .track_focus(&focus)
            .cursor_pointer()
            .hover(|s| s.bg(Tint::Pressed.of(color)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.app
                    .update(cx, |session| session.model.set_power(Switch::from(!on)));
                this.release_focus(window, cx);
            }))
            .children(kit::focus_ring(&focus, t.radius.control, window, cx));
        kit::with_tooltip(button, Some(hint.into()), cx)
    }

    fn preamp(&self, squeeze: Squeeze, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme();
        let state = self.app.model(cx).state();
        let db = state.map_or(0.0, |state| state.preamp_db);
        let range = ValueRange::new(*PREAMP_DB.start(), *PREAMP_DB.end(), PREAMP_STEP_DB);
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
            cx.listener(|this, _: &f64, window, cx| {
                this.app.update(cx, |session| session.model.end_gesture());
                this.release_focus(window, cx);
            })
        };
        let slider = squeeze.keeps(Squeeze::PreampSlider).then(|| {
            Slider::new("preamp", db, range)
                .kind(SliderStyle::Glow)
                .fill(Fill::FromZero)
                .default_value(0.0)
                .label("Preamp")
                .when(state.is_none(), Slider::disabled)
                .on_begin(begin())
                .on_change(change())
                .on_end(end())
                .w(t.scaled(PREAMP_SLIDER_W))
        });
        let field = NumberField::new("preamp-value", db, range)
            .unit("dB")
            .label("Preamp")
            .when(state.is_none(), NumberField::disabled)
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
    /// that is; the others pin one device.
    fn device(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        const AUTOMATIC: &str = "Automatic (follow system)";
        let t = cx.theme();
        let state = self.app.model(cx).state();
        let sinks = state.map_or(&[][..], |state| &state.available_sinks);
        let pinned = state.and_then(|state| state.preferred_output.as_ref());
        let selected = match pinned {
            Some(node) => sinks.iter().position(|sink| sink == node).map(|at| at + 1),
            None => state.map(|_| 0),
        };
        let following = match state.and_then(|state| state.active_output.as_ref()) {
            Some(node) if pinned.is_none() => {
                state.map(|state| SelectItem::new(state.sink_label(node)).meta(AUTOMATIC))
            }
            Some(_) | None => None,
        };
        let nodes: Vec<String> = sinks.to_vec();
        let select = Select::new("output", selected)
            .label("Output device")
            .placeholder("No output device")
            .leading_icon(Icon::SpeakerHigh)
            .item(following.unwrap_or_else(|| SelectItem::new(AUTOMATIC)))
            .items(
                sinks
                    .iter()
                    .filter_map(|node| state.map(|state| state.sink_label(node))),
            )
            .when(state.is_none(), Select::disabled)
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
        chrome::no_drag(select.flex_1().min_w_0())
            .debug_selector(|| "output".into())
            .min_w(t.scaled(DEVICE_W.0))
            .max_w(t.scaled(DEVICE_W.1))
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
    fn profile(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = ElementId::from("profile");
        let focus = kit::focus_handle(&id, window, cx);
        let t = cx.theme();
        let model = self.app.model(cx);
        let current = model.current_profile();
        let dirty = model.is_dirty();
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
            .role(Role::Button)
            .aria_label(SharedString::from(hint))
            .child(dot)
            .child(div().flex_1().min_w_0().truncate().child(name))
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
            MenuItem::new(profile.clone())
                .icon(glyph)
                .on_click(move |window, cx| {
                    let action = app.update(cx, |session| session.model.load_profile(&name));
                    confirm::resolve(&app, action, window, cx);
                })
        });
        let menu = profiles
            .fold(Menu::new("profile-menu", trigger), Menu::item)
            .when(!model.profiles().is_empty(), Menu::separator)
            .item(
                MenuItem::new("Save current…")
                    .icon(Icon::FloppyDisk)
                    .on_click({
                        let app = self.app.clone();
                        move |window, cx| save::ask_for_name(&app, window, cx)
                    }),
            )
            .align(Align::End);
        chrome::no_drag(menu.flex_1().min_w_0())
            .min_w(t.scaled(PROFILE_W.0))
            .max_w(t.scaled(PROFILE_W.1))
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
        let squeeze = Squeeze::for_width(width / scale, mode, chrome_w / scale);
        let power = self.power(window, cx);
        let profile = self.profile(window, cx);
        // A copy: the parts below need the context for their listeners.
        let t = cx.theme().clone();
        let divider = || {
            squeeze
                .keeps(Squeeze::Dividers)
                .then(|| Divider::vertical().length(t.size.divider))
        };
        let history = (mode == UiMode::Advanced && squeeze.keeps(Squeeze::History)).then(|| {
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
            .child(Self::brand(squeeze, cx))
            .child(chrome::no_drag(power).flex_none())
            .children(divider())
            .child(chrome::no_drag(self.preamp(squeeze, cx)).flex_none())
            .children(divider())
            .child(self.device(cx))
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

    #[test]
    fn a_narrower_window_never_gets_a_fuller_bar() {
        for mode in [UiMode::Simple, UiMode::Advanced] {
            for chrome in [0.0, 88.0] {
                let mut last = Squeeze::Nothing;
                for width in (300..=1500).rev().step_by(10) {
                    let width = f32::from(u16::try_from(width).expect("small"));
                    let squeeze = Squeeze::for_width(width, mode, chrome);
                    assert!(squeeze >= last, "{squeeze:?} after {last:?} at {width}");
                    last = squeeze;
                }
            }
        }
    }

    #[test]
    fn the_bar_fits_the_smallest_window_and_is_whole_in_the_default_one() {
        // Our own three buttons take 88 px.
        let smallest = Squeeze::for_width(720.0, UiMode::Advanced, 88.0);
        assert!(smallest.needs(UiMode::Advanced, 88.0) <= 720.0);
        assert!(smallest.keeps(Squeeze::History));
        assert_eq!(
            Squeeze::for_width(1240.0, UiMode::Advanced, 88.0),
            Squeeze::Nothing
        );
        // Tiled next to another window, undo and redo go last.
        assert_eq!(
            Squeeze::for_width(400.0, UiMode::Advanced, 0.0),
            Squeeze::History
        );
    }
}
