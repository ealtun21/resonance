//! The response graph of the Equalize page: the curves over a log frequency axis and an
//! auto-ranging dB axis, the band nodes with their gestures, the legend and the zoom.
//!
//! Three views, so that a meter frame costs next to nothing: [`Graph`] lays the parts out,
//! [`Spectrum`] repaints with every meter frame, and [`Plot`], which draws and handles
//! everything else, is replayed from its last frame until something changes.

use std::time::{Duration, Instant};

use gpui::{
    App, BorderStyle, Bounds, ContentMask, Context, Corners, CursorStyle, DispatchPhase, Div,
    ElementId, Entity, FocusHandle, Font, Global, Hitbox, HitboxBehavior, Hsla, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Path, PathBuilder,
    Pixels, Point, Render, Role, ScrollEvent, ShapedLine, SharedString, Stateful, StyleRefinement,
    Task, TextAlign, TextRun, Toggled, WeakEntity, Window, canvas, div, fill, font, point,
    prelude::*, quad, size,
};
use resonance_ipc::{BandState, BandType, DaemonState};

use crate::app::AppHandle;
use crate::curve::{
    CurvePoint, DbAxis, PICK_RADIUS_PX, PlotAxes, PlotSize, Response, SpectrumBar,
    SpectrumEnvelope, TONAL_REGIONS, UnitPos, ViewRange, freq_ticks, log_freq, nearest_band,
    node_position, peak_deviation, uses_gain,
};
use crate::icons::{Icon, icon};
use crate::kit::{self, Align, Button, IconButton, Popover, ScrollArea};
use crate::model::actions::{Axis, GAIN_DB, Q, Switch};
use crate::model::event::Changes;
use crate::model::format;
use crate::model::labels::{self, AdvancedFeature};
use crate::model::prefs::{Page, UiMode};
use crate::model::reference::{BoundsPoint, Channels, EqInput, Overlay, SeriesKey};
use crate::model::session::Session;
use crate::pages::{HeightClass, WidthClass, WindowClass};
use crate::theme::{
    ActiveTheme, ControlSize, TextRole, TextSpec, TextStyleExt, Tint, Tokens, lerp_color,
};

use super::tour::Tour;

/// Points per reference curve over the visible range.
const POINTS: usize = 240;
/// The EQ's own curves have sharper turns: a point every few pixels keeps them round.
const EQ_POINTS: usize = 480;
/// A step long enough to put the dB axis on its stop without a glide.
const SNAP: Duration = Duration::from_secs(10);
/// Q change per pixel of a right-drag; up narrows.
const Q_PER_PX: f64 = 0.015;
/// Q of a band added by a double-click.
const NEW_BAND_Q: f64 = 1.4;
/// The selected node takes a press when it is this close to being the nearest one.
const TIE_SLACK_PX: f64 = 2.0;
/// Progress of the normalised view from which the "target" tag shows.
const TARGET_TAG_FROM: f64 = 0.02;
/// Most legend rows that fit side by side over a narrow plot.
const STRIP_ROWS: usize = 5;
/// Meter frames stop in silence: the bars then fall on their own at this pace.
const FALL_STEP: Duration = Duration::from_millis(40);
/// A bar this close to its level has arrived.
const SETTLED: f32 = 0.004;

const HINT: &str = "Double-click to add a band · drag to move · right-drag for Q · scroll to zoom · \
                    double-right-click to lock";
const NO_BAND_HINT: &str = "Double-click the graph to add a band";

// ── Geometry ───────────────────────────────────────────────────────────────

/// Height of the strip under the plot rectangle that holds the frequency labels.
fn foot(t: &Tokens) -> Pixels {
    t.space.s16 + t.space.s6
}

/// Height of the strip over the plot rectangle that holds the region words. A low window has
/// no room for them.
fn head(height: HeightClass, t: &Tokens) -> Pixels {
    match height {
        HeightClass::Low => Pixels::ZERO,
        HeightClass::Regular | HeightClass::Tall => t.space.s16 + t.space.s4,
    }
}

/// The rectangle the dB range spans: the region words go above it, the frequency labels
/// below.
fn plot_area(bounds: Bounds<Pixels>, height: HeightClass, t: &Tokens) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(bounds.left(), bounds.top() + head(height, t)),
        point(bounds.right(), bounds.bottom() - foot(t)),
    )
}

/// Where the plot is free of the dB labels, which have the left edge to themselves.
fn gutter(bounds: Bounds<Pixels>, t: &Tokens) -> Pixels {
    bounds.left() + t.space.s16 * 2.0
}

/// The ends of the guide through a locked node. It stays inside the labels: the region words
/// above the plot, the frequencies below it, the dB at the left.
fn lock_guide(
    held: Axis,
    node: Point<Pixels>,
    area: Bounds<Pixels>,
    t: &Tokens,
) -> (Point<Pixels>, Point<Pixels>) {
    let inset = t.space.s2;
    match held {
        Axis::Frequency => (
            point(node.x, area.top() + inset),
            point(node.x, area.bottom() - inset),
        ),
        Axis::Gain => (
            point(gutter(area, t), node.y),
            point(area.right() - inset, node.y),
        ),
    }
}

fn float(pixels: Pixels) -> f64 {
    f64::from(f32::from(pixels))
}

/// The plot rectangle with its axes: maps values to window pixels and back.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    area: Bounds<Pixels>,
    axes: PlotAxes,
}

impl Frame {
    fn size(&self) -> PlotSize {
        PlotSize {
            width: float(self.area.size.width),
            height: float(self.area.size.height),
        }
    }

    fn unit(&self, at: Point<Pixels>) -> UnitPos {
        UnitPos {
            x: f64::from((at.x - self.area.left()) / self.area.size.width),
            y: f64::from((at.y - self.area.top()) / self.area.size.height),
        }
    }

    fn x(&self, log_f: f64) -> Pixels {
        self.area.left() + self.area.size.width * self.axes.x_of(log_f) as f32
    }

    fn y(&self, db: f64) -> Pixels {
        self.area.top() + self.area.size.height * self.axes.y_of(db) as f32
    }

    fn at(&self, (log_f, db): CurvePoint) -> Point<Pixels> {
        point(self.x(log_f), self.y(db))
    }

    fn node(&self, band: &BandState) -> Point<Pixels> {
        self.at(node_position(band))
    }

    /// Frequency and gain at a pixel, inside the edit limits.
    fn value_at(&self, at: Point<Pixels>) -> (f64, f64) {
        let at = self.unit(at);
        let gain = self.axes.db_of(at.y);
        (
            self.axes.freq_of(at.x),
            gain.clamp(*GAIN_DB.start(), *GAIN_DB.end()),
        )
    }
}

// ── Picking and gesture maths ──────────────────────────────────────────────

fn node_distance(band: &BandState, axes: &PlotAxes, size: PlotSize, pointer: UnitPos) -> f64 {
    let (log_f, gain) = node_position(band);
    let dx = (axes.x_of(log_f) - pointer.x) * size.width;
    let dy = (axes.y_of(gain) - pointer.y) * size.height;
    dx.hypot(dy)
}

/// The node a press at `pointer` takes: the nearest one in reach, or the selected one when
/// it is as near, so that the band being worked on is not lost under a neighbour.
fn pick(
    bands: &[BandState],
    selected: Option<usize>,
    axes: &PlotAxes,
    size: PlotSize,
    pointer: UnitPos,
) -> Option<usize> {
    let nearest = nearest_band(bands, axes, size, pointer)?;
    let distance = |index: usize| {
        bands
            .get(index)
            .filter(|band| band.enabled)
            .map(|band| node_distance(band, axes, size, pointer))
    };
    let reach = distance(nearest)? + TIE_SLACK_PX;
    selected
        .filter(|&index| distance(index).is_some_and(|d| d <= reach && d < PICK_RADIUS_PX))
        .or(Some(nearest))
}

/// Q after a right-drag of `dy` pixels (down is positive) that started at `start_q`.
fn dragged_q(start_q: f64, dy: f64) -> f64 {
    (start_q * (-dy * Q_PER_PX).exp()).clamp(*Q.start(), *Q.end())
}

/// Where the band that was `before[index]` is in `now`, if it is still there. Bands have no
/// name of their own: it is the one with the same values, or the only one that changed.
fn follow_band(before: &[BandState], index: usize, now: &[BandState]) -> Option<usize> {
    let band = before.get(index)?;
    let others_stayed = before.len() == now.len()
        && before
            .iter()
            .zip(now)
            .enumerate()
            .all(|(at, (old, new))| at == index || old == new);
    if others_stayed || now.get(index) == Some(band) {
        return Some(index);
    }
    now.iter().position(|other| other == band)
}

/// Whether the pointer has travelled far enough from the press to mean a drag.
fn left_slop(from: Point<Pixels>, to: Point<Pixels>, slop: Pixels) -> bool {
    float(to.x - from.x).hypot(float(to.y - from.y)) >= float(slop)
}

/// A drag edits only once the pointer has left the slop, so a click changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragPhase {
    Armed,
    Editing,
}

/// The pointer gesture under way. Values come from the state at the press plus the whole
/// pointer travel, never from the previous move.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Gesture {
    Idle,
    /// Left-drag of a node. `grab` is the pointer's offset from the node at the press.
    Move {
        band: usize,
        grab: Point<Pixels>,
        pressed_at: Point<Pixels>,
        pointer: Point<Pixels>,
        phase: DragPhase,
    },
    /// Right-drag of a node: Q from the vertical travel.
    Width {
        band: usize,
        start_q: f64,
        pressed_at: Point<Pixels>,
        phase: DragPhase,
    },
    /// Shift-drag: the frequency range to zoom to, in log10 Hz.
    Range {
        from: f64,
        to: f64,
    },
}

// ── Curves ─────────────────────────────────────────────────────────────────

/// A drawn line; the legend shows and hides them by this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The response of all enabled bands.
    Eq,
    /// A reference curve, or the response of one channel.
    Series(SeriesKey),
}

fn line_color(line: Line, t: &Tokens) -> Hsla {
    match line {
        Line::Eq | Line::Series(SeriesKey::Bounds) => t.accent,
        Line::Series(SeriesKey::Result) => t.highlight,
        Line::Series(SeriesKey::ChannelResult(c) | SeriesKey::Channel(c)) => t.channel_color(c),
        Line::Series(SeriesKey::Target) => t.accent_ramp.s200,
        Line::Series(SeriesKey::Measured) => t.neutral.s500,
    }
}

/// Stroke width and dash of a line.
const fn line_stroke(line: Line, t: &Tokens) -> (Pixels, Option<[Pixels; 2]>) {
    match line {
        Line::Series(SeriesKey::Target) => (t.size.curve_thin, Some(t.size.curve_dash)),
        Line::Series(SeriesKey::Measured) => (t.size.curve_thin, None),
        Line::Eq
        | Line::Series(
            SeriesKey::Result
            | SeriesKey::ChannelResult(_)
            | SeriesKey::Channel(_)
            | SeriesKey::Bounds,
        ) => (t.size.curve, None),
    }
}

/// Everything drawn from the model, computed once per change.
#[derive(Debug, Default)]
struct Curves {
    /// In paint order.
    lines: Vec<(Line, Vec<CurvePoint>)>,
    bounds: Vec<BoundsPoint>,
    target_opacity: f64,
    /// Progress of the normalised view while a target is shown, for the "target" tag.
    normalised: f64,
    legend: Vec<(Line, SharedString)>,
    /// Largest deviation, for the dB axis.
    peak: f64,
}

fn curves(session: &Session, view: ViewRange) -> Curves {
    let Some(state) = session.model.state() else {
        return Curves::default();
    };
    let mut out = curves_of(session, state, &state.bands, view);
    // A stop band has no floor to show: the axis fits what the bands with a gain do, and
    // whatever rises above that. The slope of a filter runs off the bottom.
    let (shaping, filters): (Vec<_>, Vec<_>) = state
        .bands
        .iter()
        .cloned()
        .partition(|band| uses_gain(band.band_type));
    if filters.iter().any(|band| band.enabled) {
        let points = out.lines.iter().flat_map(|(_, points)| points);
        let top = points.map(|&(_, db)| db).fold(0.0, f64::max);
        out.peak = curves_of(session, state, &shaping, view).peak.max(top);
    }
    out
}

/// The curves with `bands` in place of those of `state`.
fn curves_of(
    session: &Session,
    state: &DaemonState,
    bands: &[BandState],
    view: ViewRange,
) -> Curves {
    let model = &session.model;
    let sample_rate = state.sample_rate;
    let channels = if model.shows(AdvancedFeature::Channels) {
        Channels::PerChannel {
            count: state.channels,
            labels: &state.channel_layout,
        }
    } else {
        Channels::Combined
    };
    let reference = session.reference();
    let combined = Response::of(bands, sample_rate).trace(view, EQ_POINTS);
    let overlay = reference.overlay(
        &EqInput {
            bands,
            sample_rate,
            channels,
        },
        view,
        POINTS,
    );
    let overlay_peak = overlay.as_ref().map_or(0.0, Overlay::peak_db);
    let mut out = Curves {
        peak: peak_deviation(&combined, bands, overlay_peak),
        legend: reference
            .legend(channels)
            .into_iter()
            .map(|row| (Line::Series(row.key), row.label.into()))
            .collect(),
        ..Curves::default()
    };
    match (overlay, channels) {
        (Some(overlay), _) => {
            out.target_opacity = overlay.target_opacity;
            if overlay.target.is_some() {
                out.normalised = reference.morph();
            }
            out.bounds = overlay.bounds;
            let series = |key, points| (Line::Series(key), points);
            out.lines
                .extend(overlay.target.map(|p| series(SeriesKey::Target, p)));
            out.lines
                .extend(overlay.measured.map(|p| series(SeriesKey::Measured, p)));
            out.lines.extend(
                overlay
                    .results
                    .into_iter()
                    .rev()
                    .map(|(key, p)| series(key, p)),
            );
            // With one result the EQ itself stays in view, as its nodes do.
            if channels == Channels::Combined {
                out.lines.push((Line::Eq, combined));
                out.legend.push((Line::Eq, "EQ".into()));
            }
        }
        (None, Channels::Combined) => out.lines.push((Line::Eq, combined)),
        (None, Channels::PerChannel { count, .. }) => {
            // The first channel, in the accent, goes on top: a curve they share is drawn in it.
            for channel in (0..count).rev() {
                let points =
                    Response::of_channel(bands, channel, sample_rate).trace(view, EQ_POINTS);
                out.peak = out.peak.max(peak_deviation(&points, &[], 0.0));
                out.lines
                    .push((Line::Series(SeriesKey::Channel(channel)), points));
            }
        }
    }
    out
}

fn stroke(
    points: &[CurvePoint],
    frame: &Frame,
    width: Pixels,
    dash: Option<[Pixels; 2]>,
) -> Option<Path> {
    let (first, rest) = points.split_first().filter(|(_, rest)| !rest.is_empty())?;
    let mut path = PathBuilder::stroke(width);
    if let Some(dash) = dash {
        path = path.dash_array(&dash);
    }
    path.move_to(frame.at(*first));
    for point in rest {
        path.line_to(frame.at(*point));
    }
    path.build().ok()
}

/// The filled band between the low and the high edge of the bounds.
fn ribbon(bounds: &[BoundsPoint], frame: &Frame) -> Option<Path> {
    let (first, rest) = bounds.split_first().filter(|(_, rest)| !rest.is_empty())?;
    let mut path = PathBuilder::fill();
    path.move_to(point(frame.x(first.log_f), frame.y(first.high_db)));
    for b in rest {
        path.line_to(point(frame.x(b.log_f), frame.y(b.high_db)));
    }
    for b in bounds.iter().rev() {
        path.line_to(point(frame.x(b.log_f), frame.y(b.low_db)));
    }
    path.close();
    path.build().ok()
}

/// The paths of the last paint: built again only when the curves, the axes or the
/// rectangle change.
#[derive(Default)]
struct Drawn {
    key: Option<(u64, Frame)>,
    ribbon: Option<Path>,
    lines: Vec<(Line, Path)>,
    #[cfg(test)]
    paints: usize,
    #[cfg(test)]
    builds: usize,
}

impl Drawn {
    fn update(&mut self, revision: u64, frame: &Frame, curves: &Curves, t: &Tokens) {
        #[cfg(test)]
        {
            self.paints += 1;
        }
        let key = Some((revision, *frame));
        if self.key == key {
            return;
        }
        self.key = key;
        self.ribbon = ribbon(&curves.bounds, frame);
        self.lines = curves
            .lines
            .iter()
            .filter_map(|(line, points)| {
                let (width, dash) = line_stroke(*line, t);
                stroke(points, frame, width, dash).map(|path| (*line, path))
            })
            .collect();
        #[cfg(test)]
        {
            self.builds += 1;
        }
    }
}

// ── Text in the canvas ─────────────────────────────────────────────────────

/// One line of text ready to paint, unstretched.
fn shape(
    text: impl Into<SharedString>,
    spec: TextSpec,
    color: Hsla,
    window: &Window,
) -> ShapedLine {
    let text = text.into();
    let run = TextRun {
        len: text.len(),
        font: Font {
            weight: spec.weight,
            ..font(spec.family.name())
        },
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, spec.size, &[run], None)
}

fn line_height(spec: TextSpec) -> Pixels {
    spec.size * spec.line_height
}

fn paint_text(
    line: &ShapedLine,
    origin: Point<Pixels>,
    spec: TextSpec,
    window: &mut Window,
    cx: &mut App,
) {
    let painted = line.paint(origin, line_height(spec), TextAlign::Left, None, window, cx);
    if let Err(error) = painted {
        log::warn!("graph label not drawn: {error}");
    }
}

// ── Background layers ──────────────────────────────────────────────────────

/// Where each region's name starts, or `None` when it does not fit. A region is `(left,
/// right, name width)`. The widest regions are placed first; a name may reach past its region
/// while its middle stays inside, and never comes within `gap` of another.
fn place_names(
    regions: &[(Pixels, Pixels, Pixels)],
    (min, max): (Pixels, Pixels),
    gap: Pixels,
) -> Vec<Option<Pixels>> {
    let mut order: Vec<_> = regions.iter().enumerate().collect();
    order.sort_by(|(_, a), (_, b)| f32::from(b.1 - b.0).total_cmp(&f32::from(a.1 - a.0)));
    let mut placed: Vec<Option<Pixels>> = vec![None; regions.len()];
    for (index, &(left, right, width)) in order {
        let middle = (left + right) / 2.0;
        let (mut from, mut to) = (min, max);
        for (&other, &(a, b, taken)) in placed.iter().zip(regions) {
            let Some(at) = other else { continue };
            if (a + b) / 2.0 < middle {
                from = from.max(at + taken + gap);
            } else {
                to = to.min(at - gap);
            }
        }
        if to - from < width {
            continue;
        }
        let at = (middle - width / 2.0).max(from).min(to - width);
        if (left..=right).contains(&(at + width / 2.0))
            && let Some(slot) = placed.get_mut(index)
        {
            *slot = Some(at);
        }
    }
    placed
}

/// The least space between two region names: closer, they read as one phrase.
const fn name_gap(t: &Tokens) -> Pixels {
    t.space.s12
}

/// Every other tonal region shaded, with its name where it fits.
fn paint_regions(
    bounds: Bounds<Pixels>,
    frame: &Frame,
    height: HeightClass,
    t: &Tokens,
    window: &mut Window,
    cx: &mut App,
) {
    // Words, so not in the face of the figures.
    let spec = t.role(TextRole::Tag);
    let gutter = gutter(bounds, t);
    let mut names = Vec::new();
    let mut regions = Vec::new();
    for (index, region) in TONAL_REGIONS.iter().enumerate() {
        let left = frame.x(log_freq(region.lo_hz)).max(bounds.left());
        let right = frame.x(log_freq(region.hi_hz)).min(bounds.right());
        if right <= left {
            continue;
        }
        if index % 2 == 1 {
            let band =
                Bounds::from_corners(point(left, bounds.top()), point(right, bounds.bottom()));
            window.paint_quad(fill(band, Tint::Spectrum.of(t.neutral.s500)));
        }
        let name = shape(region.label, spec, t.text_muted, window);
        regions.push((left.max(gutter), right, name.width()));
        names.push(name);
    }
    if head(height, t) == Pixels::ZERO {
        return;
    }
    let places = place_names(&regions, (gutter, bounds.right()), name_gap(t));
    for (name, x) in names.iter().zip(places) {
        if let Some(x) = x {
            paint_text(name, point(x, bounds.top() + t.space.s4), spec, window, cx);
        }
    }
}

fn paint_grid(
    bounds: Bounds<Pixels>,
    frame: &Frame,
    axis: &DbAxis,
    t: &Tokens,
    window: &mut Window,
    cx: &mut App,
) {
    let spec = t.role(TextRole::MonoAxis);
    let thin = t.size.border;
    // Frequency lines run from under the region words to where their labels start.
    let (top, bottom) = (frame.area.top(), frame.area.bottom() + t.space.s4);
    let mut free_from = bounds.left();
    for (log_f, text) in freq_ticks(frame.axes.view) {
        let x = frame.x(log_f).round().min(bounds.right() - thin);
        window.paint_quad(fill(
            Bounds::new(point(x, top), size(thin, bottom - top)),
            t.border,
        ));
        let label = shape(text, spec, t.text_muted, window);
        let left = (x - label.width() / 2.0)
            .min(bounds.right() - t.space.s4 - label.width())
            .max(bounds.left() + t.space.s4);
        // A label that would touch the one before it is left out.
        if left >= free_from {
            paint_text(&label, point(left, bottom), spec, window, cx);
            free_from = left + label.width() + t.space.s8;
        }
    }
    for db in axis.grid_lines() {
        let zero = db.abs() < f64::EPSILON;
        let y = frame.y(db).round();
        window.paint_quad(fill(
            Bounds::new(point(bounds.left(), y), size(bounds.size.width, thin)),
            if zero { t.border_strong } else { t.border },
        ));
        let text = if zero {
            "0".to_owned()
        } else {
            format::signed(db, 0)
        };
        let label = shape(text, spec, t.text_muted, window);
        // Over its line, and under it where the plot begins at the line.
        let above = y - line_height(spec) - thin;
        let at = if above < bounds.top() {
            y + thin
        } else {
            above
        };
        paint_text(
            &label,
            point(bounds.left() + t.space.s8, at),
            spec,
            window,
            cx,
        );
    }
}

// ── Nodes ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeLook {
    Plain,
    Hovered,
    /// Axis-locked but not selected.
    Locked,
    Selected,
}

fn circle(
    at: Point<Pixels>,
    diameter: Pixels,
    fill: Hsla,
    border: Pixels,
    edge: Hsla,
) -> PaintQuad {
    quad(
        Bounds::centered_at(at, size(diameter, diameter)),
        diameter / 2.0,
        fill,
        border,
        edge,
        BorderStyle::default(),
    )
}

fn paint_node(at: Point<Pixels>, look: NodeLook, t: &Tokens, window: &mut Window) {
    let clear = t.accent.alpha(0.0);
    let (small, large) = (t.size.swatch, t.space.s16);
    let halo = |around: Pixels, reach: Pixels| {
        circle(
            at,
            around + reach * 2.0,
            t.accent_tint(Tint::Halo),
            Pixels::ZERO,
            clear,
        )
    };
    match look {
        NodeLook::Plain => {
            window.paint_quad(circle(at, small, t.bg, t.size.curve_thin, t.accent));
        }
        NodeLook::Hovered => {
            window.paint_quad(halo(small, t.space.s4));
            window.paint_quad(circle(at, small, t.bg, t.size.curve_thin, t.accent));
        }
        NodeLook::Locked => {
            window.paint_quad(circle(at, large, t.bg, t.size.curve_thin, t.accent));
        }
        NodeLook::Selected => {
            window.paint_quad(halo(large, t.space.s4));
            window.paint_quad(circle(at, large, t.accent, t.size.focus_ring, t.text));
        }
    }
}

// ── Spectrum ───────────────────────────────────────────────────────────────

/// Height and level of the analyser at `log_f`, between the centres of the two columns
/// around it. `columns` tile the full range.
fn level_at(columns: &[SpectrumBar], log_f: f64) -> (f64, f32) {
    let Some(last) = columns.len().checked_sub(1) else {
        return (0.0, 0.0);
    };
    let full = ViewRange::FULL;
    let at = (log_f - full.lo()) / full.span() * columns.len() as f64 - 0.5;
    let low = (at.floor().max(0.0) as usize).min(last);
    let mix = (at - low as f64).clamp(0.0, 1.0);
    match (columns.get(low), columns.get(low + 1)) {
        (Some(a), Some(b)) => (
            a.height + (b.height - a.height) * mix,
            a.level + (b.level - a.level) * mix as f32,
        ),
        (Some(a), None) => (a.height, a.level),
        (None, _) => (0.0, 0.0),
    }
}

/// Thin bars across the plot, rising from its bottom edge.
fn paint_spectrum(
    columns: &[SpectrumBar],
    view: ViewRange,
    bounds: Bounds<Pixels>,
    t: &Tokens,
    window: &mut Window,
) {
    let count = (bounds.size.width / t.space.s16).floor() as usize;
    if columns.is_empty() || count == 0 {
        return;
    }
    let pitch = bounds.size.width / count as f32;
    let (quiet, loud) = (Tint::Spectrum.alpha(), Tint::Segment.alpha());
    let round = Corners {
        top_left: t.radius.track,
        top_right: t.radius.track,
        bottom_right: Pixels::ZERO,
        bottom_left: Pixels::ZERO,
    };
    for index in 0..count {
        let log_f = view.lo() + view.span() * (index as f64 + 0.5) / count as f64;
        let (height, level) = level_at(columns, log_f);
        let left = bounds.left() + pitch * index as f32 + t.space.s2 / 2.0;
        let bar = Bounds::from_corners(
            point(left, bounds.bottom() - bounds.size.height * height as f32),
            point(left + pitch - t.space.s2, bounds.bottom()),
        );
        let color =
            lerp_color(t.accent, t.highlight, level * 0.5).alpha(quiet + (loud - quiet) * level);
        window.paint_quad(fill(bar, color).corner_radii(round));
    }
}

/// The analyser behind the plot: the one part that repaints with every meter frame.
struct Spectrum {
    envelope: SpectrumEnvelope,
    bins: Vec<f32>,
    advanced_at: Option<Instant>,
    view: ViewRange,
    fall: Option<Task<()>>,
}

impl Spectrum {
    fn new(app: &AppHandle, cx: &mut Context<Self>) -> Self {
        cx.observe(app.meters(), |this, meters, cx| {
            this.bins.clone_from(&meters.read(cx).frame.spectrum);
            this.advance(cx);
            this.fall = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(FALL_STEP).await;
                    let Ok(true) = this.update(cx, Self::advance) else {
                        break;
                    };
                }
            }));
        })
        .detach();
        Self {
            envelope: SpectrumEnvelope::default(),
            bins: Vec::new(),
            advanced_at: None,
            view: ViewRange::FULL,
            fall: None,
        }
    }

    /// Move the bars towards the last meter frame; tells whether they have a way to go.
    fn advance(&mut self, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let dt = self
            .advanced_at
            .map_or(FALL_STEP, |at| now.duration_since(at));
        self.advanced_at = Some(now);
        self.envelope.advance(&self.bins, dt);
        cx.notify();
        self.envelope
            .bars(ViewRange::FULL)
            .zip(&self.bins)
            .any(|(bar, &bin)| (bar.level - bin.clamp(0.0, 1.0)).abs() > SETTLED)
    }
}

impl Render for Spectrum {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let columns: Vec<SpectrumBar> = self.envelope.bars(ViewRange::FULL).collect();
        let view = self.view;
        canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                paint_spectrum(&columns, view, bounds, cx.theme(), window);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

// ── Plot ───────────────────────────────────────────────────────────────────

/// Lets the views around the plot ask whether a gesture is under way on it.
struct CurrentPlot(WeakEntity<Plot>);

impl Global for CurrentPlot {}

/// Whether the pointer is in the middle of a gesture on the plot. No band may be removed then.
pub(super) fn in_gesture(cx: &App) -> bool {
    cx.try_global::<CurrentPlot>()
        .and_then(|plot| plot.0.upgrade())
        .is_some_and(|plot| plot.read(cx).gesture != Gesture::Idle)
}

/// Everything of the graph but the spectrum and the readout line.
struct Plot {
    app: AppHandle,
    spectrum: Entity<Spectrum>,
    /// Taken on a press, so that the page's keys act on the band just clicked.
    focus: FocusHandle,
    view: ViewRange,
    axis: DbAxis,
    /// Whether the axis has been put on the stop of real content yet.
    axis_placed: bool,
    /// The peak the axis keeps to while a node is moved. A scale that followed the node
    /// would move it under a still pointer, and so the scale again, up to the limit.
    held_peak: Option<f64>,
    gesture: Gesture,
    /// The bands as the running drag last saw them, to find its own after a change.
    dragged_among: Vec<BandState>,
    /// Whether the first press of the current run of clicks was on the bare plot.
    clicks_began_here: bool,
    hover: Option<usize>,
    eq_hidden: bool,
    /// The model changed since `curves` was computed.
    stale: bool,
    curves: Curves,
    revision: u64,
    drawn: Drawn,
    /// The plot rectangle of the last paint, for the pointer.
    area: Bounds<Pixels>,
    /// Where the last paint began: children placed by hand count from here.
    origin: Point<Pixels>,
    /// When the pending step of the axis glide or the morph was asked for.
    stepping: Option<Instant>,
}

impl Plot {
    fn new(
        app: AppHandle,
        spectrum: Entity<Spectrum>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        app.subscribe_in(window, cx, |this: &mut Self, changes, _, cx| {
            let shown = Changes::STATE | Changes::REFERENCE | Changes::PREFS | Changes::CONNECTION;
            if changes.intersects(shown) {
                this.keep_hold(cx);
                this.stale = true;
                cx.notify();
            }
            // The release of a drag is not heard while the graph is off the screen.
            if changes.intersects(Changes::PREFS | Changes::CONNECTION)
                && this.gesture != Gesture::Idle
                && !this.is_on_screen(cx)
            {
                this.finish(cx);
            }
        })
        .detach();
        cx.set_global(CurrentPlot(cx.weak_entity()));
        Self {
            app,
            spectrum,
            focus: cx.focus_handle(),
            view: ViewRange::FULL,
            axis: DbAxis::default(),
            axis_placed: false,
            held_peak: None,
            gesture: Gesture::Idle,
            dragged_among: Vec::new(),
            clicks_began_here: false,
            hover: None,
            eq_hidden: false,
            stale: true,
            curves: Curves::default(),
            revision: 0,
            drawn: Drawn::default(),
            area: Bounds::default(),
            origin: Point::default(),
            stepping: None,
        }
    }

    const fn frame(&self) -> Frame {
        Frame {
            area: self.area,
            axes: PlotAxes {
                view: self.view,
                db: self.axis.range(),
            },
        }
    }

    fn is_laid_out(&self) -> bool {
        self.area.size.width > Pixels::ZERO && self.area.size.height > Pixels::ZERO
    }

    fn band<'a>(&self, index: usize, cx: &'a App) -> Option<&'a BandState> {
        self.app.model(cx).state()?.bands.get(index)
    }

    fn node_at(&self, at: Point<Pixels>, cx: &App) -> Option<usize> {
        let model = self.app.model(cx);
        let frame = self.frame();
        // The reach of a node grows with the zoom: measure the plot at 100 %.
        let (scale, size) = (f64::from(cx.theme().scale), frame.size());
        let size = PlotSize {
            width: size.width / scale,
            height: size.height / scale,
        };
        pick(
            &model.state()?.bands,
            model.selected_band().map(|(index, _)| index),
            &frame.axes,
            size,
            frame.unit(at),
        )
    }

    fn is_hidden(&self, line: Line, cx: &App) -> bool {
        match line {
            Line::Eq => self.eq_hidden,
            Line::Series(key) => self.app.read(cx).reference().is_series_hidden(key),
        }
    }

    /// The bounds are drawn around the target, so they go with it.
    fn shows_bounds(&self, cx: &App) -> bool {
        [SeriesKey::Target, SeriesKey::Bounds]
            .into_iter()
            .all(|key| !self.is_hidden(Line::Series(key), cx))
    }

    fn toggle(&mut self, line: Line, cx: &mut Context<Self>) {
        match line {
            Line::Eq => {
                self.eq_hidden = !self.eq_hidden;
                cx.notify();
            }
            Line::Series(key) => self
                .app
                .update(cx, |session| session.reference_mut().toggle_series(key)),
        }
    }

    fn set_view(&mut self, view: ViewRange, cx: &mut Context<Self>) {
        if view == self.view {
            return;
        }
        self.view = view;
        self.stale = true;
        // No meter frame may come to redraw the bars: tell them now.
        self.spectrum.update(cx, |spectrum, cx| {
            spectrum.view = view;
            cx.notify();
        });
        cx.notify();
    }

    // ── Pointer ──────────────────────────────────────────────────────────

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.gesture != Gesture::Idle || !self.is_laid_out() {
            return;
        }
        // The control that took the first click may be gone by the second.
        if event.click_count > 1 && !self.clicks_began_here {
            return;
        }
        window.focus(&self.focus, cx);
        let at = event.position;
        let frame = self.frame();
        match (event.button, self.node_at(at, cx)) {
            (MouseButton::Left, _) if event.modifiers.shift => {
                let log_f = frame.axes.logf_of(frame.unit(at).x);
                self.gesture = Gesture::Range {
                    from: log_f,
                    to: log_f,
                };
            }
            (MouseButton::Left, Some(band)) => {
                let Some(node) = self.band(band, cx).map(|b| frame.node(b)) else {
                    return;
                };
                self.app
                    .update(cx, |session| session.model.select_band(band));
                self.gesture = Gesture::Move {
                    band,
                    grab: at - node,
                    pressed_at: at,
                    pointer: at,
                    phase: DragPhase::Armed,
                };
            }
            (MouseButton::Left, None) if event.click_count == 2 => {
                let (freq, gain) = frame.value_at(at);
                self.app.update(cx, |session| {
                    session
                        .model
                        .add_band(BandType::Peaking, freq, gain, NEW_BAND_Q);
                });
            }
            (MouseButton::Right, Some(band)) if event.click_count == 2 => {
                let held = if event.modifiers.shift {
                    Axis::Gain
                } else {
                    Axis::Frequency
                };
                self.app
                    .update(cx, |session| session.model.toggle_axis_lock(band, held));
            }
            (MouseButton::Right, Some(band)) => {
                let Some(start_q) = self.band(band, cx).map(|b| b.q) else {
                    return;
                };
                self.app
                    .update(cx, |session| session.model.select_band(band));
                self.gesture = Gesture::Width {
                    band,
                    start_q,
                    pressed_at: at,
                    phase: DragPhase::Armed,
                };
            }
            _ => {}
        }
        self.note_bands(cx);
        cx.notify();
    }

    fn note_bands(&mut self, cx: &App) {
        self.dragged_among = match self.app.model(cx).state() {
            Some(state) => state.bands.clone(),
            None => Vec::new(),
        };
    }

    /// After a change of the bands: the drag stays on the band it started on, wherever that
    /// is in the list now, and ends when it is gone.
    fn keep_hold(&mut self, cx: &mut Context<Self>) {
        let (Gesture::Move { band, .. } | Gesture::Width { band, .. }) = &mut self.gesture else {
            return;
        };
        let state = self.app.model(cx).state();
        match state.and_then(|state| follow_band(&self.dragged_among, *band, &state.bands)) {
            Some(index) => {
                *band = index;
                self.note_bands(cx);
            }
            None => self.finish(cx),
        }
    }

    /// `over` is the pointer position while it is on the plot and nothing covers it.
    fn pointer_moved(
        &mut self,
        event: &MouseMoveEvent,
        over: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let at = event.position;
        let slop = cx.theme().size.drag_slop;
        // The release happened where no event reaches the window.
        if self.gesture != Gesture::Idle && event.pressed_button.is_none() {
            self.finish(cx);
            return;
        }
        match self.gesture {
            Gesture::Idle => {
                let hover = over
                    .filter(|_| self.is_laid_out())
                    .and_then(|at| self.node_at(at, cx));
                if hover != self.hover {
                    self.hover = hover;
                    cx.notify();
                }
            }
            Gesture::Move {
                band,
                grab,
                pressed_at,
                phase,
                ..
            } => {
                if phase == DragPhase::Armed {
                    if !left_slop(pressed_at, at, slop) {
                        return;
                    }
                    self.app.update(cx, |session| session.model.begin_gesture());
                    self.held_peak = Some(self.curves.peak);
                }
                self.gesture = Gesture::Move {
                    band,
                    grab,
                    pressed_at,
                    pointer: at,
                    phase: DragPhase::Editing,
                };
                self.follow_pointer(cx);
            }
            Gesture::Width {
                band,
                start_q,
                pressed_at,
                phase,
            } => {
                let travel = at.y - pressed_at.y;
                if phase == DragPhase::Armed {
                    if travel.abs() < slop {
                        return;
                    }
                    self.app.update(cx, |session| session.model.begin_gesture());
                    self.gesture = Gesture::Width {
                        band,
                        start_q,
                        pressed_at,
                        phase: DragPhase::Editing,
                    };
                }
                let q = dragged_q(start_q, float(travel));
                self.app
                    .update(cx, |session| session.model.set_band_q(band, q));
                self.note_bands(cx);
            }
            Gesture::Range { from, .. } => {
                let frame = self.frame();
                let to = frame.axes.logf_of(frame.unit(at).x.clamp(0.0, 1.0));
                self.gesture = Gesture::Range { from, to };
                cx.notify();
            }
        }
    }

    /// Put the dragged band under the pointer.
    fn follow_pointer(&mut self, cx: &mut Context<Self>) {
        let Gesture::Move {
            band,
            grab,
            pointer,
            phase: DragPhase::Editing,
            ..
        } = self.gesture
        else {
            return;
        };
        let (freq, gain) = self.frame().value_at(pointer - grab);
        // A type without gain keeps the gain it has: its node sits on the 0 dB line.
        let gain = self
            .band(band, cx)
            .filter(|b| !uses_gain(b.band_type))
            .map_or(gain, |b| b.gain_db);
        self.app
            .update(cx, |session| session.model.drag_band(band, freq, gain));
        self.note_bands(cx);
    }

    fn release(&mut self, button: MouseButton, cx: &mut Context<Self>) {
        let ends = match self.gesture {
            Gesture::Idle => false,
            Gesture::Move { .. } | Gesture::Range { .. } => button == MouseButton::Left,
            Gesture::Width { .. } => button == MouseButton::Right,
        };
        if ends {
            self.finish(cx);
        }
    }

    fn is_on_screen(&self, cx: &App) -> bool {
        let session = self.app.read(cx);
        session.page() == Page::Equalize
            && session.mode() == UiMode::Advanced
            && session.model.connection().is_connected()
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.held_peak = None;
        match std::mem::replace(&mut self.gesture, Gesture::Idle) {
            Gesture::Move {
                phase: DragPhase::Editing,
                ..
            }
            | Gesture::Width {
                phase: DragPhase::Editing,
                ..
            } => self.app.update(cx, |session| session.model.end_gesture()),
            Gesture::Range { from, to } => {
                if let Some(view) = ViewRange::from_selection(from, to) {
                    self.set_view(view, cx);
                }
            }
            Gesture::Idle | Gesture::Move { .. } | Gesture::Width { .. } => {}
        }
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        if !self.is_laid_out() {
            return;
        }
        let frame = self.frame();
        // Wheel up is positive and zooms in.
        let travel = float(event.delta.pixel_delta(window.line_height()).y);
        let around = frame.axes.logf_of(frame.unit(event.position).x);
        self.set_view(self.view.zoomed_at(around, travel), cx);
    }

    fn cursor(&self) -> Option<CursorStyle> {
        match self.gesture {
            Gesture::Move { .. } => Some(CursorStyle::ClosedHand),
            Gesture::Width { .. } => Some(CursorStyle::ResizeUpDown),
            Gesture::Range { .. } => Some(CursorStyle::ResizeLeftRight),
            Gesture::Idle => self.hover.map(|_| CursorStyle::OpenHand),
        }
    }

    // ── Keeping up with the model ────────────────────────────────────────

    fn refresh(&mut self, cx: &App) {
        let session = self.app.read(cx);
        self.curves = curves(session, self.view);
        self.revision += 1;
        self.stale = false;
        if !self.axis_placed && session.model.state().is_some() {
            self.axis.advance(self.curves.peak, SNAP);
            self.axis_placed = true;
        }
    }

    /// What the dB axis has to show.
    fn axis_peak(&self) -> f64 {
        self.held_peak.unwrap_or(self.curves.peak)
    }

    /// Ask for the next step of the dB axis glide and the normalise morph while either
    /// has a way to go.
    fn keep_moving(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let moving = self.axis.is_animating() || self.app.read(cx).reference().is_morphing();
        if moving && self.stepping.is_none() {
            self.stepping = Some(Instant::now());
            cx.on_next_frame(window, |this, _, cx| this.step(cx));
        }
    }

    fn step(&mut self, cx: &mut Context<Self>) {
        let Some(asked) = self.stepping.take() else {
            return;
        };
        let dt = asked.elapsed();
        if self.app.read(cx).reference().is_morphing() {
            self.app.update(cx, |session| {
                session.reference_mut().advance_morph(dt);
            });
        }
        if self.axis.is_animating() {
            self.axis.advance(self.axis_peak(), dt);
        }
        cx.notify();
    }

    // ── Painting ─────────────────────────────────────────────────────────

    fn paint(
        &mut self,
        bounds: Bounds<Pixels>,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let height = WindowClass::of(window, cx).height;
        let frame = Frame {
            area: plot_area(bounds, height, t),
            ..self.frame()
        };
        self.drawn.update(self.revision, &frame, &self.curves, t);
        paint_regions(bounds, &frame, height, t, window, cx);
        paint_grid(bounds, &frame, &self.axis, t, window, cx);
        // The slope of a pass filter leaves the plot; the frequency labels are under it.
        let curves =
            Bounds::from_corners(bounds.origin, point(bounds.right(), frame.area.bottom()));
        window.with_content_mask(Some(ContentMask { bounds: curves }), |window| {
            self.paint_curves(t, window, cx);
        });
        if let Gesture::Range { from, to } = self.gesture {
            let picked = Bounds::from_corners(
                point(frame.x(from.min(to)), bounds.top()),
                point(frame.x(from.max(to)), bounds.bottom()),
            );
            window.paint_quad(quad(
                picked,
                Pixels::ZERO,
                Tint::Segment.of(t.highlight),
                t.size.border,
                t.highlight,
                BorderStyle::default(),
            ));
        }
        self.paint_lock_guide(bounds, &frame, t, window, cx);
        self.paint_nodes(bounds, &frame, t, window, cx);
        if self.curves.normalised > TARGET_TAG_FROM {
            let spec = t.role(TextRole::MonoAxis);
            let color = t.accent.opacity(self.curves.normalised as f32);
            let tag = shape("target", spec, color, window);
            let at = point(
                bounds.right() - t.space.s8 - tag.width(),
                frame.y(0.0) - line_height(spec) - t.space.s4,
            );
            paint_text(&tag, at, spec, window, cx);
        }
    }

    /// Whether a curve that is drawn later runs exactly over this one, as those of channels
    /// with the same bands do. Drawn as well, its soft edge would tint the one on top.
    fn is_covered(&self, line: Line, cx: &App) -> bool {
        let mut from = self.curves.lines.iter().skip_while(|(l, _)| *l != line);
        from.next().is_some_and(|(_, points)| {
            from.any(|(above, other)| other == points && !self.is_hidden(*above, cx))
        })
    }

    fn paint_curves(&self, t: &Tokens, window: &mut Window, cx: &App) {
        if let Some(ribbon) = &self.drawn.ribbon
            && self.shows_bounds(cx)
        {
            window.paint_path(ribbon.clone(), t.accent_tint(Tint::Bounds));
        }
        for (line, path) in &self.drawn.lines {
            if self.is_hidden(*line, cx) || self.is_covered(*line, cx) {
                continue;
            }
            let color = line_color(*line, t);
            let color = if *line == Line::Series(SeriesKey::Target) {
                color.opacity(self.curves.target_opacity as f32)
            } else {
                color
            };
            window.paint_path(path.clone(), color);
        }
    }

    /// A dashed line with end caps along the axis a locked band can still move on.
    fn paint_lock_guide(
        &self,
        bounds: Bounds<Pixels>,
        frame: &Frame,
        t: &Tokens,
        window: &mut Window,
        cx: &App,
    ) {
        let model = self.app.model(cx);
        let Some(lock) = model.axis_lock() else {
            return;
        };
        let Some(at) = self
            .band(lock.band, cx)
            .filter(|band| band.enabled)
            .map(|band| frame.node(band))
            .filter(|at| bounds.contains(at))
        else {
            return;
        };
        let (cap, thick) = (t.space.s10, t.size.curve);
        let (from, to) = lock_guide(lock.held, at, frame.area, t);
        let cap = match lock.held {
            Axis::Frequency => size(cap, thick),
            Axis::Gain => size(thick, cap),
        };
        let color = Tint::Outline.of(t.text);
        let mut guide = PathBuilder::stroke(thick).dash_array(&t.size.curve_dash);
        guide.move_to(from);
        guide.line_to(to);
        if let Ok(guide) = guide.build() {
            window.paint_path(guide, color);
        }
        for end in [from, to] {
            window.paint_quad(fill(Bounds::centered_at(end, cap), color));
        }
    }

    fn paint_nodes(
        &self,
        bounds: Bounds<Pixels>,
        frame: &Frame,
        t: &Tokens,
        window: &mut Window,
        cx: &App,
    ) {
        let model = self.app.model(cx);
        let Some(state) = model.state() else {
            return;
        };
        let selected = model.selected_band().map(|(index, _)| index);
        let locked = model.axis_lock().map(|lock| lock.band);
        let reach = t.space.s16 / 2.0;
        let mut nodes: Vec<(usize, Point<Pixels>)> = state
            .bands
            .iter()
            .enumerate()
            .filter(|(_, band)| band.enabled)
            .map(|(index, band)| (index, frame.node(band)))
            // A band outside a zoomed view has no node.
            .filter(|(_, at)| at.x >= bounds.left() && at.x <= bounds.right())
            .map(|(index, at)| {
                // A node on the edge stays whole.
                let x = at.x.min(bounds.right() - reach).max(bounds.left() + reach);
                let y = at.y.min(bounds.bottom() - reach).max(bounds.top() + reach);
                (index, point(x, y))
            })
            .collect();
        // The selected node goes on top.
        nodes.sort_by_key(|(index, _)| Some(*index) == selected);
        for (index, at) in nodes {
            let look = if Some(index) == selected {
                NodeLook::Selected
            } else if Some(index) == locked {
                NodeLook::Locked
            } else if Some(index) == self.hover {
                NodeLook::Hovered
            } else {
                NodeLook::Plain
            };
            paint_node(at, look, t, window);
        }
    }

    // ── Elements ─────────────────────────────────────────────────────────

    fn surface(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let plot = cx.entity();
        canvas(
            {
                let plot = plot.clone();
                move |bounds, window, cx| {
                    let height = WindowClass::of(window, cx).height;
                    let area = plot_area(bounds, height, cx.theme());
                    plot.update(cx, |this, _| {
                        (this.area, this.origin) = (area, bounds.origin);
                    });
                    window.insert_hitbox(bounds, HitboxBehavior::Normal)
                }
            },
            move |bounds, hitbox, window, cx| {
                let t = cx.theme().clone();
                let cursor = plot.update(cx, |this, cx| {
                    this.paint(bounds, &t, window, cx);
                    this.cursor()
                });
                if let Some(cursor) = cursor {
                    window.set_cursor_style(cursor, &hitbox);
                }
                listen(&plot, &hitbox, window);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The curves by name, each with an eye. Where they would take too much of the plot, one
    /// button opens them.
    fn legend(
        &self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let rows: Vec<_> = self
            .curves
            .legend
            .iter()
            .map(|(line, label)| LegendRow {
                line: *line,
                label: label.clone(),
                shown: Switch::from(!self.is_hidden(*line, cx)),
            })
            .collect();
        if rows.is_empty() {
            return None;
        }
        let plot = cx.entity();
        let class = WindowClass::of(window, cx);
        // In a narrow window a column would cover the curves: one strip along the top does not.
        let narrow = class.width == WidthClass::Compact;
        let at = div().absolute().top(t.space.s24).right(t.space.s10);
        if class.height == HeightClass::Low || narrow && rows.len() > STRIP_ROWS {
            let button =
                IconButton::new("legend-open", Icon::Eye, "Show or hide curves").bordered();
            let list = Popover::new("legend-list", button)
                .align(Align::End)
                .content(move |window, cx| {
                    let rows = legend_rows(rows, &plot, window, cx);
                    div()
                        .debug_selector(|| "graph-legend".into())
                        .flex()
                        .flex_col()
                        .p(cx.theme().space.s4)
                        .children(rows)
                });
            return Some(
                at.occlude()
                    .debug_selector(|| "graph-legend-open".into())
                    .bg(t.card)
                    .rounded(t.radius.control)
                    .child(list),
            );
        }
        let rows = div()
            .flex()
            .when(!narrow, Styled::flex_col)
            .p(t.space.s4)
            .children(legend_rows(rows, &plot, window, cx));
        let legend = div()
            .occlude()
            .debug_selector(|| "graph-legend".into())
            .flex()
            .flex_col()
            .min_h_0()
            .bg(t.card)
            .border(t.size.border)
            .border_color(t.border)
            .rounded(t.radius.control)
            .child(ScrollArea::new("legend-rows").min_h_0().child(rows));
        // As tall as the plot, so that a legend with more rows than fit scrolls.
        Some(at.bottom(foot(t)).flex().flex_col().child(legend))
    }

    /// A hover target on the node under the pointer: it carries the node's tooltip.
    fn node_tip(&self, t: &Tokens, cx: &App) -> Option<impl IntoElement + use<>> {
        let index = self.hover.filter(|_| self.gesture == Gesture::Idle)?;
        let at = self.frame().node(self.band(index, cx)?) - self.origin;
        let reach = t.space.s16;
        let target = div()
            .id(("node-tip", index))
            .debug_selector(|| "graph-node-tip".into())
            .absolute()
            .left(at.x - reach)
            .top(at.y - reach)
            .size(reach * 2.0);
        let name = format!("Band {}", index + 1);
        Some(kit::with_tooltip(target, Some(name.into()), cx))
    }

    /// The band the pointer is on or holds.
    const fn pointed(&self) -> Option<usize> {
        match self.gesture {
            Gesture::Move { band, .. } | Gesture::Width { band, .. } => Some(band),
            Gesture::Range { .. } => None,
            Gesture::Idle => self.hover,
        }
    }

    /// The visible range with a way back to the full one.
    fn zoom_readout(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<Div> {
        // Not while a range is being picked.
        if !self.view.is_zoomed() || matches!(self.gesture, Gesture::Range { .. }) {
            return None;
        }
        let (low, high) = self.view.hz();
        let reset = IconButton::new("zoom-reset", Icon::ArrowCounterClockwise, "Reset zoom")
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.set_view(ViewRange::FULL, cx)));
        Some(
            div()
                .debug_selector(|| "graph-zoom".into())
                .flex()
                .flex_none()
                .items_center()
                .gap(t.space.s6)
                .text_spec(t.role(TextRole::MonoSmall))
                .text_color(t.highlight)
                .whitespace_nowrap()
                .child(format!("{low:.0}–{high:.0} Hz"))
                .child(
                    div()
                        .debug_selector(|| "graph-zoom-reset".into())
                        .child(reset),
                ),
        )
    }

    /// What the line under the plot shows, on the plot's lower edge: a low window has no
    /// such line.
    fn afloat(&self, t: &Tokens, cx: &mut Context<Self>) -> Div {
        let note = || {
            div()
                .occlude()
                .flex()
                .flex_none()
                .items_center()
                .h(t.height.status)
                .px(t.space.s8)
                .bg(t.card)
                .border(t.size.border)
                .border_color(t.border)
                .rounded(t.radius.control)
        };
        let model = self.app.model(cx);
        let values = self
            .pointed()
            .and_then(|index| Some((index, self.band(index, cx)?, model.state()?)))
            .map(|(index, band, state)| {
                note()
                    .debug_selector(|| "graph-readout".into())
                    .min_w_0()
                    .overflow_hidden()
                    .child(band_values(index, band, state, t))
            });
        let zoom = self.zoom_readout(t, cx).map(|zoom| note().child(zoom));
        div()
            .absolute()
            // Clear of the dB labels.
            .left(t.space.s16 * 3.0)
            .right(t.space.s10)
            .bottom(foot(t) + t.space.s6)
            .flex()
            .items_center()
            .gap(t.space.s8)
            .children(values)
            .child(div().flex_1())
            .children(zoom)
    }
}

/// A band in words: its number, its type and its values.
fn band_values(index: usize, band: &BandState, state: &DaemonState, t: &Tokens) -> Div {
    let dot = || div().text_color(t.neutral.s700).child("·");
    div()
        .debug_selector(|| "graph-band-values".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(t.space.s8)
        .text_spec(t.role(TextRole::MonoValue))
        .whitespace_nowrap()
        .child(
            div()
                .text_color(t.accent)
                .child(format!("Band {}", index + 1)),
        )
        .child(dot())
        .child(band.band_type.abbrev())
        .child(dot())
        .child(format::freq(band.freq))
        .when(uses_gain(band.band_type), |row| {
            row.child(dot()).child(
                div()
                    .text_color(t.sign_color(band.gain_db))
                    .child(format::gain(band.gain_db)),
            )
        })
        .child(dot())
        .child(format!("Q {}", format::q(band.q)))
        .when(state.channels >= 2, |row| {
            let tag = labels::channel_tag(band.channels, &state.channel_layout, state.channels);
            row.child(dot())
                .child(div().text_color(t.text_muted).child(tag))
        })
        .when(!band.enabled, |row| {
            row.child(dot())
                .child(div().text_color(t.text_muted).child("bypassed"))
        })
}

struct LegendRow {
    line: Line,
    label: SharedString,
    shown: Switch,
}

fn legend_rows(
    rows: Vec<LegendRow>,
    plot: &Entity<Plot>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Stateful<Div>> {
    let t = cx.theme().clone();
    rows.into_iter()
        .enumerate()
        .map(|(row, LegendRow { line, label, shown })| {
            let id = ElementId::from(("legend", row));
            let focus = kit::focus_handle(&id, window, cx);
            let (eye, tone, toggled) = match shown {
                Switch::On => (Icon::Eye, t.neutral.s300, Toggled::True),
                Switch::Off => (Icon::EyeSlash, t.neutral.s600, Toggled::False),
            };
            let plot = plot.clone();
            div()
                .id(id)
                .track_focus(&focus)
                .debug_selector(move || format!("legend-{row}"))
                .relative()
                .flex()
                .items_center()
                .gap(t.space.s6)
                .h(t.size.slider_box)
                .px(t.space.s6)
                .rounded(t.radius.small)
                .cursor_pointer()
                .text_spec(t.role(TextRole::Legend))
                .text_color(tone)
                .whitespace_nowrap()
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_toggled(toggled)
                .hover(|s| s.bg(Tint::Active.of(t.neutral.s400)))
                .on_click(move |_, _, cx| plot.update(cx, |plot, cx| plot.toggle(line, cx)))
                .child(icon(eye).size(t.size.icon_sm).color(tone))
                .child(swatch(line, &t).when(!shown.is_on(), |s| s.opacity(t.disabled_opacity)))
                .child(label)
                .children(kit::focus_ring(&focus, t.radius.small, window, cx))
        })
        .collect()
}

/// The legend's sample of a line.
fn swatch(line: Line, t: &Tokens) -> Div {
    let color = line_color(line, t);
    let bar = |width: Pixels| {
        div()
            .flex_none()
            .w(width)
            .h(t.size.curve)
            .rounded(t.radius.track)
            .bg(color)
    };
    match line {
        Line::Series(SeriesKey::Target) => div()
            .flex()
            .flex_none()
            .gap(t.space.s4)
            .child(bar(t.space.s6))
            .child(bar(t.space.s6)),
        Line::Series(SeriesKey::Bounds) => div()
            .flex_none()
            .w(t.space.s16)
            .h(t.space.s8)
            .rounded(t.radius.track)
            .bg(Tint::Glow.of(color)),
        Line::Eq
        | Line::Series(
            SeriesKey::Result
            | SeriesKey::ChannelResult(_)
            | SeriesKey::Channel(_)
            | SeriesKey::Measured,
        ) => bar(t.space.s16),
    }
}

/// Window-level listeners, so that a drag goes on when the pointer leaves the plot. They
/// live as long as the painted frame, which is replayed while nothing changes.
fn listen(plot: &Entity<Plot>, hitbox: &Hitbox, window: &mut Window) {
    window.on_mouse_event({
        let (plot, hitbox) = (plot.clone(), hitbox.clone());
        move |event: &MouseDownEvent, phase, window, cx| {
            // In the capture phase, which also shows the presses the controls keep.
            if phase == DispatchPhase::Capture && event.click_count == 1 {
                let here = hitbox.is_hovered(window);
                plot.update(cx, |this, _| this.clicks_began_here = here);
            }
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                plot.update(cx, |this, cx| this.press(event, window, cx));
            }
        }
    });
    window.on_mouse_event({
        let (plot, hitbox) = (plot.clone(), hitbox.clone());
        move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let over = hitbox.is_hovered(window).then_some(event.position);
                plot.update(cx, |this, cx| this.pointer_moved(event, over, cx));
            }
        }
    });
    window.on_mouse_event({
        let plot = plot.clone();
        move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                plot.update(cx, |this, cx| this.release(event.button, cx));
            }
        }
    });
    window.on_mouse_event({
        let (plot, hitbox) = (plot.clone(), hitbox.clone());
        move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                plot.update(cx, |this, cx| this.wheel(event, window, cx));
                cx.stop_propagation();
            }
        }
    });
}

impl Render for Plot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stale {
            self.refresh(cx);
        }
        // Picks the stop for the content; the steps do the gliding.
        self.axis.advance(self.axis_peak(), Duration::ZERO);
        self.keep_moving(window, cx);
        let t = cx.theme().clone();
        let low = WindowClass::of(window, cx).height == HeightClass::Low;
        div()
            .debug_selector(|| "graph-plot".into())
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .child(Self::surface(cx))
            .children(self.node_tip(&t, cx))
            .children(self.legend(&t, window, cx))
            .children(low.then(|| self.afloat(&t, cx)))
    }
}

// ── Graph ──────────────────────────────────────────────────────────────────

pub(crate) struct Graph {
    app: AppHandle,
    plot: Entity<Plot>,
    spectrum: Entity<Spectrum>,
    tour: Entity<Tour>,
}

impl Graph {
    pub(crate) fn new(
        app: AppHandle,
        tour: Entity<Tour>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        app.redraw_on(Changes::STATE | Changes::PREFS | Changes::CONNECTION, cx);
        let spectrum = cx.new(|cx| Spectrum::new(&app, cx));
        let plot = cx.new(|cx| Plot::new(app.clone(), spectrum.clone(), window, cx));
        Self {
            app,
            plot,
            spectrum,
            tour,
        }
    }

    /// The way into the tour, until that was seen.
    fn tour_button(&self, cx: &App) -> Option<Div> {
        if self.app.model(cx).prefs().tour_seen {
            return None;
        }
        let tour = self.tour.clone();
        let open = Button::new("tour-open", "Learn the graph")
            .text()
            .size(ControlSize::H28)
            .icon(Icon::PlayCircle)
            .on_click(move |_, window, cx| tour.update(cx, |tour, cx| tour.open(window, cx)));
        Some(
            div()
                .flex_none()
                .debug_selector(|| "graph-tour".into())
                .child(open),
        )
    }

    /// The line under the plot: the band under the pointer in words, else what the pointer
    /// can do. The zoom and the way into the tour end it.
    fn readout(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let zoom = self.plot.update(cx, |plot, cx| plot.zoom_readout(&t, cx));
        let pointed = self.plot.read(cx).pointed();
        let model = self.app.model(cx);
        let hint = |text: &'static str, color: Hsla| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_spec(t.role(TextRole::Caption))
                .text_color(color)
                .child(text)
        };
        let locked = |band: usize| {
            let lock = model.axis_lock().filter(|lock| lock.band == band)?;
            Some(match lock.held {
                Axis::Frequency => hint("Frequency locked · drag changes gain only", t.highlight),
                Axis::Gain => hint("Gain locked · drag changes frequency only", t.highlight),
            })
        };
        let row = div()
            .debug_selector(|| "graph-readout".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(t.space.s16)
            .h(t.height.status)
            .px(t.space.s12)
            .overflow_hidden();
        let band = pointed.and_then(|index| Some((index, model.state()?.bands.get(index)?)));
        let row = match (band, model.state(), model.selected_band()) {
            (Some((index, band)), Some(state), _) => row
                .child(band_values(index, band, state, &t))
                .child(locked(index).unwrap_or_else(|| div().flex_1())),
            (_, _, Some((selected, _))) => {
                row.child(locked(selected).unwrap_or_else(|| hint(HINT, t.text_muted)))
            }
            (_, _, None) => row.child(hint(NO_BAND_HINT, t.text_muted)),
        };
        row.children(zoom).children(self.tour_button(cx))
    }
}

impl Render for Graph {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fill = StyleRefinement::default()
            .absolute()
            .top_0()
            .left_0()
            .size_full();
        // A low window gives the line under the plot to the curve.
        let low = WindowClass::of(window, cx).height == HeightClass::Low;
        let t = cx.theme().clone();
        div()
            .debug_selector(|| "equalize-graph".into())
            .size_full()
            .flex()
            .flex_col()
            .bg(t.well)
            .border(t.size.border)
            .border_color(t.border)
            .rounded(t.radius.card)
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(!low, |plot| {
                        plot.border_b(t.size.border).border_color(t.border)
                    })
                    .child(self.spectrum.clone())
                    .child(self.plot.clone().cached(fill)),
            )
            .children((!low).then(|| self.readout(cx)))
    }
}

#[cfg(test)]
mod tests;
