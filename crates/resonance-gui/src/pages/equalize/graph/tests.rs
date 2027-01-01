//! The graph in a headless window on the sample session: what the pointer does to the
//! model, and what a redraw costs.

use gpui::{Modifiers, ScrollDelta, TestAppContext, VisualTestContext, px};

use super::super::Equalize;
use super::*;
use crate::model::actions::AxisLock;
use crate::model::demo;
use crate::model::prefs::UiMode;
use crate::testing::{self, bounds, click, press, shown};

// ── Pure parts ─────────────────────────────────────────────────────────────

const AXES: PlotAxes = PlotAxes {
    view: ViewRange::FULL,
    db: 18.0,
};
const SIZE: PlotSize = PlotSize {
    width: 1000.0,
    height: 400.0,
};

fn close(a: f64, b: f64, within: f64) -> bool {
    (a - b).abs() <= within
}

/// A peaking band whose node is `x` pixels from the left edge of [`SIZE`], on 0 dB.
fn band_at(x: f64) -> BandState {
    let template = demo::state().bands.swap_remove(1);
    BandState {
        freq: AXES.freq_of(x / SIZE.width),
        gain_db: 0.0,
        enabled: true,
        ..template
    }
}

/// A pointer `x` pixels from the left edge, `below` pixels under the 0 dB line.
fn pointer(x: f64, below: f64) -> UnitPos {
    UnitPos {
        x: x / SIZE.width,
        y: 0.5 + below / SIZE.height,
    }
}

#[test]
fn a_press_takes_the_nearest_node_in_reach() {
    let bands = [band_at(300.0), band_at(700.0)];
    let pick = |at| pick(&bands, None, &AXES, SIZE, at);
    assert_eq!(pick(pointer(305.0, 4.0)), Some(0));
    assert_eq!(pick(pointer(692.0, -3.0)), Some(1));
    assert_eq!(pick(pointer(500.0, 0.0)), None);
    assert_eq!(pick(pointer(300.0, PICK_RADIUS_PX + 1.0)), None);
}

#[test]
fn a_bypassed_band_is_not_picked() {
    let mut bands = [band_at(300.0), band_at(700.0)];
    bands[0].enabled = false;
    assert_eq!(
        pick(&bands, Some(0), &AXES, SIZE, pointer(300.0, 0.0)),
        None
    );
}

#[test]
fn the_selected_node_wins_a_tie() {
    // Two nodes 3 px apart; the pointer is 1 px nearer to the first.
    let bands = [band_at(500.0), band_at(503.0)];
    let at = pointer(501.0, 0.0);
    assert_eq!(pick(&bands, None, &AXES, SIZE, at), Some(0));
    assert_eq!(pick(&bands, Some(1), &AXES, SIZE, at), Some(1));
    assert_eq!(pick(&bands, Some(0), &AXES, SIZE, at), Some(0));
}

#[test]
fn a_clearly_nearer_node_beats_the_selected_one() {
    let bands = [band_at(500.0), band_at(510.0)];
    assert_eq!(
        pick(&bands, Some(1), &AXES, SIZE, pointer(499.0, 0.0)),
        Some(0)
    );
}

#[test]
fn a_right_drag_scales_q_from_where_it_started() {
    assert!(close(dragged_q(1.4, 0.0), 1.4, 1e-12));
    // Up narrows, down widens, by the same factor whatever the start.
    assert!(dragged_q(1.4, -40.0) > 1.4);
    assert!(dragged_q(1.4, 40.0) < 1.4);
    assert!(close(
        dragged_q(1.0, -40.0),
        dragged_q(4.0, -40.0) / 4.0,
        1e-12
    ));
    assert!(close(
        dragged_q(1.4, -40.0) * dragged_q(1.4, 40.0),
        1.4 * 1.4,
        1e-9
    ));
    assert!(close(dragged_q(1.4, -10_000.0), *Q.end(), 1e-12));
    assert!(close(dragged_q(1.4, 10_000.0), *Q.start(), 1e-12));
}

#[test]
fn the_frame_maps_values_to_pixels_and_back() {
    let frame = Frame {
        area: Bounds::new(point(px(10.0), px(30.0)), size(px(800.0), px(300.0))),
        axes: AXES,
    };
    let at = frame.at((log_freq(1000.0), 6.0));
    let (freq, gain) = frame.value_at(at);
    assert!(close(freq, 1000.0, 0.5), "{freq}");
    assert!(close(gain, 6.0, 0.01), "{gain}");
    let corner = frame.at((log_freq(20.0), 18.0)) - frame.area.origin;
    assert!(corner.x.abs() < px(0.01) && corner.y.abs() < px(0.01));
    // Far outside the rectangle the values stop at the edit limits.
    let (freq, gain) = frame.value_at(point(px(-500.0), px(-5000.0)));
    assert!(close(freq, 20.0, 1e-9));
    assert!(close(gain, *GAIN_DB.end(), 1e-9));
}

#[test]
fn the_spectrum_is_smooth_between_its_columns() {
    let mut envelope = SpectrumEnvelope::default();
    let mut bins = vec![0.0; 16];
    bins[1] = 1.0;
    envelope.advance(&bins, Duration::from_secs(1));
    let columns: Vec<SpectrumBar> = envelope.bars(ViewRange::FULL).collect();
    let full = ViewRange::FULL;
    let centre = |column: f64| full.lo() + full.span() * (column + 0.5) / 16.0;

    let (height, level) = level_at(&columns, centre(1.0));
    assert!(close(height, columns[1].height, 1e-9));
    assert!((level - columns[1].level).abs() < 1e-6);
    let (between, _) = level_at(&columns, f64::midpoint(centre(0.0), centre(1.0)));
    assert!(close(
        between,
        f64::midpoint(columns[0].height, columns[1].height),
        1e-9
    ));
    // Outside the outer centres the outer columns hold.
    assert!(close(
        level_at(&columns, full.lo()).0,
        columns[0].height,
        1e-9
    ));
    assert!(close(
        level_at(&columns, full.hi()).0,
        columns[15].height,
        1e-9
    ));
    assert_eq!(level_at(&[], centre(3.0)), (0.0, 0.0));
}

#[test]
fn region_names_make_room_for_each_other_and_never_overlap() {
    // The regions of an 800 px plot, with the widths of their names.
    let t = Tokens::default();
    let gap = name_gap(&t);
    let width = [48.0, 48.0, 36.0, 36.0, 48.0, 60.0, 18.0];
    let mut left = 32.0;
    let spans = [129.0, 153.0, 140.0, 161.0, 47.0, 59.0, 80.0];
    let regions: Vec<_> = spans
        .iter()
        .zip(width)
        .map(|(&span, name)| {
            let region = (px(left), px(left + span), px(name));
            left += span;
            region
        })
        .collect();
    let limits = (px(32.0), px(left));
    let check = |regions: &[(Pixels, Pixels, Pixels)], limits| {
        let places = place_names(regions, limits, gap);
        let shown: Vec<_> = places
            .iter()
            .zip(regions)
            .filter_map(|(at, region)| at.map(|at| (at, at + region.2)))
            .collect();
        // As far apart as the columns of a row, or two names read as one phrase.
        assert!(
            shown
                .windows(2)
                .all(|w| w[0].1 + t.space.s12 <= w[1].0 + px(0.01)),
            "{shown:?}"
        );
        places
    };
    assert!(check(&regions, limits).iter().all(Option::is_some));

    // Squeezed to half, the wide regions keep their names, and of the narrow ones the name
    // that cannot keep its distance goes.
    let half: Vec<_> = regions
        .iter()
        .map(|&(a, b, name)| (a / 2.0, b / 2.0, name))
        .collect();
    let places = check(&half, (limits.0 / 2.0, limits.1 / 2.0));
    assert!(places[..4].iter().all(Option::is_some));
    assert!(places[5].is_none());
    assert!(places[4].is_some() && places[6].is_some());
}

fn lines(curves: &Curves) -> Vec<Line> {
    curves.lines.iter().map(|(line, _)| *line).collect()
}

#[test]
fn one_curve_for_the_eq_or_one_per_channel() {
    let mut session = Session::sample();
    let combined = curves(&session, ViewRange::FULL);
    assert_eq!(lines(&combined), [Line::Eq]);
    assert!(combined.legend.is_empty());
    assert_eq!(combined.lines[0].1.len(), EQ_POINTS);

    session.set_mode(UiMode::Advanced);
    let split = curves(&session, ViewRange::FULL);
    let channel = |c| Line::Series(SeriesKey::Channel(c));
    assert_eq!(lines(&split), [channel(1), channel(0)]);
    assert_eq!(split.legend.len(), 2);
    // The fourth band is on the left channel only: the two curves differ.
    assert_ne!(split.lines[0].1, split.lines[1].1);
    assert!(split.peak >= combined.peak - 1e-9);
}

#[test]
fn the_reference_adds_its_curves_under_the_eq() {
    let mut session = Session::sample();
    session.reference_mut().apply_demo();
    let shown = curves(&session, ViewRange::FULL);
    let series = |key| Line::Series(key);
    assert_eq!(
        lines(&shown),
        [
            series(SeriesKey::Target),
            series(SeriesKey::Measured),
            series(SeriesKey::Result),
            Line::Eq
        ]
    );
    assert!(!shown.bounds.is_empty());
    assert_eq!(
        shown.legend.last(),
        Some(&(Line::Eq, SharedString::from("EQ")))
    );

    // With a result per channel the plain EQ curve would be one line too many.
    session.set_mode(UiMode::Advanced);
    let split = curves(&session, ViewRange::FULL);
    assert!(!lines(&split).contains(&Line::Eq));
    assert!(lines(&split).contains(&series(SeriesKey::ChannelResult(1))));
}

#[test]
fn the_lock_guide_keeps_off_the_labels() {
    let t = Tokens::default();
    let bounds = Bounds::new(point(px(80.0), px(110.0)), size(px(800.0), px(400.0)));
    let area = plot_area(bounds, HeightClass::Regular, &t);
    let node = area.center();
    let (top, bottom) = lock_guide(Axis::Frequency, node, area, &t);
    assert!(top.y >= area.top() && bottom.y + t.size.curve <= area.bottom());
    assert_eq!((top.x, bottom.x), (node.x, node.x));
    let (left, right) = lock_guide(Axis::Gain, node, area, &t);
    assert!(left.x >= gutter(bounds, &t) && right.x < area.right());
    assert_eq!((left.y, right.y), (node.y, node.y));
}

#[test]
fn the_axis_ignores_the_depth_of_a_stop_band() {
    let mut session = Session::sample();
    for reference in [false, true] {
        if reference {
            session.reference_mut().apply_demo();
        }
        let before = curves(&session, ViewRange::FULL).peak;
        session.model.add_band(BandType::HighPass, 254.0, 0.0, 0.7);
        let index = session.model.selected_band().expect("the new band").0;
        session.model.set_band_slope(index, 24);
        let filtered = curves(&session, ViewRange::FULL);
        // The slope is there, but the axis stays where the other bands need it.
        let deepest = filtered.lines.iter().flat_map(|(_, points)| points);
        assert!(deepest.map(|p| p.1).fold(0.0, f64::min) < -50.0);
        assert!(
            close(filtered.peak, before, 0.5),
            "{} {before}",
            filtered.peak
        );

        // A filter that rises at its corner does count.
        session.model.set_band_slope(index, 12);
        session.model.set_band_q(index, 20.0);
        assert!(curves(&session, ViewRange::FULL).peak > before + 5.0);
        session.model.remove_band(index);
    }
}

// ── In a window ────────────────────────────────────────────────────────────

struct Bench<'a> {
    app: AppHandle,
    plot: Entity<Plot>,
    cx: &'a mut VisualTestContext,
}

fn bench(cx: &mut TestAppContext, session: Session) -> Bench<'_> {
    let (app, graph, cx) = testing::open(cx, session, |app, window, cx| {
        let tour = cx.new(|cx| Tour::new(app.clone(), window, cx));
        Graph::new(app, tour, window, cx)
    });
    let plot = graph.read_with(cx, |graph, _| graph.plot.clone());
    Bench { app, plot, cx }
}

impl Bench<'_> {
    fn frame(&self) -> Frame {
        self.plot.read_with(self.cx, |plot, _| plot.frame())
    }

    fn bands(&self) -> Vec<BandState> {
        self.cx
            .read(|cx| self.app.model(cx).state().expect("state").bands.clone())
    }

    fn band(&self, index: usize) -> BandState {
        self.bands().swap_remove(index)
    }

    fn node(&self, index: usize) -> Point<Pixels> {
        self.frame().node(&self.band(index))
    }

    fn selected(&self) -> Option<usize> {
        self.cx
            .read(|cx| self.app.model(cx).selected_band().map(|(index, _)| index))
    }

    fn can_undo(&self) -> bool {
        self.cx.read(|cx| self.app.model(cx).can_undo())
    }

    fn undo(&mut self) {
        self.cx
            .update(|_, cx| self.app.update(cx, |session| session.model.undo()));
    }

    fn lock(&self) -> Option<AxisLock> {
        self.cx.read(|cx| self.app.model(cx).axis_lock())
    }

    fn view(&self) -> ViewRange {
        self.plot.read_with(self.cx, |plot, _| plot.view)
    }

    fn gesture(&self) -> Gesture {
        self.plot.read_with(self.cx, |plot, _| plot.gesture)
    }

    fn down(&mut self, at: Point<Pixels>, button: MouseButton, clicks: usize, keys: Modifiers) {
        self.cx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: keys,
            button,
            click_count: clicks,
            first_mouse: false,
        });
    }

    fn drag(&mut self, to: Point<Pixels>, button: MouseButton) {
        self.cx.simulate_mouse_move(to, button, Modifiers::none());
    }

    fn up(&mut self, at: Point<Pixels>, button: MouseButton) {
        self.cx.simulate_mouse_up(at, button, Modifiers::none());
    }

    fn double_click(&mut self, at: Point<Pixels>, button: MouseButton, keys: Modifiers) {
        for clicks in [1, 2] {
            self.down(at, button, clicks, keys);
            self.up(at, button);
        }
    }

    fn wheel(&mut self, at: Point<Pixels>, lines: f32) {
        self.cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(0.0, lines)),
            ..ScrollEvent::default()
        });
    }
}

/// The graph on its page, where the keys and the other band controls are.
fn page(cx: &mut TestAppContext, mut session: Session) -> Bench<'_> {
    session.set_mode(UiMode::Advanced);
    let (app, page, cx) = testing::open(cx, session, Equalize::new);
    let plot = page.read_with(cx, |page, cx| page.graph.read(cx).plot.clone());
    Bench { app, plot, cx }
}

fn offset(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

/// Whether `inner` lies in `outer`, their edges included.
fn holds(outer: Bounds<Pixels>, inner: Bounds<Pixels>) -> bool {
    outer.left() <= inner.left()
        && inner.right() <= outer.right()
        && outer.top() <= inner.top()
        && inner.bottom() <= outer.bottom()
}

#[gpui::test]
fn a_click_selects_a_node_and_changes_nothing(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    assert_eq!(bench.selected(), Some(0));
    let before = bench.bands();

    let at = bench.node(3) + offset(4.0, -3.0);
    bench.down(at, MouseButton::Left, 1, Modifiers::none());
    // A shaky hand stays inside the slop.
    bench.drag(at + offset(1.0, 1.0), MouseButton::Left);
    bench.up(at + offset(1.0, 1.0), MouseButton::Left);

    assert_eq!(bench.selected(), Some(3));
    assert_eq!(bench.bands(), before);
    assert!(!bench.can_undo());
    assert_eq!(bench.gesture(), Gesture::Idle);
}

#[gpui::test]
fn a_click_on_empty_space_does_nothing(cx: &mut TestAppContext) {
    let bench = bench(cx, Session::sample());
    let before = bench.bands();
    let at = bench.frame().at((log_freq(5000.0), -10.0));
    bench.cx.simulate_click(at, Modifiers::none());
    assert_eq!(bench.bands(), before);
    assert_eq!(bench.selected(), Some(0));
}

#[gpui::test]
fn a_drag_moves_the_band_in_one_undo_step(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let before = bench.band(1);
    let grab = offset(3.0, 2.0);
    let node = bench.node(1);
    bench.down(node + grab, MouseButton::Left, 1, Modifiers::none());

    // The band lands where the node is dragged to, not where the pointer is.
    for travel in [
        offset(20.0, -10.0),
        offset(60.0, -25.0),
        offset(100.0, -50.0),
    ] {
        bench.drag(node + grab + travel, MouseButton::Left);
        let (freq, gain) = bench.frame().value_at(node + travel);
        let band = bench.band(1);
        assert!(close(band.freq, freq, freq * 1e-6), "{} {freq}", band.freq);
        assert!(close(band.gain_db, gain, 1e-6), "{} {gain}", band.gain_db);
    }
    assert!(bench.band(1).freq > before.freq && bench.band(1).gain_db > before.gain_db);

    // It goes on under the plot, over the readout line.
    let readout = bounds(bench.cx, "graph-readout").center();
    bench.drag(readout, MouseButton::Left);
    let (freq, gain) = bench.frame().value_at(readout - grab);
    assert!(close(bench.band(1).freq, freq, freq * 1e-6));
    assert!(close(bench.band(1).gain_db, gain, 1e-6));
    assert!(gain < -18.0, "{gain}");

    bench.up(readout, MouseButton::Left);
    assert_eq!(bench.gesture(), Gesture::Idle);
    assert_eq!(bench.selected(), Some(1));
    bench.undo();
    assert_eq!(bench.band(1), before);
    assert!(!bench.can_undo());
}

#[gpui::test]
fn a_release_nobody_saw_ends_the_drag(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let node = bench.node(1);
    bench.down(node, MouseButton::Left, 1, Modifiers::none());
    bench.drag(node + offset(40.0, 0.0), MouseButton::Left);
    let moved = bench.band(1);

    // The button went up outside the window: the next move comes without it.
    bench
        .cx
        .simulate_mouse_move(node + offset(90.0, 30.0), None, Modifiers::none());
    assert_eq!(bench.gesture(), Gesture::Idle);
    assert_eq!(bench.band(1), moved);
    assert!(bench.can_undo());
}

#[gpui::test]
fn a_drag_does_not_outlive_its_page(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let node = bench.node(1);
    bench.down(node, MouseButton::Left, 1, Modifiers::none());
    bench.drag(node + offset(40.0, 0.0), MouseButton::Left);
    let moved = bench.band(1);

    // Ctrl+2 and back, with the button still down.
    for page in [Page::Effects, Page::Equalize] {
        bench
            .cx
            .update(|_, cx| bench.app.update(cx, |session| session.go_to(page)));
        bench.cx.run_until_parked();
    }
    assert_eq!(bench.gesture(), Gesture::Idle);
    bench.drag(node + offset(90.0, 30.0), MouseButton::Left);
    assert_eq!(bench.band(1), moved);
}

#[gpui::test]
fn a_right_drag_changes_q_only(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let before = bench.band(3);
    let node = bench.node(3);
    bench.down(node, MouseButton::Right, 1, Modifiers::none());
    assert_eq!(bench.selected(), Some(3));

    bench.drag(node + offset(15.0, -30.0), MouseButton::Right);
    bench.drag(node + offset(-40.0, -60.0), MouseButton::Right);
    let band = bench.band(3);
    assert!(
        close(band.q, dragged_q(before.q, -60.0), 1e-9),
        "{}",
        band.q
    );
    assert!(band.q > before.q);
    assert_eq!((band.freq, band.gain_db), (before.freq, before.gain_db));

    // A left release is not the end of it.
    bench.up(node, MouseButton::Left);
    assert_ne!(bench.gesture(), Gesture::Idle);
    bench.up(node, MouseButton::Right);
    assert_eq!(bench.gesture(), Gesture::Idle);
    bench.undo();
    assert_eq!(bench.band(3), before);
    assert!(!bench.can_undo());
}

#[gpui::test]
fn a_double_click_on_empty_space_adds_a_band_there(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let count = bench.bands().len();
    let at = bench.frame().at((log_freq(5000.0), -10.0));
    bench.double_click(at, MouseButton::Left, Modifiers::none());

    assert_eq!(bench.bands().len(), count + 1);
    assert_eq!(bench.selected(), Some(count));
    let band = bench.band(count);
    assert_eq!(band.band_type, BandType::Peaking);
    assert!(close(band.freq, 5000.0, 10.0), "{}", band.freq);
    assert!(close(band.gain_db, -10.0, 0.05), "{}", band.gain_db);
    assert!(close(band.q, NEW_BAND_Q, 1e-12));
    // Its node is under the pointer.
    let node = bench.node(count);
    assert!((node.x - at.x).abs() < px(1.0) && (node.y - at.y).abs() < px(1.0));

    bench.undo();
    assert_eq!(bench.bands().len(), count);
    assert!(!bench.can_undo());
}

#[gpui::test]
fn a_double_click_on_a_node_adds_nothing(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let before = bench.bands();
    let node = bench.node(2);
    bench.double_click(node, MouseButton::Left, Modifiers::none());
    assert_eq!(bench.bands(), before);
    assert_eq!(bench.selected(), Some(2));
}

#[gpui::test]
fn a_double_right_click_locks_an_axis(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let before = bench.band(1);
    let node = bench.node(1);
    bench.double_click(node, MouseButton::Right, Modifiers::none());
    assert_eq!(
        bench.lock(),
        Some(AxisLock {
            band: 1,
            held: Axis::Frequency
        })
    );
    assert_eq!(bench.selected(), Some(1));
    assert_eq!(bench.band(1), before);

    // The frequency holds; the gain follows the pointer.
    bench.down(node, MouseButton::Left, 1, Modifiers::none());
    bench.drag(node + offset(80.0, -40.0), MouseButton::Left);
    bench.up(node + offset(80.0, -40.0), MouseButton::Left);
    let raised = bench.band(1);
    assert!(close(raised.freq, before.freq, 1e-12));
    assert!(raised.gain_db > before.gain_db + 1.0);

    // The same again takes the lock off; with Shift it is the gain that holds.
    let node = bench.node(1);
    bench.double_click(node, MouseButton::Right, Modifiers::none());
    assert_eq!(bench.lock(), None);
    bench.double_click(node, MouseButton::Right, Modifiers::shift());
    assert_eq!(
        bench.lock(),
        Some(AxisLock {
            band: 1,
            held: Axis::Gain
        })
    );
    bench.down(node, MouseButton::Left, 1, Modifiers::none());
    bench.drag(node + offset(80.0, -40.0), MouseButton::Left);
    bench.up(node + offset(80.0, -40.0), MouseButton::Left);
    let shifted = bench.band(1);
    assert!(shifted.freq > raised.freq * 1.1);
    assert!(close(shifted.gain_db, raised.gain_db, 1e-12));
}

#[gpui::test]
fn the_wheel_zooms_around_the_pointer(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    assert!(!shown(bench.cx, "graph-zoom"));
    let at = bench.frame().at((log_freq(1000.0), 0.0));
    let under = |bench: &Bench| {
        let frame = bench.frame();
        frame.axes.logf_of(frame.unit(at).x)
    };

    // Out of the full range there is nowhere to go.
    bench.wheel(at, -3.0);
    assert_eq!(bench.view(), ViewRange::FULL);

    bench.wheel(at, 3.0);
    let once = bench.view();
    assert!(once.is_zoomed() && once.span() < ViewRange::FULL.span());
    assert!(close(under(&bench), log_freq(1000.0), 1e-6));
    bench.wheel(at, 3.0);
    assert!(bench.view().span() < once.span());
    assert!(close(under(&bench), log_freq(1000.0), 1e-6));
    bench.wheel(at, -3.0);
    assert!(close(bench.view().span(), once.span(), 1e-9));

    // The readout shows while zoomed, and its button goes back.
    assert!(shown(bench.cx, "graph-zoom"));
    click(bench.cx, "graph-zoom-reset");
    assert_eq!(bench.view(), ViewRange::FULL);
    assert!(!shown(bench.cx, "graph-zoom"));
}

#[gpui::test]
fn a_shift_drag_zooms_to_the_picked_range(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let before = bench.bands();
    let frame = bench.frame();
    let (from, to) = (
        frame.at((log_freq(200.0), 3.0)),
        frame.at((log_freq(2000.0), -6.0)),
    );
    bench.down(from, MouseButton::Left, 1, Modifiers::shift());
    bench
        .cx
        .simulate_mouse_move(to, MouseButton::Left, Modifiers::shift());
    assert!(matches!(bench.gesture(), Gesture::Range { .. }));
    assert_eq!(bench.view(), ViewRange::FULL);
    bench.up(to, MouseButton::Left);

    let (low, high) = bench.view().hz();
    assert!(close(low, 200.0, 1.0), "{low}");
    assert!(close(high, 2000.0, 10.0), "{high}");
    assert_eq!(bench.bands(), before);
    assert!(shown(bench.cx, "graph-zoom"));

    // A band outside the view has no node to grab.
    let outside = bench.node(5);
    assert!(outside.x > bench.frame().area.right());
}

#[gpui::test]
fn the_pointer_lights_the_node_under_it(cx: &mut TestAppContext) {
    let bench = bench(cx, Session::sample());
    let hover = |bench: &Bench| bench.plot.read_with(bench.cx, |plot, _| plot.hover);
    let node = bench.node(2);
    bench.cx.simulate_mouse_move(node, None, Modifiers::none());
    assert_eq!(hover(&bench), Some(2));
    // Its tooltip hangs on a target around the node.
    let tip = bounds(bench.cx, "graph-node-tip");
    assert!(tip.contains(&node) && tip.size.width < px(40.0));
    bench
        .cx
        .simulate_mouse_move(node + offset(0.0, 60.0), None, Modifiers::none());
    assert_eq!(hover(&bench), None);
    assert!(!shown(bench.cx, "graph-node-tip"));
}

#[gpui::test]
fn the_legend_shows_and_hides_curves(cx: &mut TestAppContext) {
    let mut session = Session::sample();
    session.reference_mut().apply_demo();
    let bench = bench(cx, session);
    let hidden = |bench: &Bench, key| {
        bench
            .cx
            .read(|cx| bench.app.read(cx).reference().is_series_hidden(key))
    };
    let rows = bench
        .plot
        .read_with(bench.cx, |plot, _| plot.curves.legend.clone());
    assert_eq!(
        rows.first().map(|row| row.0),
        Some(Line::Series(SeriesKey::Result))
    );
    assert_eq!(rows.len(), 5);

    click(bench.cx, "legend-0");
    assert!(hidden(&bench, SeriesKey::Result));
    click(bench.cx, "legend-0");
    assert!(!hidden(&bench, SeriesKey::Result));

    // The EQ curve is the graph's own.
    click(bench.cx, "legend-4");
    assert!(bench.plot.read_with(bench.cx, |plot, _| plot.eq_hidden));
    // A click on the legend is not a click on the plot under it.
    assert_eq!(bench.selected(), Some(0));
}

#[gpui::test]
fn each_channel_has_a_legend_row(cx: &mut TestAppContext) {
    let mut session = Session::sample();
    session.set_mode(UiMode::Advanced);
    let bench = bench(cx, session);
    click(bench.cx, "legend-1");
    let hidden = bench.cx.read(|cx| {
        let reference = bench.app.read(cx).reference();
        [0, 1].map(|c| reference.is_series_hidden(SeriesKey::Channel(c)))
    });
    assert_eq!(hidden, [false, true]);
    assert!(!shown(bench.cx, "legend-2"));
}

#[gpui::test]
fn a_shared_curve_is_drawn_once_in_the_accent(cx: &mut TestAppContext) {
    let mut session = Session::sample();
    session.set_mode(UiMode::Advanced);
    let mut state = demo::state();
    for band in &mut state.bands {
        band.channels = resonance_ipc::ChannelMask::ALL;
    }
    session.connect(state);
    let bench = bench(cx, session);
    let drawn = |bench: &Bench| {
        bench.plot.read_with(bench.cx, |plot, cx| {
            let lines = plot.curves.lines.iter().map(|(line, _)| *line);
            lines
                .filter(|line| !plot.is_hidden(*line, cx) && !plot.is_covered(*line, cx))
                .collect::<Vec<_>>()
        })
    };
    let channel = |c| Line::Series(SeriesKey::Channel(c));
    assert_eq!(drawn(&bench), [channel(0)]);
    bench.cx.update(|_, cx| {
        assert_eq!(line_color(channel(0), cx.theme()), cx.theme().accent);
    });
    // With the first one hidden the other shows.
    click(bench.cx, "legend-0");
    assert_eq!(drawn(&bench), [channel(1)]);
}

#[gpui::test]
fn a_meter_frame_repaints_only_the_spectrum(cx: &mut TestAppContext) {
    let bench = bench(cx, Session::sample());
    let counts = |bench: &Bench| {
        bench.plot.read_with(bench.cx, |plot, _| {
            (plot.drawn.paints, plot.drawn.builds, plot.revision)
        })
    };
    let before = counts(&bench);
    assert!(before.0 >= 1 && before.1 >= 1);

    for level in [0.4, 0.8, 0.2] {
        bench.cx.update(|_, cx| {
            bench.app.meters().update(cx, |meters, cx| {
                meters.frame.spectrum = vec![level; 16];
                cx.notify();
            });
        });
        bench.cx.run_until_parked();
    }
    let spectrum = bench
        .plot
        .read_with(bench.cx, |plot, _| plot.spectrum.clone());
    let level = spectrum.read_with(bench.cx, |spectrum, _| {
        spectrum
            .envelope
            .bars(ViewRange::FULL)
            .next()
            .map(|bar| bar.level)
    });
    assert!(level.is_some_and(|level| level > 0.0));
    // The plot was neither computed nor painted again.
    assert_eq!(counts(&bench), before);

    // A change of the bands is: the curves once, the paths once.
    bench.cx.update(|_, cx| {
        bench
            .app
            .update(cx, |session| session.model.set_band_q(1, 3.0));
    });
    bench.cx.run_until_parked();
    let after = counts(&bench);
    assert_eq!((after.1, after.2), (before.1 + 1, before.2 + 1));
    assert!(after.0 > before.0);
}

#[gpui::test]
fn the_axis_waits_for_the_release_of_a_dragged_node(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let range = |bench: &Bench| bench.plot.read_with(bench.cx, |plot, _| plot.axis.range());
    // A long step of the glide, as the frames of a second would make.
    let glide = |bench: &mut Bench| {
        bench.plot.update(bench.cx, |plot, cx| {
            plot.stepping = Instant::now().checked_sub(SNAP);
            plot.step(cx);
        });
        bench.cx.run_until_parked();
    };
    assert!(close(range(&bench), 18.0, 1e-9));

    // Up to the top of the plot: more than the axis shows with headroom.
    let node = bench.node(3);
    let top = point(node.x, bench.frame().area.top() + px(4.0));
    bench.down(node, MouseButton::Left, 1, Modifiers::none());
    bench.drag(top, MouseButton::Left);
    let raised = bench.band(3).gain_db;
    assert!(raised > 17.0, "{raised}");

    // Held there, nothing moves: a scale that grew would push the gain up on its own.
    for _ in 0..5 {
        glide(&mut bench);
    }
    assert!(close(range(&bench), 18.0, 1e-9), "{}", range(&bench));
    assert!(close(bench.band(3).gain_db, raised, 1e-12));

    // Let go, and the axis makes room.
    bench.up(top, MouseButton::Left);
    glide(&mut bench);
    assert!(close(range(&bench), 24.0, 1e-9), "{}", range(&bench));
    assert!(close(bench.band(3).gain_db, raised, 1e-12));
    bench.undo();
    assert!(!bench.can_undo());
}

#[gpui::test]
fn a_band_is_not_removed_while_the_pointer_holds_a_node(cx: &mut TestAppContext) {
    let mut bench = page(cx, Session::sample());
    let before = bench.bands();
    let node = bench.node(1);
    for (button, release) in [
        (MouseButton::Left, MouseButton::Left),
        (MouseButton::Right, MouseButton::Right),
    ] {
        bench.down(node, button, 1, Modifiers::none());
        // Already before the pointer has moved, and on every way to remove a band.
        press(bench.cx, "delete");
        bench.drag(node + offset(0.0, -30.0), button);
        press(bench.cx, "delete");
        press(bench.cx, "backspace");
        click(bench.cx, "band-remove");
        assert_eq!(bench.bands().len(), before.len());
        bench.drag(node, button);
        bench.up(node, release);
        assert_eq!(bench.gesture(), Gesture::Idle);
    }
    let after = bench.bands();
    assert_eq!((&after[0], &after[2..]), (&before[0], &before[2..]));

    press(bench.cx, "delete");
    assert_eq!(bench.bands().len(), before.len() - 1);
}

#[gpui::test]
fn a_drag_stays_on_its_band_and_ends_with_it(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let remove = |bench: &mut Bench, index| {
        bench.cx.update(|_, cx| {
            bench
                .app
                .update(cx, |session| session.model.remove_band(index));
        });
        bench.cx.run_until_parked();
    };
    let before = bench.bands();
    let node = bench.node(2);
    bench.down(node, MouseButton::Left, 1, Modifiers::none());
    bench.drag(node + offset(30.0, -20.0), MouseButton::Left);

    // Another program removes a band before it: the drag goes along to its new place.
    remove(&mut bench, 0);
    bench.drag(node + offset(40.0, -30.0), MouseButton::Left);
    let bands = bench.bands();
    assert_eq!(bands[0], before[1]);
    assert!(bands[1].freq > before[2].freq);
    assert_eq!(bands[2..], before[3..]);

    // And then its own band.
    remove(&mut bench, 1);
    assert_eq!(bench.gesture(), Gesture::Idle);
    bench.drag(node + offset(60.0, -60.0), MouseButton::Left);
    bench.up(node, MouseButton::Left);
    let bands = bench.bands();
    assert_eq!(bands[0], before[1]);
    assert_eq!(bands[1..], before[3..]);
}

#[gpui::test]
fn a_double_click_that_starts_on_a_control_adds_no_band(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    // In a low window the zoom readout lies on the plot.
    bench.cx.simulate_resize(size(px(1400.0), px(500.0)));
    bench.cx.run_until_parked();
    let before = bench.bands();
    let middle = bench.frame().at((log_freq(1000.0), 0.0));
    bench.wheel(middle, 3.0);
    let reset = bounds(bench.cx, "graph-zoom-reset").center();
    bench.double_click(reset, MouseButton::Left, Modifiers::none());
    assert_eq!(bench.view(), ViewRange::FULL);
    assert!(!shown(bench.cx, "graph-zoom"));
    assert_eq!(bench.bands(), before);

    // On the bare plot the same spot takes one.
    bench.double_click(reset, MouseButton::Left, Modifiers::none());
    assert_eq!(bench.bands().len(), before.len() + 1);
}

/// Eight channels with a reference: a legend of eleven rows.
fn surround() -> Session {
    many_channels(8)
}

fn many_channels(channels: usize) -> Session {
    let mut session = Session::sample();
    session.connect(DaemonState {
        channels,
        channel_layout: resonance_ipc::default_channel_layout(channels),
        ..demo::state()
    });
    session.set_mode(UiMode::Advanced);
    session.reference_mut().apply_demo();
    session
}

fn resize(bench: &mut Bench, width: f32, height: f32) {
    bench.cx.simulate_resize(size(px(width), px(height)));
    bench.cx.run_until_parked();
}

fn hides_measured(bench: &Bench) -> bool {
    let measured = SeriesKey::Measured;
    bench
        .cx
        .read(|cx| bench.app.read(cx).reference().is_series_hidden(measured))
}

#[gpui::test]
fn a_long_legend_scrolls_inside_the_plot(cx: &mut TestAppContext) {
    // Sixteen channels: more rows than the plot of this window is high.
    let mut bench = page(cx, many_channels(16));
    resize(&mut bench, 1400.0, 560.0);
    let plot = bounds(bench.cx, "graph-plot");
    let legend = bounds(bench.cx, "graph-legend");
    assert!(
        legend.top() >= plot.top() && legend.bottom() <= plot.bottom(),
        "{legend:?} {plot:?}"
    );

    // The last row is out of view, comes into it with the wheel, and its eye works.
    let last = bounds(bench.cx, "legend-18");
    assert!(last.bottom() > legend.bottom(), "{last:?} {legend:?}");
    for _ in 0..10 {
        bench.wheel(legend.center(), -3.0);
    }
    bench.cx.run_until_parked();
    assert_eq!(bench.view(), ViewRange::FULL);
    let last = bounds(bench.cx, "legend-18");
    assert!(
        last.top() >= legend.top() && last.bottom() <= legend.bottom(),
        "{last:?} {legend:?}"
    );
    click(bench.cx, "legend-18");
    assert!(hides_measured(&bench));
}

#[gpui::test]
fn a_small_plot_has_its_legend_behind_a_button(cx: &mut TestAppContext) {
    let mut bench = bench(cx, surround());
    // Low, then high enough but too narrow for a strip of this many rows.
    for (width, height) in [(1400.0, 500.0), (900.0, 700.0)] {
        resize(&mut bench, width, height);
        assert!(!shown(bench.cx, "graph-legend"));
        let button = bounds(bench.cx, "graph-legend-open");
        assert!(button.size.width < px(40.0) && button.size.height < px(40.0));

        // It stays open for more than one eye, and Escape closes it.
        click(bench.cx, "graph-legend-open");
        bench.cx.run_until_parked();
        click(bench.cx, "legend-10");
        assert!(hides_measured(&bench));
        click(bench.cx, "legend-10");
        assert!(!hides_measured(&bench));
        press(bench.cx, "escape");
        bench.cx.run_until_parked();
        assert!(!shown(bench.cx, "graph-legend"));
    }
    resize(&mut bench, 1400.0, 900.0);
    assert!(shown(bench.cx, "graph-legend") && !shown(bench.cx, "graph-legend-open"));
}

#[gpui::test]
fn the_bounds_go_with_the_target(cx: &mut TestAppContext) {
    let mut session = Session::sample();
    session.reference_mut().apply_demo();
    let bench = bench(cx, session);
    let shown = |bench: &Bench| bench.plot.read_with(bench.cx, Plot::shows_bounds);
    assert!(shown(&bench));
    for key in [SeriesKey::Target, SeriesKey::Bounds] {
        for visible in [false, true] {
            bench.cx.update(|_, cx| {
                bench
                    .app
                    .update(cx, |session| session.reference_mut().toggle_series(key));
            });
            assert_eq!(shown(&bench), visible, "{key:?}");
        }
    }
}

#[gpui::test]
fn the_line_under_the_plot_names_the_band_under_the_pointer(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    // At rest it tells what the pointer can do, whatever band is selected.
    assert_eq!(bench.selected(), Some(0));
    assert!(shown(bench.cx, "graph-readout") && !shown(bench.cx, "graph-band-values"));

    let node = bench.node(2);
    bench.cx.simulate_mouse_move(node, None, Modifiers::none());
    let (line, values) = (
        bounds(bench.cx, "graph-readout"),
        bounds(bench.cx, "graph-band-values"),
    );
    assert!(holds(line, values), "{line:?} {values:?}");
    // It starts the line: the hint it replaces was on the left as well.
    assert!(values.left() - line.left() < px(20.0));

    // It stays while the node is held, also where the pointer is not on it any more.
    bench.down(node, MouseButton::Left, 1, Modifiers::none());
    bench.drag(node + offset(80.0, -40.0), MouseButton::Left);
    assert!(shown(bench.cx, "graph-band-values"));
    bench.up(node + offset(80.0, -40.0), MouseButton::Left);
    bench
        .cx
        .simulate_mouse_move(node + offset(0.0, 90.0), None, Modifiers::none());
    assert!(!shown(bench.cx, "graph-band-values"));
}

#[gpui::test]
fn the_zoom_readout_ends_the_line_under_the_plot(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let middle = bench.frame().at((log_freq(1000.0), 0.0));
    bench.wheel(middle, 3.0);
    let (line, zoom, plot) = (
        bounds(bench.cx, "graph-readout"),
        bounds(bench.cx, "graph-zoom"),
        bounds(bench.cx, "graph-plot"),
    );
    assert!(holds(line, zoom), "{line:?} {zoom:?}");
    assert!(zoom.top() >= plot.bottom());
    assert!(zoom.center().x > line.center().x);
}

#[gpui::test]
fn a_low_window_gives_the_line_under_the_plot_to_the_curve(cx: &mut TestAppContext) {
    let mut bench = bench(cx, Session::sample());
    let tall = bench.frame().area;
    resize(&mut bench, 1400.0, 500.0);
    // Nothing under the plot, nothing on it, and no strip of region names over it.
    assert!(!shown(bench.cx, "graph-readout") && !shown(bench.cx, "graph-tour"));
    let plot = bounds(bench.cx, "graph-plot");
    assert_eq!(bench.frame().area.top(), plot.top());
    assert!(tall.top() > bounds(bench.cx, "equalize-graph").top());
    let border = bench.cx.read(|cx| cx.theme().size.border);
    assert_eq!(
        plot.bottom() + border,
        bounds(bench.cx, "equalize-graph").bottom()
    );

    // The band under the pointer is named on the plot's lower edge.
    let node = bench.node(2);
    bench.cx.simulate_mouse_move(node, None, Modifiers::none());
    let values = bounds(bench.cx, "graph-readout");
    assert!(holds(plot, values), "{plot:?} {values:?}");
    assert!(values.top() > plot.center().y);
    bench
        .cx
        .simulate_mouse_move(node + offset(0.0, -60.0), None, Modifiers::none());
    assert!(!shown(bench.cx, "graph-readout"));

    // And so is the zoom.
    bench.wheel(bench.frame().at((log_freq(1000.0), 0.0)), 3.0);
    let zoom = bounds(bench.cx, "graph-zoom");
    assert!(holds(plot, zoom), "{plot:?} {zoom:?}");
}

#[gpui::test]
fn the_way_into_the_tour_goes_once_it_was_seen(cx: &mut TestAppContext) {
    let bench = bench(cx, Session::sample());
    let (line, tour) = (
        bounds(bench.cx, "graph-readout"),
        bounds(bench.cx, "graph-tour"),
    );
    // In the line under the plot, not on the curve.
    assert!(holds(line, tour), "{line:?} {tour:?}");
    bench.cx.update(|_, cx| {
        bench.app.update(cx, |session| {
            session.model.update_prefs(|prefs| prefs.tour_seen = true);
        });
    });
    bench.cx.run_until_parked();
    assert!(!shown(bench.cx, "graph-tour"));
}

#[test]
fn the_hint_line_tells_how_to_add_a_band() {
    assert!(HINT.starts_with("Double-click to add a band"));
}
