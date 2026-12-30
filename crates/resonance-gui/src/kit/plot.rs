//! A small read-only curve plot: the hero curve, the tone curve, previews, mini curves.

use gpui::{
    App, Bounds, Div, ElementId, Entity, Hsla, InteractiveElement, IntoElement, ParentElement,
    Path, PathBuilder, Pixels, Point, Refineable, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas, div, point,
    prelude::FluentBuilder, relative,
};

use crate::theme::{ActiveTheme, TextRole, TextStyleExt};

/// The dB range shown when the caller sets none.
const DEFAULT_RANGE_DB: (f32, f32) = (-16.0, 16.0);

/// Where the area under a curve is filled to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlotFill {
    /// Between the curve and the 0 dB line.
    ToZero,
    /// From the curve down to the bottom edge.
    ToBottom,
}

/// One curve of a [`MiniPlot`]: points `(x, dB)` with `x` from 0 at the left edge to 1 at
/// the right, in rising `x`. The caller maps frequency to `x`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Series {
    points: Vec<(f32, f32)>,
    color: Option<Hsla>,
    width: Option<Pixels>,
    dashed: bool,
    fill: Option<(PlotFill, Hsla)>,
    smooth: bool,
}

impl Series {
    /// A solid accent line of the standard width.
    pub(crate) fn new(points: impl IntoIterator<Item = (f32, f32)>) -> Self {
        Self {
            points: points
                .into_iter()
                .filter(|(x, db)| x.is_finite() && db.is_finite())
                .collect(),
            color: None,
            width: None,
            dashed: false,
            fill: None,
            smooth: false,
        }
    }

    #[must_use]
    pub(crate) const fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    #[must_use]
    pub(crate) const fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    /// The thinner dashed line of a second series.
    #[must_use]
    pub(crate) const fn dashed(mut self) -> Self {
        self.dashed = true;
        self
    }

    /// Fills the area under the curve with `color`, usually a tint of the line colour.
    #[must_use]
    pub(crate) const fn fill(mut self, to: PlotFill, color: Hsla) -> Self {
        self.fill = Some((to, color));
        self
    }

    /// Draws a smooth curve through the points: for a handful of values, such as one per
    /// tone slider. Dense data needs none.
    #[must_use]
    pub(crate) const fn smooth(mut self) -> Self {
        self.smooth = true;
        self
    }
}

/// Where a `(x, dB)` point lands in `bounds` for the dB `range` (bottom, top).
fn to_pixels((x, db): (f32, f32), range: (f32, f32), bounds: Bounds<Pixels>) -> Point<Pixels> {
    let (low, high) = range;
    let span = (high - low).max(f32::EPSILON);
    point(
        bounds.left() + bounds.size.width * x,
        bounds.top() + bounds.size.height * ((high - db) / span),
    )
}

/// The two control points of the cubic from `b` to `c` on a smooth curve through
/// `a`, `b`, `c`, `d` (Catmull-Rom).
fn controls(
    a: Point<Pixels>,
    b: Point<Pixels>,
    c: Point<Pixels>,
    d: Point<Pixels>,
) -> (Point<Pixels>, Point<Pixels>) {
    let sixth = |from: Point<Pixels>, to: Point<Pixels>| {
        point((to.x - from.x) / 6.0, (to.y - from.y) / 6.0)
    };
    (b + sixth(a, c), c - sixth(b, d))
}

/// Continues `path` from its current point `points[0]` through the rest.
fn trace(path: &mut PathBuilder, points: &[Point<Pixels>], smooth: bool) {
    let at = |index: usize| {
        points
            .get(index.min(points.len().saturating_sub(1)))
            .copied()
    };
    for index in 1..points.len() {
        let (Some(a), Some(b), Some(c), Some(d)) = (
            at(index.saturating_sub(2)),
            at(index - 1),
            at(index),
            at(index + 1),
        ) else {
            return;
        };
        if smooth {
            let (first, second) = controls(a, b, c, d);
            path.cubic_bezier_to(c, first, second);
        } else {
            path.line_to(c);
        }
    }
}

/// The built paths of one series.
#[derive(Clone)]
struct Drawn {
    fill: Option<(Path, Hsla)>,
    line: Option<(Path, Hsla)>,
}

fn draw(series: &Series, line: &Line, range: (f32, f32), bounds: Bounds<Pixels>) -> Drawn {
    let points: Vec<Point<Pixels>> = series
        .points
        .iter()
        .map(|point| to_pixels(*point, range, bounds))
        .collect();
    let (Some(first), Some(last)) = (points.first().copied(), points.last().copied()) else {
        return Drawn {
            fill: None,
            line: None,
        };
    };
    let fill = series.fill.and_then(|(to, color)| {
        let base = match to {
            PlotFill::ToZero => to_pixels((0.0, 0.0), range, bounds).y,
            PlotFill::ToBottom => bounds.bottom(),
        };
        let mut path = PathBuilder::fill();
        path.move_to(point(first.x, base));
        path.line_to(first);
        trace(&mut path, &points, series.smooth);
        path.line_to(point(last.x, base));
        path.close();
        path.build().ok().map(|path| (path, color))
    });
    let mut path = PathBuilder::stroke(line.width);
    if let Some(dash) = line.dash {
        path = path.dash_array(&dash);
    }
    path.move_to(first);
    trace(&mut path, &points, series.smooth);
    Drawn {
        fill,
        line: (points.len() > 1)
            .then(|| path.build().ok())
            .flatten()
            .map(|path| (path, line.color)),
    }
}

/// A series' line as resolved against the theme.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    color: Hsla,
    width: Pixels,
    dash: Option<[Pixels; 2]>,
}

/// Everything the paths depend on: the series as resolved, the dB range, the box.
type Inputs = (Vec<(Series, Line)>, (f32, f32), Bounds<Pixels>);

/// The paths of the last paint: rebuilt only when the data, the look or the size change.
#[derive(Default)]
struct Cache {
    key: Option<Inputs>,
    drawn: Vec<Drawn>,
    #[cfg(test)]
    builds: usize,
}

impl Cache {
    fn drawn(
        &mut self,
        series: Vec<(Series, Line)>,
        range: (f32, f32),
        bounds: Bounds<Pixels>,
    ) -> &[Drawn] {
        let key = Some((series, range, bounds));
        if self.key != key {
            self.drawn = key
                .iter()
                .flat_map(|(series, ..)| series)
                .map(|(series, line)| draw(series, line, range, bounds))
                .collect();
            self.key = key;
            #[cfg(test)]
            {
                self.builds += 1;
            }
        }
        &self.drawn
    }
}

/// A read-only plot of one or more curves over a well, with an optional 0 dB line,
/// vertical guides and words along the bottom. No interaction.
///
/// It fills the width it is given; set the height: `MiniPlot::new("hero").h(px(150.0))`.
/// Style calls override the well, such as `.border_0().rounded_none()` across a card.
#[derive(IntoElement)]
pub(crate) struct MiniPlot {
    id: ElementId,
    style: StyleRefinement,
    series: Vec<Series>,
    range: (f32, f32),
    zero_line: bool,
    guides: Vec<f32>,
    marks: Vec<(f32, SharedString)>,
    label: Option<SharedString>,
}

impl MiniPlot {
    pub(crate) fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            style: StyleRefinement::default(),
            series: Vec::new(),
            range: DEFAULT_RANGE_DB,
            zero_line: true,
            guides: Vec::new(),
            marks: Vec::new(),
            label: None,
        }
    }

    /// Adds a curve; later ones are drawn over earlier ones.
    #[must_use]
    pub(crate) fn series(mut self, series: Series) -> Self {
        self.series.push(series);
        self
    }

    /// The dB at the bottom and the top edge.
    #[must_use]
    pub(crate) const fn range_db(mut self, bottom: f32, top: f32) -> Self {
        self.range = (bottom, top);
        self
    }

    #[must_use]
    pub(crate) const fn no_zero_line(mut self) -> Self {
        self.zero_line = false;
        self
    }

    /// Vertical lines at these positions, 0 to 1 across the width.
    #[must_use]
    pub(crate) fn guides(mut self, at: impl IntoIterator<Item = f32>) -> Self {
        self.guides.extend(at);
        self
    }

    /// A small word along the bottom, centred on `x`: "bass", or a frequency.
    #[must_use]
    pub(crate) fn mark(mut self, x: f32, text: impl Into<SharedString>) -> Self {
        self.marks.push((x, text.into()));
        self
    }

    /// What the plot shows, for screen readers.
    #[must_use]
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
}

impl Styled for MiniPlot {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for MiniPlot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let cache: Entity<Cache> =
            window.use_keyed_state(self.id.clone(), cx, |_, _| Cache::default());
        let t = cx.theme();
        let range = self.range;
        let series: Vec<(Series, Line)> = self
            .series
            .into_iter()
            .map(|series| {
                let line = Line {
                    color: series.color.unwrap_or(t.accent),
                    width: series.width.unwrap_or(if series.dashed {
                        t.size.curve_thin
                    } else {
                        t.size.curve
                    }),
                    dash: series.dashed.then_some(t.size.curve_dash),
                };
                (series, line)
            })
            .collect();
        let curves = canvas(
            |_, _, _| {},
            move |bounds, (), window, cx| {
                let drawn =
                    cache.update(cx, |cache, _| cache.drawn(series, range, bounds).to_vec());
                for drawn in &drawn {
                    if let Some((path, color)) = &drawn.fill {
                        window.paint_path(path.clone(), *color);
                    }
                }
                for drawn in drawn {
                    if let Some((path, color)) = drawn.line {
                        window.paint_path(path, color);
                    }
                }
            },
        )
        .absolute()
        .size_full();
        let (low, high) = range;
        let zero = (low < 0.0 && high > 0.0 && self.zero_line).then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(relative(high / (high - low)))
                .h(t.size.border)
                .bg(t.neutral.s800)
        });
        let guides = self.guides.into_iter().map(|x| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(x))
                .w(t.size.border)
                .bg(t.neutral.s900)
        });
        let marks = self.marks.into_iter().map(|(x, text)| {
            // A zero-width box centres the word on x.
            div()
                .absolute()
                .left(relative(x))
                .bottom(t.space.s6)
                .w_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .text_spec(t.role(TextRole::Legend))
                        .whitespace_nowrap()
                        .child(text),
                )
        });
        let mut root: Div = div()
            .relative()
            .w_full()
            .overflow_hidden()
            .bg(t.well)
            .border(t.size.border)
            .border_color(t.border)
            .rounded(t.radius.control);
        root.style().refine(&self.style);
        root.id(self.id)
            .role(Role::Image)
            .when_some(self.label, StatefulInteractiveElement::aria_label)
            .children(guides)
            .children(zero)
            .child(curves)
            .children(marks)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{px, size};

    use super::*;

    fn area() -> Bounds<Pixels> {
        Bounds::new(point(px(10.0), px(20.0)), size(px(200.0), px(100.0)))
    }

    #[test]
    fn points_map_to_the_box() {
        let range = (-10.0, 10.0);
        assert_eq!(
            to_pixels((0.0, 10.0), range, area()),
            point(px(10.0), px(20.0))
        );
        assert_eq!(
            to_pixels((1.0, -10.0), range, area()),
            point(px(210.0), px(120.0))
        );
        assert_eq!(
            to_pixels((0.5, 0.0), range, area()),
            point(px(110.0), px(70.0))
        );
        // An uneven range: 0 dB sits a quarter up from the bottom.
        assert_eq!(to_pixels((0.0, 0.0), (-5.0, 15.0), area()).y, px(95.0));
        // A range of nothing does not divide by zero.
        assert!(f32::from(to_pixels((0.0, 1.0), (0.0, 0.0), area()).y).is_finite());
    }

    #[test]
    fn a_smooth_curve_leaves_a_straight_run_straight() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let (first, second) =
            controls(at(0.0, 0.0), at(30.0, 30.0), at(60.0, 60.0), at(90.0, 90.0));
        assert_eq!(first, at(40.0, 40.0));
        assert_eq!(second, at(50.0, 50.0));
        // At the first segment the missing neighbour is the end point itself.
        let (first, _) = controls(at(0.0, 0.0), at(0.0, 0.0), at(60.0, 0.0), at(120.0, 60.0));
        assert_eq!(first, at(10.0, 0.0));
    }

    #[test]
    fn bad_points_are_dropped() {
        let series = Series::new([
            (0.0, 1.0),
            (f32::NAN, 2.0),
            (0.5, f32::INFINITY),
            (1.0, 3.0),
        ]);
        assert_eq!(series.points, vec![(0.0, 1.0), (1.0, 3.0)]);
    }

    #[test]
    fn paths_are_rebuilt_only_when_something_changed() {
        let line = Line {
            color: gpui::red(),
            width: px(2.0),
            dash: None,
        };
        let series = |top: f32| vec![(Series::new([(0.0, 0.0), (1.0, top)]), line)];
        let mut cache = Cache::default();
        assert_eq!(cache.drawn(series(3.0), DEFAULT_RANGE_DB, area()).len(), 1);
        cache.drawn(series(3.0), DEFAULT_RANGE_DB, area());
        assert_eq!(cache.builds, 1);
        cache.drawn(series(4.0), DEFAULT_RANGE_DB, area());
        assert_eq!(cache.builds, 2);
        let wider = Bounds::new(area().origin, size(px(300.0), px(100.0)));
        cache.drawn(series(4.0), DEFAULT_RANGE_DB, wider);
        assert_eq!(cache.builds, 3);
        // One point is no line, and nothing to draw is not an error.
        let dot = vec![(Series::new([(0.5, 1.0)]), line)];
        assert!(
            cache
                .drawn(dot, DEFAULT_RANGE_DB, area())
                .iter()
                .all(|d| d.line.is_none())
        );
        assert!(cache.drawn(Vec::new(), DEFAULT_RANGE_DB, area()).is_empty());
    }
}
