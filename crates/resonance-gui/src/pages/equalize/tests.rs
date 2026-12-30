//! The keys of the Equalize page, in a headless window.

use gpui::{KeyBindingContextPredicate, KeyContext, Modifiers, TestAppContext, VisualTestContext};

use super::*;
use crate::model::session::Session;
use crate::testing::{self, bounds, click, press};

fn page(cx: &mut TestAppContext, mode: UiMode) -> (AppHandle, &mut VisualTestContext) {
    let mut session = Session::sample();
    session.set_mode(mode);
    let (app, page, cx) = testing::open(cx, session, Equalize::new);
    // As the frame does when the page comes on screen.
    cx.update(|window, cx| window.focus(&page.focus_handle(cx), cx));
    (app, cx)
}

fn band_count(app: &AppHandle, cx: &VisualTestContext) -> usize {
    cx.read(|cx| app.model(cx).state().map_or(0, |state| state.bands.len()))
}

#[gpui::test]
fn delete_and_backspace_remove_the_selected_band(cx: &mut TestAppContext) {
    let (app, cx) = page(cx, UiMode::Advanced);
    let count = band_count(&app, cx);
    press(cx, "delete");
    assert_eq!(band_count(&app, cx), count - 1);
    press(cx, "backspace");
    assert_eq!(band_count(&app, cx), count - 2);
    assert!(cx.read(|cx| app.model(cx).can_undo()));
}

#[gpui::test]
fn a_click_on_the_graph_brings_the_keys_to_the_band_under_it(cx: &mut TestAppContext) {
    let (app, cx) = page(cx, UiMode::Advanced);
    let (count, frequency) = cx.read(|cx| {
        let state = app.model(cx).state().expect("state");
        (state.bands.len(), state.bands[3].freq)
    });
    // The keyboard is somewhere else: on the pill that opens the tour, then nowhere.
    cx.update(gpui::Window::blur);

    // A press on empty space of the graph is enough to have its keys again.
    let graph = bounds(cx, "equalize-graph");
    cx.simulate_click(graph.center(), Modifiers::none());
    cx.update(|_, cx| app.update(cx, |session| session.model.select_band(3)));
    press(cx, "delete");
    let left: Vec<f64> = cx.read(|cx| {
        let state = app.model(cx).state().expect("state");
        state.bands.iter().map(|band| band.freq).collect()
    });
    assert_eq!(left.len(), count - 1);
    assert!(!left.contains(&frequency));
}

#[gpui::test]
fn the_tour_and_simple_mode_keep_the_bands(cx: &mut TestAppContext) {
    let (app, cx) = page(cx, UiMode::Advanced);
    let count = band_count(&app, cx);
    click(cx, "graph-tour");
    press(cx, "delete");
    assert_eq!(band_count(&app, cx), count);
    cx.simulate_keystrokes("escape");

    cx.update(|_, cx| app.update(cx, |session| session.set_mode(UiMode::Simple)));
    cx.run_until_parked();
    press(cx, "delete");
    press(cx, "backspace");
    assert_eq!(band_count(&app, cx), count);
}

#[test]
fn a_text_field_keeps_its_keys() {
    let keys = KeyBindingContextPredicate::parse(KEYS).expect("predicate");
    let focus_in = |path: &[&str]| -> Vec<KeyContext> {
        path.iter()
            .map(|name| KeyContext::parse(name).expect("context"))
            .collect()
    };
    assert!(keys.depth_of(&focus_in(&["Equalize"])).is_some());
    assert!(
        keys.depth_of(&focus_in(&["Equalize", "BandStrip"]))
            .is_some()
    );
    assert!(
        keys.depth_of(&focus_in(&["Equalize", "BandEditor", "TextInput"]))
            .is_none()
    );
    assert!(keys.depth_of(&focus_in(&["Mixer"])).is_none());
}

fn select(app: &AppHandle, index: usize, cx: &mut VisualTestContext) {
    cx.update(|_, cx| app.update(cx, |session| session.model.select_band(index)));
    cx.run_until_parked();
}

fn selected(app: &AppHandle, cx: &VisualTestContext) -> Option<usize> {
    cx.read(|cx| app.model(cx).selected_band().map(|(index, _)| index))
}

#[gpui::test]
fn undo_brings_the_selection_back(cx: &mut TestAppContext) {
    let (app, cx) = page(cx, UiMode::Advanced);
    let undo = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| app.update(cx, |session| session.model.undo()));
        cx.run_until_parked();
    };
    let last = band_count(&app, cx) - 1;

    // The newest band comes back selected, whatever was selected meanwhile.
    select(&app, last, cx);
    press(cx, "delete");
    assert_eq!(selected(&app, cx), Some(last - 1));
    select(&app, 1, cx);
    undo(cx);
    assert_eq!(selected(&app, cx), Some(last));
    // Deleting it once more is an edit like the first: the neighbour is next.
    press(cx, "delete");
    assert_eq!(selected(&app, cx), Some(last - 1));
    undo(cx);
    assert_eq!(selected(&app, cx), Some(last));

    // An add gives the selection back to the band that had it.
    select(&app, 2, cx);
    cx.update(|_, cx| app.update(cx, |session| session.model.add_default_band()));
    cx.run_until_parked();
    assert_eq!(selected(&app, cx), Some(last + 1));
    undo(cx);
    assert_eq!(selected(&app, cx), Some(2));
}
