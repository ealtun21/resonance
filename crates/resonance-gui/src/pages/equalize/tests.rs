//! The keys of the Equalize page, in a headless window.

use gpui::{
    Bounds, KeyBindingContextPredicate, KeyContext, Modifiers, Pixels, TestAppContext,
    VisualTestContext, point, px, size,
};

use super::*;
use crate::model::session::Session;
use crate::testing::{self, bounds, click, press, shown};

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
fn a_narrow_window_lower_than_the_page_needs_scrolls_it(cx: &mut TestAppContext) {
    let (_, cx) = page(cx, UiMode::Advanced);
    let least = cx.read(|cx| cx.theme().size.page_least_h);
    let heights = |cx: &mut VisualTestContext, height: f32| {
        cx.simulate_resize(size(px(640.0), px(height)));
        cx.run_until_parked();
        let (page, area) = (bounds(cx, "equalize-advanced"), bounds(cx, "page-equalize"));
        (page.size.height, area.size.height)
    };
    // The smallest window leaves this much: the page fills it and nothing scrolls.
    let (page, area) = heights(cx, f32::from(least));
    assert_eq!(page, area);
    // Less, as with a large interface size: the page keeps its height and is scrolled.
    let (page, area) = heights(cx, 300.0);
    assert!(page == least && area < least, "{page:?} {area:?}");
    let table = bounds(cx, "equalize-band-strip");
    assert!(table.bottom() <= bounds(cx, "equalize-advanced").bottom());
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
        keys.depth_of(&focus_in(&["Equalize", "BandTable"]))
            .is_some()
    );
    assert!(
        keys.depth_of(&focus_in(&[
            "Equalize",
            "BandTable",
            "BandCell",
            "TextInput"
        ]))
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

// ── Where the parts stand ──────────────────────────────────────────────────

fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
}

/// Whether `inner` lies in `outer`, their edges included.
fn holds(outer: Bounds<Pixels>, inner: Bounds<Pixels>) -> bool {
    outer.left() <= inner.left()
        && inner.right() <= outer.right()
        && outer.top() <= inner.top()
        && inner.bottom() <= outer.bottom()
}

#[gpui::test]
fn the_bands_stand_beside_the_graph_and_under_it_in_a_narrow_window(cx: &mut TestAppContext) {
    let (_, cx) = page(cx, UiMode::Advanced);
    let t = cx.read(|cx| cx.theme().clone());
    let parts = |cx: &mut VisualTestContext| {
        (
            bounds(cx, "equalize-reference"),
            bounds(cx, "equalize-graph"),
            bounds(cx, "equalize-bands"),
        )
    };

    // The bar over the whole page, the graph, and the panel of bands at its right.
    resize(cx, 1240.0, 760.0);
    let (bar, graph, bands) = parts(cx);
    assert_eq!((bar.left(), bar.right()), (graph.left(), bands.right()));
    assert_eq!(bar.left(), t.space.page);
    assert_eq!(graph.top(), bar.bottom() + t.space.s12);
    assert_eq!(bands.size.width, t.size.panel_w);
    assert_eq!(bands.left(), graph.right() + t.space.gutter);
    assert_eq!(bands.top(), graph.top());
    // Under the bands the levels, down to the foot of the graph.
    let levels = bounds(cx, "levels-block");
    assert!(levels.top() > bands.bottom());
    assert_eq!(
        (levels.left(), levels.right()),
        (bands.left(), bands.right())
    );
    assert_eq!(levels.bottom(), graph.bottom());

    // A window too low for them gives their room to the table.
    resize(cx, 1240.0, 700.0);
    assert!(px(700.0) < t.size.dock_min_h && !shown(cx, "levels-block"));
    let (_, graph, bands) = parts(cx);
    assert_eq!(bands.bottom(), graph.bottom());

    // A narrow window: the table under the graph, five rows of it, the tools at its right.
    resize(cx, 900.0, 600.0);
    let (_, graph, bands) = parts(cx);
    assert!(!shown(cx, "levels-block"));
    assert_eq!((bands.left(), bands.right()), (graph.left(), graph.right()));
    assert_eq!(bands.top(), graph.bottom() + t.space.s12);
    assert!(graph.size.height >= t.size.graph_min_h);
    let (tools, table) = (
        bounds(cx, "equalize-band-editor"),
        bounds(cx, "equalize-band-strip"),
    );
    assert_eq!(table.size.width, t.size.panel_w);
    assert_eq!(tools.left(), table.right() + t.space.gutter);
    assert!(holds(table, bounds(cx, "band-chip-4")));

    // Narrower still, and low: the tools over the table, and no less than two rows.
    resize(cx, 720.0, 480.0);
    let (_, graph, bands) = parts(cx);
    assert!(graph.size.height >= t.size.graph_low_h);
    let (tools, table) = (
        bounds(cx, "equalize-band-editor"),
        bounds(cx, "equalize-band-strip"),
    );
    assert!(tools.bottom() <= table.top());
    assert_eq!((tools.left(), tools.right()), (bands.left(), bands.right()));
    assert!(holds(table, bounds(cx, "band-chip-1")));
}

#[gpui::test]
fn every_band_control_is_on_the_page_at_every_size(cx: &mut TestAppContext) {
    let (app, cx) = page(cx, UiMode::Advanced);
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.model.update_prefs(|prefs| {
                prefs.show_slope = true;
                prefs.show_scope = true;
                prefs.show_dynamics = true;
                prefs.per_channel_eq = true;
            });
            for _ in 0..14 {
                session.model.add_default_band();
            }
        });
    });
    let controls = [
        "band-solo",
        "band-listen",
        "band-remove",
        "band-add",
        "bands-remove-all",
        "band-slope",
        "band-scope",
        "band-dynamics",
        "band-channels",
        "band-enabled",
        "band-freq",
        "band-gain",
        "band-q",
    ];
    // The first is the page of the smallest window, without the bars around it.
    for (width, height) in [
        (656.0, 400.0),
        (720.0, 480.0),
        (900.0, 600.0),
        (1240.0, 760.0),
        (1600.0, 1000.0),
        (1920.0, 1040.0),
    ] {
        resize(cx, width, height);
        // The row of a band is scrolled to when the band is selected.
        select(&app, 0, cx);
        select(&app, 19, cx);
        let page = Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(height)));
        for control in controls {
            let at = bounds(cx, control);
            assert!(holds(page, at), "{control} at {width}x{height}: {at:?}");
        }
        let (table, row) = (
            bounds(cx, "equalize-band-strip"),
            bounds(cx, "band-chip-19"),
        );
        assert!(holds(table, row), "{width}x{height}: {row:?} in {table:?}");
    }
}
