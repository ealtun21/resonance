//! Scrolling: the scroll area and the thin themed scrollbar it shares with long lists.

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Div, ElementId, Entity, Hitbox, HitboxBehavior,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, RenderOnce, ScrollHandle, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas, div, point,
    prelude::FluentBuilder, px,
};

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

#[derive(Default)]
pub(super) struct ScrollbarState {
    /// Thumb start and pointer position when the drag began.
    drag: Option<(f32, Pixels)>,
}

const fn along(bar: Bar, position: Point<Pixels>) -> Pixels {
    match bar {
        Bar::Vertical => position.y,
        Bar::Horizontal => position.x,
    }
}

/// The scrollbar of `handle`, to add as a child of the `relative()` element named
/// `group` that wraps the scrolling one. It shows while that element is hovered.
pub(super) fn scrollbar(
    bar: Bar,
    handle: &ScrollHandle,
    state: &Entity<ScrollbarState>,
    group: SharedString,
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
                        if event.pressed_button == Some(MouseButton::Left) {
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
                    if phase == DispatchPhase::Capture
                        && event.button == MouseButton::Left
                        && state.read(cx).drag.is_some()
                    {
                        state.update(cx, |state, cx| {
                            state.drag = None;
                            cx.notify();
                        });
                    }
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
    let rail = div().absolute().when(!dragging, |rail| {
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

    /// Uses the caller's scroll handle, to scroll in code (`scroll_to_item`).
    #[must_use]
    pub(crate) fn track(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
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
        let (scroll_y, scroll_x) = match self.axes {
            Axes::Vertical => (true, false),
            Axes::Horizontal => (false, true),
            Axes::Both => (true, true),
        };
        let viewport = div()
            .id("viewport")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .track_scroll(&handle)
            .map(|viewport| match self.axes {
                Axes::Vertical => viewport.overflow_y_scroll(),
                Axes::Horizontal => viewport.overflow_x_scroll(),
                Axes::Both => viewport.overflow_scroll(),
            })
            .children(self.children);
        self.base
            .id(self.id)
            .group(group.clone())
            .relative()
            .flex()
            .map(|area| match self.axes {
                Axes::Vertical | Axes::Both => area.flex_col(),
                Axes::Horizontal => area,
            })
            .child(viewport)
            .children(
                scroll_y
                    .then(|| scrollbar(Bar::Vertical, &handle, &vertical, group.clone(), cx))
                    .flatten(),
            )
            .children(
                scroll_x
                    .then(|| scrollbar(Bar::Horizontal, &handle, &horizontal, group, cx))
                    .flatten(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
