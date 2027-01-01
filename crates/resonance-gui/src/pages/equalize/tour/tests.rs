//! The tour over the Equalize page in a headless window.

use gpui::{Modifiers, TestAppContext, VisualTestContext, px};

use super::*;
use crate::model::prefs::UiMode;
use crate::model::reference::RefOption;
use crate::model::session::Session;
use crate::pages::equalize::Equalize;
use crate::testing::{self, bounds, click, press, shown};

// ── Pure parts ─────────────────────────────────────────────────────────────

fn rect(left: f32, top: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(left), px(top)), size(px(width), px(height)))
}

const PAGE: Size<Pixels> = Size {
    width: px(1000.0),
    height: px(700.0),
};
const CARD: Pixels = px(420.0);
const GAP: Pixels = px(12.0);

#[test]
fn the_steps_come_in_order() {
    let mut steps = vec![Part::Graph];
    while let Some(next) = steps.last().copied().and_then(Part::next) {
        steps.push(next);
    }
    assert_eq!(steps, Part::ALL);
    assert_eq!(Part::Graph.back(), None);
    assert_eq!(Part::Reference.back(), Some(Part::Bands));
    for part in Part::ALL {
        assert!(!part.title().is_empty() && !part.text().is_empty());
    }
}

#[test]
fn the_card_sits_inside_a_tall_part() {
    // The graph: most of the page, little room above or below.
    let ring = rect(20.0, 60.0, 960.0, 400.0);
    let placed = place_card(PAGE, ring, CARD, GAP);
    assert_eq!(placed.edge, Edge::Bottom(px(700.0 - 460.0) + GAP));
    assert_eq!(placed.left, px(500.0 - 210.0));
}

#[test]
fn the_card_stands_beside_a_tall_part_that_leaves_the_room() {
    // The band table in its panel at the right, and the graph beside it.
    let (table, graph) = (
        rect(560.0, 60.0, 420.0, 500.0),
        rect(20.0, 60.0, 520.0, 500.0),
    );
    let placed = place_card(PAGE, table, CARD, GAP);
    assert_eq!(placed.edge, Edge::Top(px(60.0)));
    assert_eq!(placed.left, table.left() - GAP - CARD);
    let placed = place_card(PAGE, graph, CARD, GAP);
    assert_eq!(placed.edge, Edge::Top(px(60.0)));
    assert_eq!(placed.left, graph.right() + GAP);
}

#[test]
fn the_card_goes_above_a_part_at_the_bottom() {
    let ring = rect(20.0, 620.0, 960.0, 60.0);
    let placed = place_card(PAGE, ring, CARD, GAP);
    assert_eq!(placed.edge, Edge::Bottom(px(700.0 - 620.0) + GAP));
}

#[test]
fn the_card_goes_under_a_part_at_the_top_and_stays_on_the_page() {
    // The reference pills: top right corner.
    let ring = rect(800.0, 10.0, 180.0, 30.0);
    let placed = place_card(PAGE, ring, CARD, GAP);
    assert_eq!(placed.edge, Edge::Top(px(40.0) + GAP));
    assert_eq!(placed.left, PAGE.width - CARD - GAP);

    let left = place_card(PAGE, rect(0.0, 10.0, 100.0, 30.0), CARD, GAP);
    assert_eq!(left.left, GAP);
}

#[test]
fn the_ring_glides_from_part_to_part() {
    let (from, to) = (rect(0.0, 0.0, 100.0, 40.0), rect(200.0, 100.0, 300.0, 80.0));
    assert_eq!(between(from, to, 0.0), from);
    assert_eq!(between(from, to, 1.0), to);
    assert_eq!(between(from, to, 0.5), rect(100.0, 50.0, 200.0, 60.0));
}

// ── In a window ────────────────────────────────────────────────────────────

fn page(cx: &mut TestAppContext) -> (AppHandle, Entity<Tour>, &mut VisualTestContext) {
    let mut session = Session::sample();
    session.set_mode(UiMode::Advanced);
    let (app, page, cx) = testing::open(cx, session, Equalize::new);
    let tour = page.read_with(cx, |page, _| page.tour.clone());
    (app, tour, cx)
}

fn step(tour: &Entity<Tour>, cx: &VisualTestContext) -> Option<Part> {
    tour.read_with(cx, |tour, _| tour.step)
}

#[gpui::test]
fn the_pill_opens_it_and_the_buttons_walk_it(cx: &mut TestAppContext) {
    let (app, tour, cx) = page(cx);
    assert!(!shown(cx, "tour-card"));
    click(cx, "graph-tour");
    assert_eq!(step(&tour, cx), Some(Part::Graph));

    // The ring goes around the graph, the card is on the page, the scrim over the page only.
    let (ring, graph) = (bounds(cx, "tour-ring"), bounds(cx, "equalize-graph"));
    assert!(ring.contains(&graph.origin) && ring.contains(&graph.bottom_right()));
    assert!(ring.size.width < graph.size.width + px(20.0));
    let (card, page) = (bounds(cx, "tour-card"), bounds(cx, "page-equalize"));
    assert!(page.contains(&card.origin) && page.contains(&card.bottom_right()));
    assert_eq!(bounds(cx, "tour"), page);

    for part in [Part::Bands, Part::Reference] {
        assert!(shown(cx, "tour-skip"));
        click(cx, "tour-next");
        assert_eq!(step(&tour, cx), Some(part));
        let card = bounds(cx, "tour-card");
        assert!(page.contains(&card.origin) && page.contains(&card.bottom_right()));
    }
    // The last step has one way on.
    assert!(!shown(cx, "tour-skip"));
    click(cx, "tour-next");
    assert_eq!(step(&tour, cx), None);
    assert!(!shown(cx, "tour-card"));
    // Opening it by hand is not what the setting remembers.
    assert!(!cx.read(|cx| app.model(cx).prefs().tour_seen));
}

#[gpui::test]
fn every_part_has_its_place(cx: &mut TestAppContext) {
    let (_, tour, cx) = page(cx);
    let places = tour.read_with(cx, |tour, _| tour.places);
    assert_eq!(places.page, bounds(cx, "page-equalize"));
    assert_eq!(places.graph, bounds(cx, "equalize-graph"));
    assert_eq!(places.bands, bounds(cx, "equalize-bands"));
    assert_eq!(places.reference, bounds(cx, "reference-controls"));
}

#[gpui::test]
fn the_last_step_frames_only_the_controls_that_are_there(cx: &mut TestAppContext) {
    let (app, tour, cx) = page(cx);
    let framed = |cx: &mut VisualTestContext, on: bool| {
        cx.update(|_, cx| {
            app.update(cx, |session| {
                if session.reference().is_on(RefOption::Enabled) != on {
                    session.reference_mut().toggle(RefOption::Enabled);
                }
            });
        });
        cx.run_until_parked();
        tour.read_with(cx, |tour, _| tour.places.reference)
    };
    cx.simulate_resize(size(px(1400.0), px(900.0)));
    let (off, on) = (framed(cx, false), framed(cx, true));
    let room = bounds(cx, "equalize-reference");
    // The switch alone, or the bar from the switch to Auto-EQ at its end.
    assert!(off.size.width < on.size.width);
    assert_eq!((off.left(), on.left()), (room.left(), room.left()));
    assert_eq!(on.right(), room.right());
}

#[gpui::test]
fn the_way_in_goes_once_the_tour_was_seen(cx: &mut TestAppContext) {
    let (app, _, cx) = page(cx);
    // A low window has no way in: the tour has no room there.
    cx.simulate_resize(size(px(720.0), px(480.0)));
    assert!(!cx.update(|window, cx| has_room(window, cx)));
    assert!(!shown(cx, "graph-tour"));
    cx.simulate_resize(size(px(1400.0), px(900.0)));
    assert!(shown(cx, "graph-tour"));
    cx.update(|_, cx| {
        app.update(cx, |session| {
            session.model.update_prefs(|prefs| prefs.tour_seen = true);
        });
    });
    cx.run_until_parked();
    assert!(!shown(cx, "graph-tour"));
}

#[gpui::test]
fn the_keyboard_walks_and_leaves_it(cx: &mut TestAppContext) {
    let (_, tour, cx) = page(cx);
    click(cx, "graph-tour");
    cx.simulate_keystrokes("right");
    assert_eq!(step(&tour, cx), Some(Part::Bands));
    press(cx, "enter");
    assert_eq!(step(&tour, cx), Some(Part::Reference));
    cx.simulate_keystrokes("left left left");
    assert_eq!(step(&tour, cx), Some(Part::Graph));
    cx.simulate_keystrokes("escape");
    assert_eq!(step(&tour, cx), None);
}

#[gpui::test]
fn skip_and_the_scrim_close_it(cx: &mut TestAppContext) {
    let (_, tour, cx) = page(cx);
    click(cx, "graph-tour");
    click(cx, "tour-skip");
    assert_eq!(step(&tour, cx), None);

    click(cx, "graph-tour");
    let corner = bounds(cx, "page-equalize").bottom_right() - point(px(3.0), px(3.0));
    cx.simulate_click(corner, Modifiers::none());
    assert_eq!(step(&tour, cx), None);
}

#[gpui::test]
fn the_page_under_it_takes_no_clicks(cx: &mut TestAppContext) {
    let (app, tour, cx) = page(cx);
    let bands =
        |cx: &VisualTestContext| cx.read(|cx| app.model(cx).state().expect("state").bands.clone());
    let before = bands(cx);
    click(cx, "graph-tour");

    // A double-click in the lit graph would add a band: here it only ends the tour.
    let graph = bounds(cx, "equalize-graph");
    let at = graph.origin + point(graph.size.width * 0.7, graph.size.height * 0.3);
    cx.simulate_click(at, Modifiers::none());
    assert_eq!(step(&tour, cx), None);
    assert_eq!(bands(cx), before);

    // A click on the card is not a click on the scrim.
    click(cx, "graph-tour");
    let card = bounds(cx, "tour-card");
    cx.simulate_click(card.origin + point(px(30.0), px(40.0)), Modifiers::none());
    assert_eq!(step(&tour, cx), Some(Part::Graph));
}

#[gpui::test]
fn it_starts_by_itself_once(cx: &mut TestAppContext) {
    let (app, tour, cx) = page(cx);
    let seen = |cx: &VisualTestContext| cx.read(|cx| app.model(cx).prefs().tour_seen);
    assert!(!seen(cx));
    assert_eq!(step(&tour, cx), None);

    let arm = |cx: &mut VisualTestContext| {
        tour.update(cx, |tour, cx| {
            tour.arm();
            cx.notify();
        });
        cx.run_until_parked();
    };
    arm(cx);
    assert_eq!(step(&tour, cx), Some(Part::Graph));
    assert!(seen(cx));

    cx.simulate_keystrokes("escape");
    arm(cx);
    assert_eq!(step(&tour, cx), None);
}

#[gpui::test]
fn a_low_window_keeps_it_waiting_for_a_taller_one(cx: &mut TestAppContext) {
    let (app, tour, cx) = page(cx);
    let seen = |cx: &VisualTestContext| cx.read(|cx| app.model(cx).prefs().tour_seen);
    cx.simulate_resize(size(px(720.0), px(480.0)));
    tour.update(cx, |tour, cx| {
        tour.arm();
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!cx.update(|window, cx| has_room(window, cx)));
    assert_eq!((step(&tour, cx), seen(cx)), (None, false));

    cx.simulate_resize(size(px(1240.0), px(760.0)));
    cx.run_until_parked();
    assert_eq!((step(&tour, cx), seen(cx)), (Some(Part::Graph), true));
}

#[gpui::test]
fn started_from_simple_mode_it_ends_there(cx: &mut TestAppContext) {
    let mut session = Session::sample();
    session.set_mode(UiMode::Simple);
    let (app, page, cx) = testing::open(cx, session, Equalize::new);
    let tour = page.read_with(cx, |page, _| page.tour.clone());
    let mode = |cx: &VisualTestContext| cx.read(|cx| app.read(cx).mode());
    let pick = |mode: UiMode, cx: &mut VisualTestContext| {
        cx.update(|_, cx| app.update(cx, |session| session.set_mode(mode)));
        cx.run_until_parked();
    };
    let take_tour = |cx: &mut VisualTestContext| {
        page.update_in(cx, |page, window, cx| page.take_tour(window, cx));
        cx.run_until_parked();
        assert!(shown(cx, "tour-card"));
        assert_eq!(mode(cx), UiMode::Advanced);
    };

    take_tour(cx);
    cx.simulate_keystrokes("escape");
    assert_eq!((step(&tour, cx), mode(cx)), (None, UiMode::Simple));

    // Walked to its end it goes back as well.
    take_tour(cx);
    for _ in Part::ALL {
        click(cx, "tour-next");
    }
    assert_eq!((step(&tour, cx), mode(cx)), (None, UiMode::Simple));

    // A mode picked in the top bar meanwhile ends the tour and is kept from then on.
    take_tour(cx);
    pick(UiMode::Simple, cx);
    assert_eq!(step(&tour, cx), None);
    pick(UiMode::Advanced, cx);
    assert!(!shown(cx, "tour-card"));
    click(cx, "graph-tour");
    cx.simulate_keystrokes("escape");
    assert_eq!((step(&tour, cx), mode(cx)), (None, UiMode::Advanced));
}
