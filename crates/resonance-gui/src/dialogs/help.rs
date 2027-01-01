//! The help dialog: every shortcut and graph gesture.

use gpui::{
    App, AppContext, Context, FocusHandle, Global, IntoElement, KeyBinding, KeyDownEvent, Render,
    ScrollHandle, SharedString, Window, actions, div, point, prelude::*,
};

use crate::app::AppHandle;
use crate::kit::{Dialog, DialogAction, ScrollArea, SectionHead, dialog};
use crate::model::prefs::UiMode;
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
    (&["Mod+Z"], "Undo"),
    (&["Mod+Y", "Mod+Shift+Z"], "Redo"),
    (&["Mod+S"], "Save the profile"),
    (&["Mod+1…5"], "Equalize, Effects, Mixer, Presets, Setup"),
    (&["Mod+Plus"], "Larger interface"),
    (&["Mod+Minus"], "Smaller interface"),
    (&["Mod+0"], "Interface back to 100 %"),
    (&["F1", "?"], "Show or hide this help"),
    (&["Esc"], "Close the dialog or menu"),
    (&["Tab", "Shift+Tab"], "Next or previous control"),
    (&["Enter", "Space"], "Press the focused control"),
];

const PRESETS: &[Row] = &[
    (&["Click"], "On a profile: load it"),
    (&["Double-click"], "On a profile: rename it"),
    (&["Hold Space"], "Hear the other side of A | B"),
];

const TEST: &[Row] = &[
    (&["A", "B"], "Listen to that tuning"),
    (&["Left", "Right"], "Move between the two answers"),
    (&["Enter"], "Choose the focused answer"),
    (&["S"], "They sound the same"),
];

const VALUES: &[Row] = &[
    (&["Drag"], "Change a slider or number"),
    (
        &["Scroll wheel"],
        "Scroll the page. Over a slider or number it changes the value by one step instead, once \
         you have clicked or tabbed to it or when the page has nothing to scroll",
    ),
    (&["Arrows"], "One step"),
    // Two rows: both chords on one line leave no room for the words.
    (&["Shift+Scroll wheel"], "Fine step, if any"),
    (&["Shift+Arrows"], "Fine step with the keys"),
    (&["PageUp", "PageDown"], "Ten steps"),
    (&["Home", "End"], "Lowest or highest value"),
    (&["Double-click"], "Reset a slider; type into a number"),
    (&["Enter"], "Type into the focused number"),
    (&["Enter", "Tab"], "Keep what was typed"),
    (&["Esc"], "Drop what was typed"),
];

// A cap holds a key or a mouse gesture; what it is used on stands in the text.
const NODES: &[Row] = &[
    (&["Click"], "On a node: select the band"),
    (&["Drag"], "On a node: move the band (frequency and gain)"),
    (&["Right-drag"], "On a node: change Q (up is narrower)"),
    (
        &["Double-click"],
        "On empty graph: add a peaking band there",
    ),
    (
        &["Double-right-click"],
        "On a node: lock its frequency; again to release",
    ),
    (
        &["Shift+Double-right-click"],
        "On a node: lock its gain; again to release",
    ),
    (&["Delete", "Backspace"], "Remove the selected band"),
];

const VIEW: &[Row] = &[
    (&["Scroll wheel"], "Zoom frequencies around the pointer"),
    (&["Shift+Drag"], "Zoom to the dragged range"),
    (
        &["Click"],
        "On the round arrow next to the zoomed range: back to the full 20 Hz–20 kHz view",
    ),
    (&["Click"], "On a legend entry: show or hide that curve"),
];

const TOUR: &[Row] = &[
    (&["Right", "Enter"], "Next step"),
    (&["Left"], "Step before"),
    (&["Esc"], "End the tour"),
];

const TABLE: &[Row] = &[
    (&["Arrows"], "Previous or next band"),
    (&["Home", "End"], "First or last band"),
    (&["Enter", "F2"], "Type its frequency"),
];

const REFERENCE: &[(&str, &str)] = &[
    (
        "Reference",
        "Overlay a target and a headphone measurement on the graph",
    ),
    (
        "Target",
        "Pick a target to EQ toward (Diffuse Field, Harman, PEQdB or one you added)",
    ),
    (
        "Load measurement",
        "From squig.link or a file; afterwards also save it or the EQ'd result as a target, or \
         clear it",
    ),
    ("Raw", "Also draw the raw (un-EQ'd) measurement"),
    (
        "Normalize",
        "Flatten the target to 0 dB and show the EQ'd result as deviation",
    ),
    (
        "Auto-EQ",
        "Fit EQ bands (peqdb AutoEQ) so the measurement matches the target",
    ),
    (
        "Bounds",
        "Shade the listener-preference tolerance band around the target (tight mids, wider bass \
         and treble); keep the result inside it",
    ),
    (
        "Customize",
        "Tilt, bass, ear gain and treble on top of any target; Save stores it",
    ),
    (
        "Manage targets",
        "Add curves or measurements from squig.link, or remove them",
    ),
    ("L+R, L, R", "Which measurement channel is shown"),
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
    // The tour is of the graph, which Simple mode does not have: there it says where it leads.
    let tour = match app.read(cx).mode() {
        UiMode::Simple => "Tour of Advanced mode",
        UiMode::Advanced => "Take the tour",
    };
    let dialog = Dialog::new("Controls & shortcuts")
        .width(cx.theme().size.help_w)
        .content(content)
        .action(DialogAction::new(tour).on_click(take_tour))
        .action(DialogAction::cancel("Close"));
    dialog::open(dialog, window, cx);
    window.focus(&focus, cx);
}

pub(crate) struct Help {
    app: AppHandle,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl Help {
    pub(crate) fn new(app: AppHandle, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            app,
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
        .debug_selector(move || format!("help {title}"))
        .flex()
        .flex_col()
        .gap(cx.theme().space.s2)
        .child(SectionHead::new(title))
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
        // A group shows where its thing exists: the graph and its tools are Advanced, the
        // listening test is Simple.
        let (left, right) = match self.app.read(cx).mode() {
            UiMode::Simple => (
                column().child(keys("Keyboard", KEYBOARD, cx)).child(keys(
                    "Presets page",
                    PRESETS,
                    cx,
                )),
                column()
                    .child(keys("Sliders and numbers", VALUES, cx))
                    .child(keys("Listening test", TEST, cx)),
            ),
            UiMode::Advanced => (
                column()
                    .child(keys("Keyboard", KEYBOARD, cx))
                    .child(keys("Sliders and numbers", VALUES, cx))
                    .child(keys("Presets page", PRESETS, cx)),
                column()
                    .child(keys("Graph: bands", NODES, cx))
                    .child(keys("Graph: view", VIEW, cx))
                    .child(keys("Band table", TABLE, cx))
                    .child(keys("Tour of the graph", TOUR, cx))
                    .child(reference),
            ),
        };
        let columns = div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(t.space.page)
            .pr(t.space.s12)
            .child(left)
            .child(right);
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

    #[test]
    fn a_cap_holds_a_key_or_a_gesture_and_a_row_reads_as_a_sentence() {
        for (choices, what) in [KEYBOARD, PRESETS, TEST, VALUES, NODES, VIEW, TABLE, TOUR]
            .into_iter()
            .flatten()
        {
            assert!(what.starts_with(char::is_uppercase), "{what}");
            for cap in choices.iter().flat_map(|chord| chord.split('+')) {
                assert!(!cap.starts_with(char::is_lowercase), "{cap}");
                // What a click or a drag is used on stands in the text beside the cap.
                let gesture = ["click", "drag"]
                    .iter()
                    .any(|word| cap.to_lowercase().contains(word));
                assert!(!gesture || !cap.contains(' '), "{cap}");
            }
        }
    }

    #[gpui::test]
    fn each_mode_lists_only_what_it_has(cx: &mut TestAppContext) {
        let (app, _page, cx) = testing::open(cx, Session::sample(), |_, _, _| Page);
        for (mode, there, gone) in [
            (UiMode::Simple, "help Listening test", "help Graph: bands"),
            (UiMode::Advanced, "help Graph: bands", "help Listening test"),
        ] {
            cx.update(|_, cx| app.update(cx, |session| session.set_mode(mode)));
            cx.update(|window, cx| open(&app, |_, _| {}, window, cx));
            cx.run_until_parked();
            assert!(shown(cx, "help Keyboard") && shown(cx, there), "{mode:?}");
            assert!(!shown(cx, gone), "{mode:?} lists {gone}");
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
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
