//! The popover: a floating card anchored to a trigger. Menus and selects are built on it.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Display, Div, Element, ElementId, Entity, FocusHandle,
    Global, GlobalElementId, InspectorElementId, InteractiveElement, IntoElement, KeyDownEvent,
    LayoutId, MouseButton, ParentElement, Pixels, Point, Position, RenderOnce, Size,
    StatefulInteractiveElement, Style, StyleRefinement, Styled, WeakEntity, Window, canvas,
    deferred, div, point, prelude::FluentBuilder, size,
};

use super::{FocusNext, FocusPrev, ScrollArea, focus_next_within, focus_prev_within};
use crate::theme::ActiveTheme;

/// Which side of its trigger a popover opens on, when there is room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Side {
    #[default]
    Below,
    Above,
}

/// Which edge of the trigger a popover lines up with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Align {
    /// Left edges together.
    #[default]
    Start,
    Center,
    /// Right edges together.
    End,
}

/// Where a popover goes: its top-left corner, and the side it ended up on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placement {
    pub(crate) origin: Point<Pixels>,
    pub(crate) side: Side,
}

/// Places `content` next to `anchor` inside a window of `viewport`.
///
/// It opens on `side` with `gap` between; when it does not fit there and the other side
/// has more room it flips. It never leaves the window: it is pushed back to stay `margin`
/// from every edge, and pinned to the top-left when it is larger than the window.
pub(crate) fn place(
    anchor: Bounds<Pixels>,
    content: Size<Pixels>,
    viewport: Size<Pixels>,
    side: Side,
    align: Align,
    gap: Pixels,
    margin: Pixels,
) -> Placement {
    let room_below = viewport.height - margin - anchor.bottom() - gap;
    let room_above = anchor.top() - gap - margin;
    let side = match side {
        Side::Below if content.height > room_below && room_above > room_below => Side::Above,
        Side::Above if content.height > room_above && room_below > room_above => Side::Below,
        Side::Below | Side::Above => side,
    };
    let y = match side {
        Side::Below => anchor.bottom() + gap,
        Side::Above => anchor.top() - gap - content.height,
    };
    let x = match align {
        Align::Start => anchor.left(),
        Align::Center => anchor.left() + (anchor.size.width - content.width) / 2.0,
        Align::End => anchor.right() - content.width,
    };
    let keep_inside =
        |at: Pixels, length: Pixels, limit: Pixels| at.min(limit - margin - length).max(margin);
    Placement {
        origin: point(
            keep_inside(x, content.width, viewport.width),
            keep_inside(y, content.height, viewport.height),
        ),
        side,
    }
}

/// Lays its child out at its natural size and paints it where [`place`] says.
struct Floating {
    child: AnyElement,
    /// Read when placing: by then the trigger has been laid out for this frame.
    state: Entity<PopoverState>,
    side: Side,
    align: Align,
    gap: Pixels,
    margin: Pixels,
}

impl Element for Floating {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, LayoutId) {
        let child = self.child.request_layout(window, cx);
        let style = Style {
            position: Position::Absolute,
            display: Display::Flex,
            ..Style::default()
        };
        (window.request_layout(style, [child], cx), child)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let content = window.layout_bounds(*child).size;
        let placement = place(
            self.state.read(cx).anchor(),
            content,
            window.viewport_size(),
            self.side,
            self.align,
            self.gap,
            self.margin,
        );
        let offset = placement.origin - bounds.origin;
        let offset = point(offset.x.round(), offset.y.round());
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _child: &mut LayoutId,
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// The popover that is open, so a new one, a dialog or a menu item can close it.
#[derive(Default)]
struct Active(Option<WeakEntity<PopoverState>>);

impl Global for Active {}

/// Closes the popover, menu or select that is open, if any.
pub(crate) fn dismiss(window: &mut Window, cx: &mut App) {
    let open = cx
        .try_global::<Active>()
        .and_then(|active| active.0.as_ref()?.upgrade());
    if let Some(open) = open {
        open.update(cx, |state, cx| state.close(window, cx));
    }
}

/// Whether the popover that is open belongs to the control at `trigger`.
pub(super) fn is_open_at(trigger: Bounds<Pixels>, cx: &App) -> bool {
    cx.try_global::<Active>()
        .and_then(|active| active.0.as_ref()?.upgrade())
        .is_some_and(|state| {
            let state = state.read(cx);
            state.open && state.anchor.contains(&trigger.center())
        })
}

/// Interaction state of one popover.
pub(crate) struct PopoverState {
    open: bool,
    /// The trigger's bounds as last painted.
    anchor: Bounds<Pixels>,
    /// Where a context menu was asked for.
    at: Option<Point<Pixels>>,
    /// The card, and a marker after its content: the ends of its tab order.
    focus: FocusHandle,
    end: FocusHandle,
    return_focus: Option<FocusHandle>,
    /// The press that closed the popover was on its trigger: that click must not reopen it.
    swallow_click: bool,
}

impl PopoverState {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            anchor: Bounds::default(),
            at: None,
            focus: cx.focus_handle(),
            end: cx.focus_handle(),
            return_focus: None,
            swallow_click: false,
        }
    }

    /// What the card is placed next to.
    fn anchor(&self) -> Bounds<Pixels> {
        self.at.map_or(self.anchor, |at| {
            Bounds::new(at, size(Pixels::ZERO, Pixels::ZERO))
        })
    }

    pub(crate) const fn is_open(&self) -> bool {
        self.open
    }

    /// Opens at the trigger, or at `at` for a context menu. Focus goes to `focus` when
    /// given (a search field), to the card otherwise.
    pub(crate) fn open(
        &mut self,
        at: Option<Point<Pixels>>,
        focus: Option<&FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let other = cx
            .try_global::<Active>()
            .and_then(|active| active.0.clone())
            .filter(|open| *open != this)
            .and_then(|open| open.upgrade());
        if let Some(other) = other {
            other.update(cx, |other, cx| other.close(window, cx));
        }
        cx.set_global(Active(Some(this)));
        if !self.open {
            self.return_focus = window.focused(cx);
        }
        self.open = true;
        self.at = at;
        window.focus(focus.unwrap_or(&self.focus), cx);
        cx.notify();
    }

    /// Closes and gives focus back to where it was, unless it has already moved on.
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        let inside = self.focus.contains_focused(window, cx) || window.focused(cx).is_none();
        if let Some(back) = self.return_focus.take().filter(|_| inside) {
            window.focus(&back, cx);
        }
        cx.notify();
    }
}

/// What opens a popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum OpenOn {
    /// A click on the trigger, or Enter, Space or Down while it has focus.
    #[default]
    Click,
    /// A right click on the trigger; the popover opens at the pointer.
    RightClick,
}

type Content = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;
type KeyHandler = Rc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;

/// A floating card anchored to a trigger element.
///
/// Opens below (or above) the trigger and flips to stay inside the window. Closes on a
/// click outside, on Escape and through [`dismiss`], and returns focus to the trigger.
/// Tab moves between the controls inside it. Size the wrapper like any element.
#[derive(IntoElement)]
pub(crate) struct Popover {
    base: Div,
    id: ElementId,
    trigger: AnyElement,
    content: Option<Content>,
    side: Side,
    align: Align,
    open_on: OpenOn,
    match_width: bool,
    initial_focus: Option<FocusHandle>,
    on_key: Option<KeyHandler>,
    state: Option<Entity<PopoverState>>,
}

impl Popover {
    pub(crate) fn new(id: impl Into<ElementId>, trigger: impl IntoElement) -> Self {
        Self {
            base: div(),
            id: id.into(),
            trigger: trigger.into_any_element(),
            content: None,
            side: Side::default(),
            align: Align::default(),
            open_on: OpenOn::default(),
            match_width: false,
            initial_focus: None,
            on_key: None,
            state: None,
        }
    }

    /// Uses a state the caller keeps, to read whether the popover is open or to open and
    /// close it in code. A view makes one with `cx.new(PopoverState::new)`.
    #[must_use]
    pub(crate) fn state(mut self, state: &Entity<PopoverState>) -> Self {
        self.state = Some(state.clone());
        self
    }

    /// Builds what the card shows. Called only while the popover is open.
    #[must_use]
    pub(crate) fn content<E: IntoElement>(
        mut self,
        content: impl FnOnce(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        self.content = Some(Box::new(move |window, cx| {
            content(window, cx).into_any_element()
        }));
        self
    }

    #[must_use]
    pub(crate) const fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    #[must_use]
    pub(crate) const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Opens on a right click, at the pointer: a context menu.
    #[must_use]
    pub(crate) const fn context(mut self) -> Self {
        self.open_on = OpenOn::RightClick;
        self
    }

    /// Makes the card at least as wide as the trigger.
    #[must_use]
    pub(crate) const fn match_width(mut self) -> Self {
        self.match_width = true;
        self
    }

    /// Focuses this handle instead of the card when the popover opens.
    #[must_use]
    pub(crate) fn initial_focus(mut self, focus: FocusHandle) -> Self {
        self.initial_focus = Some(focus);
        self
    }

    /// Gets the key presses that reach the card (Escape excepted). Stop propagation for
    /// the ones used.
    #[must_use]
    pub(crate) fn on_key(
        mut self,
        handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_key = Some(Rc::new(handler));
        self
    }
}

impl Styled for Popover {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // A component has its own id scope, so only a state handed in is the caller's too.
        let state = match self.state {
            Some(state) => state,
            None => window.use_keyed_state(self.id.clone(), cx, |_, cx| PopoverState::new(cx)),
        };
        let (open, anchor, focus, end) = {
            let state = state.read(cx);
            (
                state.open,
                state.anchor(),
                state.focus.clone(),
                state.end.clone(),
            )
        };
        let card = open.then(|| {
            let content = self.content.map(|content| content(window, cx));
            let t = cx.theme();
            let min_width = if self.match_width {
                anchor.size.width.max(t.size.menu_min_w)
            } else {
                Pixels::ZERO
            };
            let close = {
                let state = state.clone();
                move |window: &mut Window, cx: &mut App| {
                    state.update(cx, |state, cx| state.close(window, cx));
                }
            };
            let card = div()
                .id("popover")
                .track_focus(&focus)
                .occlude()
                .flex()
                .flex_col()
                .min_w(min_width)
                // One very long row must not stretch a list across the window: rows cut their text.
                .max_w(if self.match_width {
                    min_width.max(t.size.card_min_w)
                } else {
                    window.viewport_size().width - t.space.s8 * 2.0
                })
                .max_h(window.viewport_size().height - t.space.s8 * 2.0)
                .bg(t.popover)
                .border(t.size.border)
                .border_color(t.border_strong)
                .rounded(t.radius.control)
                .shadow(t.shadow_popover())
                .on_mouse_down_out({
                    let state = state.clone();
                    move |event, window, cx| {
                        state.update(cx, |state, cx| {
                            state.swallow_click = state.at.is_none()
                                && event.button == MouseButton::Left
                                && state.anchor.contains(&event.position);
                            state.close(window, cx);
                        });
                    }
                })
                .on_key_down({
                    let (close, on_key) = (close.clone(), self.on_key);
                    move |event, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            close(window, cx);
                        } else if let Some(on_key) = &on_key {
                            on_key(event, window, cx);
                        }
                    }
                })
                .on_action({
                    let (close, focus) = (close.clone(), focus.clone());
                    move |_: &FocusNext, window, cx| {
                        if !focus_next_within(&focus, window, cx) {
                            close(window, cx);
                        }
                    }
                })
                .on_action({
                    let focus = focus.clone();
                    let end = end.clone();
                    move |_: &FocusPrev, window, cx| {
                        if !focus_prev_within(&focus, &end, window, cx) {
                            close(window, cx);
                        }
                    }
                })
                .child(ScrollArea::new("content").min_h_0().children(content))
                .child(div().track_focus(&end));
            deferred(Floating {
                child: card.into_any_element(),
                state: state.clone(),
                side: self.side,
                align: self.align,
                gap: t.space.s4,
                margin: t.space.s8,
            })
            .with_priority(1)
        });
        let initial_focus = self.initial_focus;
        let toggle = {
            let state = state.clone();
            move |at: Option<Point<Pixels>>, window: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| {
                    if std::mem::take(&mut state.swallow_click) {
                        return;
                    }
                    if state.open {
                        state.close(window, cx);
                    } else {
                        state.open(at, initial_focus.as_ref(), window, cx);
                    }
                });
            }
        };
        let probe = {
            let state = state.clone();
            canvas(
                move |bounds, _, cx| {
                    if state.read(cx).anchor != bounds {
                        state.update(cx, |state, _| state.anchor = bounds);
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .size_full()
        };
        self.base
            .id(self.id)
            .relative()
            .flex()
            .child(self.trigger)
            .child(probe)
            // The press that closed the card ended elsewhere: no click follows to swallow.
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                state.update(cx, |state, _| state.swallow_click = false);
            })
            .map(|wrapper| match self.open_on {
                OpenOn::Click => {
                    let (by_click, by_key) = (toggle.clone(), toggle);
                    wrapper
                        .on_click(move |_, window, cx| {
                            // Not a click on what is around the trigger, such as a list row.
                            cx.stop_propagation();
                            by_click(None, window, cx);
                        })
                        .on_key_down(move |event, window, cx| {
                            let key = event.keystroke.key.as_str();
                            // Keys from inside the open card bubble through here too.
                            if !open
                                && matches!(key, "enter" | "space" | "down")
                                && !event.keystroke.modifiers.modified()
                            {
                                cx.stop_propagation();
                                by_key(None, window, cx);
                            }
                        })
                }
                OpenOn::RightClick => {
                    wrapper.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        cx.stop_propagation();
                        toggle(Some(event.position), window, cx);
                    })
                }
            })
            .children(card)
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    const GAP: Pixels = px(4.0);
    const MARGIN: Pixels = px(8.0);

    fn anchor(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(120.0), px(30.0)))
    }

    fn put(anchor: Bounds<Pixels>, w: f32, h: f32, side: Side, align: Align) -> Placement {
        place(
            anchor,
            size(px(w), px(h)),
            size(px(800.0), px(600.0)),
            side,
            align,
            GAP,
            MARGIN,
        )
    }

    #[test]
    fn opens_below_when_it_fits() {
        let placed = put(
            anchor(100.0, 100.0),
            200.0,
            150.0,
            Side::Below,
            Align::Start,
        );
        assert_eq!(placed.side, Side::Below);
        assert_eq!(placed.origin, point(px(100.0), px(134.0)));
    }

    #[test]
    fn flips_above_near_the_bottom_edge() {
        let placed = put(
            anchor(100.0, 500.0),
            200.0,
            150.0,
            Side::Below,
            Align::Start,
        );
        assert_eq!(placed.side, Side::Above);
        // Its bottom edge sits one gap above the trigger.
        assert_eq!(placed.origin.y + px(150.0), px(496.0));
    }

    #[test]
    fn flips_below_near_the_top_edge() {
        let placed = put(anchor(100.0, 20.0), 200.0, 150.0, Side::Above, Align::Start);
        assert_eq!(placed.side, Side::Below);
        assert_eq!(placed.origin.y, px(54.0));
    }

    #[test]
    fn stays_on_the_roomier_side_when_neither_fits() {
        // 370 px below, 196 px above, content 400: below it stays, pushed up to fit.
        let placed = put(
            anchor(100.0, 200.0),
            200.0,
            400.0,
            Side::Below,
            Align::Start,
        );
        assert_eq!(placed.side, Side::Below);
        assert_eq!(placed.origin.y, px(192.0));
        // Taller than the window: pinned to the top margin.
        let tall = put(
            anchor(100.0, 200.0),
            200.0,
            700.0,
            Side::Below,
            Align::Start,
        );
        assert_eq!(tall.origin.y, MARGIN);
    }

    #[test]
    fn aligns_and_stays_inside_horizontally() {
        let end = put(anchor(400.0, 100.0), 200.0, 100.0, Side::Below, Align::End);
        assert_eq!(end.origin.x, px(320.0));
        let center = put(
            anchor(400.0, 100.0),
            200.0,
            100.0,
            Side::Below,
            Align::Center,
        );
        assert_eq!(center.origin.x, px(360.0));
        // Start-aligned at the right edge: pushed left to keep the margin.
        let pushed = put(
            anchor(700.0, 100.0),
            200.0,
            100.0,
            Side::Below,
            Align::Start,
        );
        assert_eq!(pushed.origin.x, px(592.0));
        // End-aligned at the left edge: pushed right.
        let left = put(anchor(0.0, 100.0), 200.0, 100.0, Side::Below, Align::End);
        assert_eq!(left.origin.x, MARGIN);
    }

    #[test]
    fn a_context_menu_opens_at_the_pointer() {
        let pointer = Bounds::new(point(px(300.0), px(590.0)), size(px(0.0), px(0.0)));
        let placed = put(pointer, 160.0, 120.0, Side::Below, Align::Start);
        assert_eq!(placed.side, Side::Above);
        assert_eq!(placed.origin, point(px(300.0), px(466.0)));
    }
}
