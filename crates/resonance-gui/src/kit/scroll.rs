//! Scrolling: the scroll area and the thin themed scrollbar it shares with long lists.

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Div, ElementId, Entity, Global, Hitbox, HitboxBehavior,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, RenderOnce, ScrollDelta, ScrollEvent, ScrollHandle, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas, div, point,
    prelude::FluentBuilder, px,
};

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use crate::theme::ActiveTheme;

/// Which way a scrollbar runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bar {
    Vertical,
    Horizontal,
}

/// Where the thumb starts and how long it is, on a track `track` long, for a view of
/// `view` over `content` scrolled by `offset`. `None` when everything fits.
fn thumb(track: f32, view: f32, content: f32, offset: f32, shortest: f32) -> Option<(f32, f32)> {
    if content <= view || track <= 0.0 || view <= 0.0 {
        return None;
    }
    let length = (track * view / content).max(shortest).min(track);
    let travel = (offset / (content - view)).clamp(0.0, 1.0);
    Some(((track - length) * travel, length))
}

/// The scroll offset that puts the thumb at `start`.
fn offset_for_thumb(start: f32, track: f32, length: f32, view: f32, content: f32) -> f32 {
    if track <= length {
        return 0.0;
    }
    (start / (track - length)).clamp(0.0, 1.0) * (content - view).max(0.0)
}

/// When the wheel last scrolled a `ScrollArea`.
#[derive(Default)]
struct PageWheel(Option<Instant>);

impl Global for PageWheel {}

/// A scroll area, as the controls inside it see it.
#[derive(Clone)]
pub(super) struct Around {
    handle: ScrollHandle,
    axes: Axes,
}

impl Around {
    /// Whether the content is too long for a turn of the wheel to leave it alone.
    fn scrolls(&self, delta: ScrollDelta) -> bool {
        // Less than a pixel is rounding, not something to scroll to.
        let pixel = px(1.0);
        let turn = delta.pixel_delta(pixel);
        let most = self.handle.max_offset();
        let (scroll_y, scroll_x) = self.axes.scrolling();
        (scroll_y && turn.y != Pixels::ZERO && most.y >= pixel)
            || (scroll_x && turn.x != Pixels::ZERO && most.x >= pixel)
    }
}

/// The scroll areas around the element that is being laid out, outermost first.
#[derive(Default)]
struct Areas(Vec<Around>);

impl Global for Areas {}

/// The scroll areas around a control. Call it while the control prepaints.
pub(super) fn areas_around(cx: &App) -> Vec<Around> {
    cx.try_global::<Areas>()
        .map_or_default(|areas| areas.0.clone())
}

/// Whether a control may take a wheel event for itself: it has the keyboard, or nothing
/// around it scrolls that way. Never while the wheel is scrolling the page: a control that
/// comes under the pointer then must not start to change.
pub(super) fn wheel_is_free(
    event: &ScrollEvent,
    focused: bool,
    around: &[Around],
    cx: &App,
) -> bool {
    if !focused && around.iter().any(|area| area.scrolls(event.delta)) {
        return false;
    }
    let now = cx.background_executor().now();
    cx.try_global::<PageWheel>()
        .and_then(|wheel| wheel.0)
        .is_none_or(|at| now.duration_since(at) > cx.theme().motion.wheel_hold)
}

/// Where the content is, within what it can scroll.
fn settled(handle: &ScrollHandle) -> Point<Pixels> {
    let (offset, most) = (handle.offset(), handle.max_offset());
    point(
        offset.x.clamp(-most.x, Pixels::ZERO),
        offset.y.clamp(-most.y, Pixels::ZERO),
    )
}

/// The wheel handler for the element around a scrolling viewport: it runs after the
/// viewport scrolled. A turn that moved the content stays here, so an area around this
/// one does not scroll along; at the end of the content the turn passes on.
pub(super) fn keep_wheel(
    handle: &ScrollHandle,
) -> impl Fn(&ScrollEvent, &mut Window, &mut App) + use<> {
    let handle = handle.clone();
    let before = settled(&handle);
    move |_, _, cx| {
        if settled(&handle) != before {
            let now = cx.background_executor().now();
            cx.default_global::<PageWheel>().0 = Some(now);
            cx.stop_propagation();
        }
    }
}

/// How far to move the content along one axis so that `start..end` shows inside
/// `view_start..view_end`, keeping `margin` around it. A target longer than the view
/// shows its start.
fn nudge(
    start: Pixels,
    end: Pixels,
    view_start: Pixels,
    view_end: Pixels,
    margin: Pixels,
) -> Pixels {
    let to_start = view_start + margin - start;
    if to_start > Pixels::ZERO {
        to_start
    } else {
        (view_end - margin - end).min(Pixels::ZERO).max(to_start)
    }
}

#[derive(Default)]
pub(super) struct ScrollbarState {
    /// Thumb start and pointer position when the drag began.
    drag: Option<(f32, Pixels)>,
    /// Another button was used during the drag. Wayland then stops reporting the left
    /// one, so only its release ends the drag.
    chorded: bool,
}

const fn along(bar: Bar, position: Point<Pixels>) -> Pixels {
    match bar {
        Bar::Vertical => position.y,
        Bar::Horizontal => position.x,
    }
}

/// The scrollbar of `handle`, to add as a child of the `relative()` element named
/// `group` that wraps the scrolling one. It shows while that element is hovered, or always
/// without a `group`.
pub(super) fn scrollbar(
    bar: Bar,
    handle: &ScrollHandle,
    state: &Entity<ScrollbarState>,
    group: Option<SharedString>,
    cx: &App,
) -> Option<Div> {
    let t = cx.theme();
    let (view, max, offset) = match bar {
        Bar::Vertical => (
            handle.bounds().size.height,
            handle.max_offset().y,
            -handle.offset().y,
        ),
        Bar::Horizontal => (
            handle.bounds().size.width,
            handle.max_offset().x,
            -handle.offset().x,
        ),
    };
    let inset = t.space.s2;
    let track = view - inset * 2.0;
    let content = view + max;
    let (start, length) = thumb(
        track.as_f32(),
        view.as_f32(),
        content.as_f32(),
        offset.as_f32(),
        t.size.thumb_min.as_f32(),
    )?;
    let dragging = state.read(cx).drag.is_some();
    let pointer = {
        let (state, handle) = (state.clone(), handle.clone());
        canvas(
            |bounds, window, _| {
                window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll)
            },
            move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, _| {
                let track_start = along(bar, bounds.origin);
                let scroll_to = {
                    let handle = handle.clone();
                    move |thumb_start: f32, window: &mut Window| {
                        let to = px(-offset_for_thumb(
                            thumb_start,
                            track.as_f32(),
                            length,
                            view.as_f32(),
                            content.as_f32(),
                        ));
                        let now = handle.offset();
                        handle.set_offset(match bar {
                            Bar::Vertical => point(now.x, to),
                            Bar::Horizontal => point(to, now.y),
                        });
                        window.refresh();
                    }
                };
                window.on_mouse_event({
                    let (state, scroll_to) = (state.clone(), scroll_to.clone());
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble
                            || event.button != MouseButton::Left
                            || !hitbox.is_hovered(window)
                        {
                            return;
                        }
                        cx.stop_propagation();
                        let at = (along(bar, event.position) - track_start).as_f32();
                        // A press beside the thumb brings its middle under the pointer.
                        let grabbed = at >= start && at <= start + length;
                        let from = if grabbed { start } else { at - length / 2.0 };
                        if !grabbed {
                            scroll_to(from, window);
                        }
                        window.capture_pointer(hitbox.id);
                        state.update(cx, |state, cx| {
                            state.drag = Some((from, along(bar, event.position)));
                            state.chorded = false;
                            cx.notify();
                        });
                    }
                });
                window.on_mouse_event({
                    let state = state.clone();
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let Some((from, origin)) = state.read(cx).drag else {
                            return;
                        };
                        if event.pressed_button.is_some() || state.read(cx).chorded {
                            let travel = (along(bar, event.position) - origin).as_f32();
                            scroll_to(from + travel, window);
                        } else {
                            state.update(cx, |state, cx| {
                                state.drag = None;
                                cx.notify();
                            });
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || state.read(cx).drag.is_none() {
                        return;
                    }
                    state.update(cx, |state, cx| {
                        if event.button == MouseButton::Left {
                            state.drag = None;
                            cx.notify();
                        } else {
                            state.chorded = true;
                        }
                    });
                });
            },
        )
        .absolute()
        .size_full()
    };
    let knob = div().absolute().rounded(t.radius.small).bg(if dragging {
        t.neutral.s600
    } else {
        t.neutral.s700
    });
    let rail = div()
        .absolute()
        .debug_selector(|| "scrollbar".into())
        .when_some(group.filter(|_| !dragging), |rail, group| {
            rail.opacity(0.0).group_hover(group, |s| s.opacity(1.0))
        });
    Some(
        match bar {
            Bar::Vertical => rail
                .top(inset)
                .bottom(inset)
                .right(inset)
                .w(t.size.scrollbar)
                .child(knob.left_0().right_0().top(px(start)).h(px(length))),
            Bar::Horizontal => rail
                .left(inset)
                .right(inset)
                .bottom(inset)
                .h(t.size.scrollbar)
                .child(knob.top_0().bottom_0().left(px(start)).w(px(length))),
        }
        .child(pointer),
    )
}

/// The scroll handle and scrollbar state of the scroll area `id`.
pub(super) fn scroll_state(
    id: &ElementId,
    window: &mut Window,
    cx: &mut App,
) -> (ScrollHandle, Entity<ScrollbarState>, Entity<ScrollbarState>) {
    let handle = window
        .use_keyed_state(id.clone(), cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    let vertical = window.use_keyed_state(id.clone(), cx, |_, _| ScrollbarState::default());
    let horizontal = window.use_keyed_state(
        ElementId::NamedChild(std::sync::Arc::new(id.clone()), "horizontal".into()),
        cx,
        |_, _| ScrollbarState::default(),
    );
    (handle, vertical, horizontal)
}

/// Which directions a scroll area scrolls in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Axes {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

impl Axes {
    /// Whether it scrolls up and down, and sideways.
    const fn scrolling(self) -> (bool, bool) {
        match self {
            Self::Vertical => (true, false),
            Self::Horizontal => (false, true),
            Self::Both => (true, true),
        }
    }
}

/// A region that scrolls its children, with a thin scrollbar that shows on hover.
///
/// Give it a size (or let a flex parent size it): children stack inside as in a `div`.
/// The wheel scrolls it, and the thumb can be dragged.
#[derive(IntoElement)]
pub(crate) struct ScrollArea {
    base: Div,
    id: ElementId,
    axes: Axes,
    handle: Option<ScrollHandle>,
    bar_stays: bool,
    children: Vec<AnyElement>,
}

impl ScrollArea {
    /// Scrolls vertically.
    pub(crate) fn new(id: impl Into<ElementId>) -> Self {
        Self {
            base: div(),
            id: id.into(),
            axes: Axes::default(),
            handle: None,
            bar_stays: false,
            children: Vec::new(),
        }
    }

    /// Scrolls sideways instead.
    #[must_use]
    pub(crate) const fn horizontal(mut self) -> Self {
        self.axes = Axes::Horizontal;
        self
    }

    /// Scrolls both ways.
    #[must_use]
    pub(crate) const fn both(mut self) -> Self {
        self.axes = Axes::Both;
        self
    }

    /// Uses the caller's scroll handle, to scroll in code. `scroll_to_item` counts the
    /// children of a vertical area; a sideways one has a single child, the whole row.
    #[must_use]
    pub(crate) fn track(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }

    /// Shows the scrollbar without a hover: for a list that opens away from the pointer.
    #[must_use]
    pub(super) const fn bar_stays(mut self) -> Self {
        self.bar_stays = true;
        self
    }
}

impl Styled for ScrollArea {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for ScrollArea {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ScrollArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (own, vertical, horizontal) = scroll_state(&self.id, window, cx);
        let handle = self.handle.unwrap_or(own);
        let group = SharedString::from(format!("scroll-{:?}", self.id));
        let (scroll_y, scroll_x) = self.axes.scrolling();
        let around = Around {
            handle: handle.clone(),
            axes: self.axes,
        };
        let margin = cx.theme().space.s8;
        let bar_stays = self.bar_stays;
        let bar_group = (!bar_stays).then(|| group.clone());
        // What the scrollbar is drawn from: the frame before.
        let drawn = (handle.bounds().size, handle.max_offset());
        let outer = Rc::new(Cell::new(None));
        // Taken before the children draw: a request from before this area is for one around it.
        let take_outer = canvas(
            {
                let outer = Rc::clone(&outer);
                move |_, window, cx| {
                    outer.set(window.take_autoscroll());
                    cx.default_global::<Areas>().0.push(around);
                }
            },
            |_, (), _, _| {},
        );
        // A control inside got keyboard focus and asked to be seen.
        let reveal = canvas(
            {
                let handle = handle.clone();
                move |_, window, cx| {
                    cx.default_global::<Areas>().0.pop();
                    if bar_stays && drawn != (handle.bounds().size, handle.max_offset()) {
                        window.defer(cx, |window, _| window.refresh());
                    }
                    let Some(target) = window.take_autoscroll() else {
                        if let Some(outer) = outer.take() {
                            window.request_autoscroll(outer);
                        }
                        return;
                    };
                    let view = handle.bounds();
                    let along = |scrolls: bool, start, end, view_start, view_end| {
                        if scrolls {
                            nudge(start, end, view_start, view_end, margin)
                        } else {
                            Pixels::ZERO
                        }
                    };
                    let delta = point(
                        along(
                            scroll_x,
                            target.left(),
                            target.right(),
                            view.left(),
                            view.right(),
                        ),
                        along(
                            scroll_y,
                            target.top(),
                            target.bottom(),
                            view.top(),
                            view.bottom(),
                        ),
                    );
                    if delta != Point::default() {
                        handle.set_offset(handle.offset() + delta);
                        // A refresh asked for while drawing is dropped: ask after.
                        window.defer(cx, |window, _| window.refresh());
                    }
                    // What an area around this one still has to show.
                    window.request_autoscroll((target + delta).intersect(&view));
                }
            },
            |_, (), _, _| {},
        );
        let viewport = div()
            .id("viewport")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .track_scroll(&handle)
            // As on the web: the wheel scrolls up and down, Shift and the wheel sideways.
            .restrict_scroll_to_axis()
            .map(|viewport| match self.axes {
                Axes::Vertical => viewport.overflow_y_scroll().children(self.children),
                // gpui scrolls as far as the direct children reach, so one child takes the
                // content's own width: in a row it is not squeezed to the view.
                Axes::Horizontal => viewport
                    .flex()
                    .overflow_x_scroll()
                    .child(div().flex_none().min_w_full().children(self.children)),
                Axes::Both => viewport.flex().items_start().overflow_scroll().child(
                    div()
                        .flex_none()
                        .min_w_full()
                        .min_h_full()
                        .children(self.children),
                ),
            });
        self.base
            .id(self.id)
            .group(group)
            .relative()
            .flex()
            .map(|area| match self.axes {
                Axes::Vertical | Axes::Both => area.flex_col(),
                Axes::Horizontal => area,
            })
            .on_scroll(keep_wheel(&handle))
            .child(take_outer)
            .child(viewport)
            .child(reveal)
            .children(
                scroll_y
                    .then(|| scrollbar(Bar::Vertical, &handle, &vertical, bar_group.clone(), cx))
                    .flatten(),
            )
            .children(
                scroll_x
                    .then(|| scrollbar(Bar::Horizontal, &handle, &horizontal, bar_group, cx))
                    .flatten(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nudge_moves_just_far_enough() {
        let nudge = |start: f32, end: f32| nudge(px(start), px(end), px(100.0), px(300.0), px(8.0));
        // In view: stays.
        assert_eq!(nudge(150.0, 180.0), px(0.0));
        // Below: up until its end is 8 above the bottom edge.
        assert_eq!(nudge(350.0, 380.0), px(-88.0));
        // Above: down until its start is 8 below the top edge.
        assert_eq!(nudge(40.0, 70.0), px(68.0));
        // Longer than the view: its start shows.
        assert_eq!(nudge(200.0, 600.0), px(-92.0));
    }

    #[test]
    fn thumb_length_and_position_follow_the_content() {
        // A view of 200 over 800: a quarter-length thumb.
        assert_eq!(thumb(200.0, 200.0, 800.0, 0.0, 24.0), Some((0.0, 50.0)));
        assert_eq!(thumb(200.0, 200.0, 800.0, 600.0, 24.0), Some((150.0, 50.0)));
        assert_eq!(thumb(200.0, 200.0, 800.0, 300.0, 24.0), Some((75.0, 50.0)));
        // Overscroll is clamped.
        assert_eq!(thumb(200.0, 200.0, 800.0, 900.0, 24.0), Some((150.0, 50.0)));
        // Very long content: the thumb stops shrinking at its shortest.
        assert_eq!(thumb(200.0, 200.0, 40_000.0, 0.0, 24.0), Some((0.0, 24.0)));
        // Nothing to scroll: no thumb.
        assert_eq!(thumb(200.0, 200.0, 200.0, 0.0, 24.0), None);
        assert_eq!(thumb(200.0, 200.0, 150.0, 0.0, 24.0), None);
    }

    #[test]
    fn dragging_the_thumb_maps_back_to_an_offset() {
        assert_eq!(offset_for_thumb(0.0, 200.0, 50.0, 200.0, 800.0), 0.0);
        assert_eq!(offset_for_thumb(150.0, 200.0, 50.0, 200.0, 800.0), 600.0);
        assert_eq!(offset_for_thumb(75.0, 200.0, 50.0, 200.0, 800.0), 300.0);
        // Dragged past either end.
        assert_eq!(offset_for_thumb(-40.0, 200.0, 50.0, 200.0, 800.0), 0.0);
        assert_eq!(offset_for_thumb(999.0, 200.0, 50.0, 200.0, 800.0), 600.0);
        // Round trip through the thumb position.
        let (start, length) = thumb(196.0, 200.0, 1000.0, 420.0, 24.0).unwrap_or_default();
        let back = offset_for_thumb(start, 196.0, length, 200.0, 1000.0);
        assert!((back - 420.0).abs() < 0.01);
    }
}
