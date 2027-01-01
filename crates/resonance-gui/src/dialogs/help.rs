//! The help dialog: every shortcut and graph gesture.

use gpui::{
    App, AppContext, Context, FocusHandle, Global, IntoElement, KeyBinding, KeyDownEvent, Render,
    ScrollHandle, SharedString, Window, actions, div, point, prelude::*,
};

use crate::app::AppHandle;
use crate::kit::{Dialog, DialogAction, Kicker, ScrollArea, dialog};
use crate::theme::{ActiveTheme, TextRole, TextStyleExt};

actions!(help, [CloseHelp]);

/// Set once the help keys are bound.
struct Bound;

impl Global for Bound {}

const CTRL: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

/// The keys or gestures that do one thing (`a+b` is held together), and what they do.
type Row = (&'static [&'static str], &'static str);

const KEYBOARD: &[Row] = &[
    (&["Mod+Z"], "undo"),
    (&["Mod+Y", "Mod+Shift+Z"], "redo"),
    (&["Mod+S"], "save the profile"),
    (&["Mod+1…5"], "Equalize, Effects, Mixer, Presets, Setup"),
    (&["Mod+Plus"], "larger interface"),
    (&["Mod+Minus"], "smaller interface"),
    (&["Mod+0"], "interface back to 100 %"),
    (&["F1", "?"], "show or hide this help"),
    (&["Esc"], "close the dialog or menu"),
    (&["Tab", "Shift+Tab"], "next or previous control"),
    (&["Enter", "Space"], "press the focused control"),
];

const PRESETS: &[Row] = &[
    (&["Click a profile"], "load it"),
    (&["Double-click a profile"], "rename it"),
    (&["Hold Space"], "hear the other side of A | B"),
];

const TEST: &[Row] = &[
    (&["A", "B"], "listen to that tuning"),
    (&["Left", "Right"], "move between the two answers"),
    (&["Enter"], "choose the focused answer"),
    (&["S"], "they sound the same"),
];

const VALUES: &[Row] = &[
    (&["Drag"], "change a slider or number"),
    (
        &["Scroll wheel"],
        "scroll the page; over a slider or number, change it by one step instead when you have \
         clicked or tabbed to it, or when the page has nothing to scroll",
    ),
    (&["Arrows"], "one step"),
    (&["Shift+Scroll wheel", "Shift+Arrows"], "fine step, if any"),
    (&["PageUp", "PageDown"], "ten steps"),
    (&["Home", "End"], "lowest or highest value"),
    (&["Double-click"], "reset a slider; type into a number"),
    (&["Enter"], "type into the focused number"),
    (&["Enter", "Tab"], "keep what was typed"),
    (&["Esc"], "drop what was typed"),
];

const NODES: &[Row] = &[
    (&["Click node"], "select the band"),
    (&["Left-drag node"], "move band (frequency + gain)"),
    (&["Right-drag node"], "adjust Q (drag up = narrower)"),
    (&["Double-click empty graph"], "add a peaking band there"),
    (
        &["Double-right-click node"],
        "lock frequency; again to release",
    ),
    (
        &["Shift+double-right-click node"],
        "lock gain; again to release",
    ),
    (&["Delete", "Backspace"], "remove the selected band"),
];

const VIEW: &[Row] = &[
    (&["Scroll wheel"], "zoom frequencies around the pointer"),
    (&["Shift+left-drag"], "zoom to the dragged range"),
    (
        &["Click the round arrow"],
        "back to the full 20 Hz–20 kHz view; it is next to the zoomed range",
    ),
    (&["Click legend entry"], "show or hide that curve"),
];

const TOUR: &[Row] = &[
    (&["Right", "Enter"], "next step"),
    (&["Left"], "step before"),
    (&["Esc"], "end the tour"),
];

const TABLE: &[Row] = &[
    (&["Arrows"], "previous or next band"),
    (&["Home", "End"], "first or last band"),
    (&["Enter", "F2"], "type its frequency"),
];

const REFERENCE: &[(&str, &str)] = &[
    (
        "Reference",
        "overlay a target and a headphone measurement on the graph",
    ),
    (
        "Target",
        "pick a target to EQ toward (Diffuse Field / Harman / PEQdB or one you added)",
    ),
    (
        "Load measurement",
        "from squig.link or a file; afterwards also save it or the EQ'd result as a target, \
         or clear it",
    ),
    ("Raw", "also draw the raw (un-EQ'd) measurement"),
    (
        "Normalize",
        "flatten the target to 0 dB and show the EQ'd result as deviation",
    ),
    (
        "Auto-EQ",
        "fit EQ bands (peqdb AutoEQ) so the measurement matches the target",
    ),
    (
        "Bounds",
        "shade the listener-preference tolerance band around the target (tight mids, wider \
         bass/treble); keep the result inside it",
    ),
    (
        "Customize",
        "tilt + bass + ear-gain + treble on top of any target; Save stores it",
    ),
    (
        "Manage targets",
        "add curves or measurements from squig.link, or remove them",
    ),
    ("L+R, L, R", "which measurement channel is shown"),
];

/// Open the help dialog. `take_tour` runs once it is closed again.
pub(crate) fn open(
    app: &AppHandle,
    take_tour: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if !cx.has_global::<Bound>() {
        cx.set_global(Bound);
        // Deeper than the app's own F1 and ?, so here they close instead of opening again.
        cx.bind_keys([
            KeyBinding::new("f1", CloseHelp, Some("Help")),
            KeyBinding::new("?", CloseHelp, Some("Help")),
        ]);
    }
    let content = cx.new(|cx| Help::new(app.clone(), window, cx));
    let focus = content.read(cx).focus.clone();
    let dialog = Dialog::new("Controls & shortcuts")
        .width(cx.theme().size.help_w)
        .content(content)
        .action(DialogAction::new("Take the tour").on_click(take_tour))
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
    window.focus(&focus, cx);
}

pub(crate) struct Help {
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl Help {
    pub(crate) fn new(_app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let line = window.line_height() * 2.0;
        let page = self.scroll.bounds().size.height * 0.9;
        let down = match event.keystroke.key.as_str() {
            "down" => line,
            "up" => -line,
            "pagedown" => page,
            "pageup" => -page,
            _ => return,
        };
        cx.stop_propagation();
        let at = self.scroll.offset();
        let lowest = -self.scroll.max_offset().y;
        let y = (at.y - down).max(lowest).min(gpui::px(0.0));
        self.scroll.set_offset(point(at.x, y));
        cx.notify();
    }
}

/// One key cap or gesture.
fn cap(text: SharedString, cx: &App) -> gpui::Div {
    let t = cx.theme();
    div()
        .flex_none()
        .px(t.space.s6)
        .py(t.space.s2)
        .rounded(t.radius.control)
        .border(t.size.border)
        .border_color(t.border_strong)
        .bg(t.surface)
        .text_spec(t.role(TextRole::MonoSmall))
        .whitespace_nowrap()
        .child(text)
}

fn keys(title: &'static str, rows: &[Row], cx: &App) -> gpui::Div {
    let t = cx.theme();
    group(title, cx).children(rows.iter().map(|(choices, what)| {
        let mut caps = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .items_center()
            .gap(t.space.s4);
        for (n, chord) in choices.iter().enumerate() {
            if n > 0 {
                caps = caps.child(div().text_spec(t.role(TextRole::Caption)).child("or"));
            }
            for key in chord.split('+').filter(|key| !key.is_empty()) {
                caps = caps.child(cap(key.replace("Mod", CTRL).into(), cx));
            }
        }
        line(cx)
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_spec(t.role(TextRole::Help))
                    .child(*what),
            )
            .child(caps)
    }))
}

fn group(title: &'static str, cx: &App) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(cx.theme().space.s2)
        .child(div().pb(cx.theme().space.s6).child(Kicker::new(title)))
}

fn line(cx: &App) -> gpui::Div {
    let t = cx.theme();
    div()
        .flex()
        .items_center()
        .gap(t.space.s12)
        .py(t.space.s4)
        .border_b(t.size.border)
        .border_color(t.divider)
}

impl Render for Help {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        let column = || {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(t.size.tooltip_max_w)
                .gap(t.space.s16)
        };
        let reference =
            group("Reference curves", cx).children(REFERENCE.iter().map(|(name, what)| {
                div()
                    .flex()
                    .flex_col()
                    .py(t.space.s4)
                    .border_b(t.size.border)
                    .border_color(t.divider)
                    .child(div().text_spec(t.role(TextRole::RowTitle)).child(*name))
                    .child(div().text_spec(t.role(TextRole::Help)).child(*what))
            }));
        let columns = div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(t.space.page)
            .pr(t.space.s12)
            .child(
                column()
                    .child(keys("Keyboard", KEYBOARD, cx))
                    .child(keys("Sliders and numbers", VALUES, cx))
                    .child(keys("Presets page", PRESETS, cx))
                    .child(keys("Listening test", TEST, cx)),
            )
            .child(
                column()
                    .child(keys("EQ graph — bands", NODES, cx))
                    .child(keys("EQ graph — view", VIEW, cx))
                    .child(keys("Band table", TABLE, cx))
                    .child(keys("Tour of the graph", TOUR, cx))
                    .child(reference),
            );
        div()
            .track_focus(&self.focus)
            .key_context("Help")
            .on_action(|_: &CloseHelp, window, cx| dialog::close(window, cx))
            .on_key_down(cx.listener(Self::key_down))
            .debug_selector(|| "dialog-help".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                ScrollArea::new("help-scroll")
                    .track(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .child(columns),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::session::Session;
    use crate::testing::{self, shown};
    use gpui::TestAppContext;

    struct Page;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui::Empty
        }
    }

    #[test]
    fn every_bound_key_has_a_row() {
        let listed: Vec<&str> = [KEYBOARD, PRESETS, TEST, VALUES, NODES, VIEW, TABLE, TOUR]
            .into_iter()
            .flatten()
            .flat_map(|(choices, _)| choices.iter().copied())
            .collect();
        for key in [
            "Mod+Z",
            "Mod+Y",
            "Mod+Shift+Z",
            "Mod+S",
            "Mod+1…5",
            "Mod+Plus",
            "Mod+Minus",
            "Mod+0",
            "F1",
            "?",
            "Esc",
            "Tab",
            "Shift+Tab",
            "Enter",
            "Space",
            "Hold Space",
            "A",
            "B",
            "S",
            "Left",
            "Right",
            "Arrows",
            "PageUp",
            "PageDown",
            "Home",
            "End",
            "Delete",
            "Backspace",
            "F2",
        ] {
            assert!(listed.contains(&key), "{key} is not in the help");
        }
    }

    #[gpui::test]
    fn escape_and_the_help_keys_close_it(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), |_, _, _| Page);
        for key in ["escape", "f1", "?"] {
            cx.update(|window, cx| open(&app, |_, _| {}, window, cx));
            cx.run_until_parked();
            assert!(shown(cx, "dialog-help"), "not open before {key}");
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            assert!(!shown(cx, "dialog-help"), "{key} did not close it");
        }
    }
}
