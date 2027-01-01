//! Sliders, and the value arithmetic they share with the number field.
//!
//! Pointer contract: a press on the track jumps there and goes on as a drag; a drag sets
//! the value from the value at the press plus the whole pointer travel, never step by
//! step; the pointer stays captured outside the widget; a double click resets to the
//! default; the wheel and the arrow keys move one step, a fine step with Shift. In a page that
//! scrolls the wheel is the page's, unless the control has keyboard focus.

use gpui::{
    AccessibleAction, App, Bounds, DispatchPhase, Div, ElementId, Entity, FocusHandle, Hitbox,
    HitboxBehavior, HoverListenerMode, InteractiveElement, IntoElement, KeyDownEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Orientation, ParentElement, Pixels,
    Point, RenderOnce, Role, ScrollDelta, ScrollEvent, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, Subscription, Window, canvas, div,
    prelude::FluentBuilder, relative,
};

use super::scroll::{Around, areas_around, wheel_is_free};
use super::{Handler, focus_handle, focus_ring};
use crate::theme::{ActiveTheme, Tokens};

/// Which step a key or wheel notch moves by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Coarse,
    /// With Shift held.
    Fine,
}

impl Step {
    pub(crate) const fn for_modifiers(modifiers: Modifiers) -> Self {
        if modifiers.shift {
            Self::Fine
        } else {
            Self::Coarse
        }
    }
}

/// Whether a key press belongs to a shortcut and not to the focused control.
pub(crate) const fn is_combination(modifiers: Modifiers) -> bool {
    modifiers.control || modifiers.alt || modifiers.platform
}

/// Where a slider's fill starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Fill {
    /// From the low end to the knob.
    #[default]
    FromMin,
    /// Between zero and the knob, for ranges that cross zero.
    FromZero,
}

/// The values a slider or number field moves over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ValueRange {
    min: f64,
    max: f64,
    step: f64,
    fine: f64,
    /// Pixels to either side of the zero mark that count as zero while dragging.
    zero_reach: f32,
}

/// Steps one Page Up or Page Down moves.
const PAGE_STEPS: f64 = 10.0;
/// Touchpad travel that counts as one wheel notch.
const WHEEL_NOTCH: f32 = 30.0;
/// Lines the platforms report for one wheel notch.
const LINES_PER_NOTCH: f32 = 3.0;
/// How close to the zero mark, in pixels, a two-way slider snaps to it.
const ZERO_REACH: f32 = 3.0;

/// Whether two values differ by more than rounding noise.
pub(crate) fn differs(a: f64, b: f64) -> bool {
    (a - b).abs() > 1e-9 * a.abs().max(b.abs()).max(1.0)
}

fn snap_to(value: f64, step: f64) -> f64 {
    if step <= 0.0 {
        return value;
    }
    let count = (value / step).round();
    let per_unit = (1.0 / step).round();
    // 47 / 10 is exactly 4.7 where 47 * 0.1 is not.
    if per_unit >= 1.0 && !differs(per_unit * step, 1.0) {
        count / per_unit
    } else {
        count * step
    }
}

/// `to`, or `from` when `to` lies against the direction of `by`.
fn along_direction(from: f64, to: f64, by: f64) -> f64 {
    if by < 0.0 {
        to.min(from)
    } else if by > 0.0 {
        to.max(from)
    } else {
        from
    }
}

impl ValueRange {
    /// `min..=max` in steps of `step` (0 for continuous). The fine step is a tenth of it.
    pub(crate) const fn new(min: f64, max: f64, step: f64) -> Self {
        let (min, max) = if min <= max { (min, max) } else { (max, min) };
        Self {
            min,
            max,
            step,
            fine: step / 10.0,
            zero_reach: 0.0,
        }
    }

    /// Lets pointer input catch on zero when the fill starts there.
    fn catching_zero(mut self, fill: Fill, t: &Tokens) -> Self {
        self.zero_reach = match fill {
            Fill::FromMin => 0.0,
            Fill::FromZero => ZERO_REACH * t.scale,
        };
        self
    }

    /// `value`, or zero when it is within reach of the zero mark on a track `track` long.
    fn catch_zero(self, value: f64, track: f32) -> f64 {
        match self.zero_fraction() {
            Some(zero) if (self.fraction(value) - zero).abs() * track <= self.zero_reach => 0.0,
            Some(_) | None => value,
        }
    }

    /// The step used with Shift held.
    #[must_use]
    pub(crate) const fn fine_step(mut self, fine: f64) -> Self {
        self.fine = fine;
        self
    }

    pub(crate) const fn min(self) -> f64 {
        self.min
    }

    pub(crate) const fn max(self) -> f64 {
        self.max
    }

    pub(crate) const fn step(self) -> f64 {
        self.step
    }

    const fn span(self) -> f64 {
        self.max - self.min
    }

    const fn size(self, step: Step) -> f64 {
        match step {
            Step::Coarse => self.step,
            Step::Fine => self.fine,
        }
    }

    pub(crate) const fn clamp(self, value: f64) -> f64 {
        value.clamp(self.min, self.max)
    }

    /// The nearest step, inside the range. The ends are always reachable.
    pub(crate) fn snap(self, value: f64) -> f64 {
        self.clamp(snap_to(value, self.step))
    }

    /// Where `value` sits on the track, 0 at the low end and 1 at the high end.
    pub(crate) fn fraction(self, value: f64) -> f32 {
        if self.span() <= 0.0 {
            return 0.0;
        }
        ((self.clamp(value) - self.min) / self.span()) as f32
    }

    /// The value at a track position.
    pub(crate) fn at_fraction(self, fraction: f32) -> f64 {
        self.snap(self.min + f64::from(fraction.clamp(0.0, 1.0)) * self.span())
    }

    /// The value after dragging `travel` pixels from `origin` on a track `track` pixels long.
    pub(crate) fn at_travel(self, origin: f64, travel: f32, track: f32) -> f64 {
        if track <= 0.0 || travel == 0.0 {
            return origin;
        }
        let value = self.dragged(origin, f64::from(travel / track) * self.span());
        self.catch_zero(value, track)
    }

    /// The value after dragging `travel` pixels from `origin` at `speed` units per pixel.
    pub(crate) fn at_drag(self, origin: f64, travel: f32, speed: f64) -> f64 {
        self.dragged(origin, f64::from(travel) * speed)
    }

    /// `origin` dragged by `by`. One that lies beyond the range moves only toward it, from
    /// the end of the range on.
    fn dragged(self, origin: f64, by: f64) -> f64 {
        along_direction(origin, self.snap(self.clamp(origin) + by), by)
    }

    /// `value` moved by `steps` steps. One that lies beyond the range moves only toward it,
    /// and from where it is: the range reaches as far as the value.
    pub(crate) fn stepped(self, value: f64, steps: f64, step: Step) -> f64 {
        let size = self.size(step);
        let to = snap_to(value + steps * size, size);
        let within = to.clamp(self.min.min(value), self.max.max(value));
        along_direction(value, within, steps)
    }

    /// Where a key moves `value` to; `None` for keys a slider does not use.
    pub(crate) fn key_target(self, key: &str, value: f64, step: Step) -> Option<f64> {
        Some(match key {
            "left" | "down" => self.stepped(value, -1.0, step),
            "right" | "up" => self.stepped(value, 1.0, step),
            "pagedown" => self.stepped(value, -PAGE_STEPS, step),
            "pageup" => self.stepped(value, PAGE_STEPS, step),
            "home" => self.min.min(value),
            "end" => self.max.max(value),
            _ => return None,
        })
    }

    /// The track position of zero when the range crosses it.
    pub(crate) fn zero_fraction(self) -> Option<f32> {
        (self.min < 0.0 && self.max > 0.0).then(|| self.fraction(0.0))
    }

    /// The filled stretch of the track as (start, end) positions.
    pub(crate) fn fill_span(self, value: f64, fill: Fill) -> (f32, f32) {
        let at = self.fraction(value);
        let from = match fill {
            Fill::FromMin => 0.0,
            Fill::FromZero => self.zero_fraction().unwrap_or(0.0),
        };
        (from.min(at), from.max(at))
    }
}

/// Whole notches in a wheel event; parts of one add up in `carry` (pixels) until they
/// make one.
pub(crate) fn wheel_steps(delta: ScrollDelta, step: Step, carry: &mut f32) -> f64 {
    let (x, y) = match delta {
        ScrollDelta::Lines(lines) => {
            let pixels = WHEEL_NOTCH / LINES_PER_NOTCH;
            (lines.x * pixels, lines.y * pixels)
        }
        ScrollDelta::Pixels(pixels) => (pixels.x.as_f32(), pixels.y.as_f32()),
    };
    // Linux turns the wheel sideways while Shift is held.
    *carry += if step == Step::Fine && y == 0.0 { x } else { y };
    let notches = (*carry / WHEEL_NOTCH).trunc();
    *carry -= notches * WHEEL_NOTCH;
    f64::from(notches)
}

/// What a control keeps to answer the wheel.
#[derive(Default)]
pub(crate) struct Wheel {
    carry: f32,
    /// The pointer was moved onto the control, not the control scrolled under the pointer.
    pointed: bool,
    /// Where the turns since the last draw brought the value; the drawn one lags behind.
    ahead: Option<f64>,
    around: Vec<Around>,
}

impl Wheel {
    /// The values a wheel event moves from and to, or `None` when the event is the page's:
    /// the pointer only rests here, or [`wheel_is_free`] says so. Needs a draw after it,
    /// which calls [`Self::drawn`].
    pub(crate) fn turn(
        &mut self,
        event: &ScrollEvent,
        focused: bool,
        range: ValueRange,
        drawn: f64,
        cx: &App,
    ) -> Option<(f64, f64)> {
        if !(self.pointed && wheel_is_free(event, focused, &self.around, cx)) {
            return None;
        }
        let from = self.ahead.unwrap_or(drawn);
        let step = Step::for_modifiers(event.modifiers);
        let steps = wheel_steps(event.delta, step, &mut self.carry);
        if steps == 0.0 {
            return Some((from, from));
        }
        let to = range.stepped(from, steps, step);
        self.ahead = Some(to);
        Some((from, to))
    }

    /// The control is drawn with the page's value again.
    pub(crate) const fn drawn(&mut self) {
        self.ahead = None;
    }

    /// Call while the control prepaints.
    pub(crate) fn place(&mut self, cx: &App) {
        self.around = areas_around(cx);
    }

    pub(crate) const fn point(&mut self, pointed: bool) {
        self.pointed = pointed;
    }
}

/// The value callbacks of one control and the value they start from.
#[derive(Clone)]
pub(crate) struct Gesture {
    pub(crate) value: f64,
    pub(crate) on_begin: Option<Handler<f64>>,
    pub(crate) on_change: Option<Handler<f64>>,
    pub(crate) on_end: Option<Handler<f64>>,
}

impl Gesture {
    pub(crate) fn begin(&self, window: &mut Window, cx: &mut App) {
        if let Some(handler) = &self.on_begin {
            handler(&self.value, window, cx);
        }
    }

    pub(crate) fn change(&self, value: f64, window: &mut Window, cx: &mut App) {
        if let Some(handler) = &self.on_change {
            handler(&value, window, cx);
        }
    }

    pub(crate) fn end(&self, value: f64, window: &mut Window, cx: &mut App) {
        if let Some(handler) = &self.on_end {
            handler(&value, window, cx);
        }
    }

    /// A whole gesture that lands on `to`: a key press, a wheel notch, a reset.
    pub(crate) fn jump(&self, to: f64, window: &mut Window, cx: &mut App) {
        if differs(to, self.value) {
            self.begin(window, cx);
            self.change(to, window, cx);
            self.end(to, window, cx);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    /// The value the drag is measured from, and the pointer position it started at.
    origin_value: f64,
    origin: Pixels,
    last: f64,
    /// Another button was used meanwhile. Wayland then stops reporting the left one, so
    /// only its release ends the drag.
    chorded: bool,
}

#[derive(Default)]
struct SliderState {
    drag: Option<Drag>,
    /// Hears when the slider leaves the screen under that drag. It holds on to this state,
    /// so it goes with the drag.
    leaving: Option<Subscription>,
    wheel: Wheel,
}

impl SliderState {
    fn stop(&mut self) -> Option<Drag> {
        self.leaving = None;
        self.drag.take()
    }
}

/// Runs `leave` when a control that got the keyboard with a press loses it, which it does
/// when it is taken off the screen. Its release is not heard then.
pub(super) fn on_leave(
    focus: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
    mut leave: impl FnMut(&mut Window, &mut App) + 'static,
) -> Subscription {
    window.on_focus_out(focus, cx, move |_, window, cx| {
        // Another window in front does not end a drag.
        if window.is_window_active() {
            leave(window, cx);
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    /// Low at the left.
    Horizontal,
    /// Low at the bottom.
    Vertical,
}

/// Pixels from the low end of the track to `position`, and the track's length.
fn along(
    axis: Axis,
    bounds: Bounds<Pixels>,
    knob: Pixels,
    position: Point<Pixels>,
) -> (Pixels, Pixels) {
    let half = knob / 2.0;
    match axis {
        Axis::Horizontal => (position.x - bounds.left() - half, bounds.size.width - knob),
        Axis::Vertical => (
            bounds.bottom() - half - position.y,
            bounds.size.height - knob,
        ),
    }
}

/// The invisible layer over a slider that turns pointer input into values.
fn pointer_layer(
    axis: Axis,
    knob: Pixels,
    range: ValueRange,
    default: Option<f64>,
    focus: FocusHandle,
    state: Entity<SliderState>,
    gesture: Gesture,
) -> impl IntoElement {
    canvas(
        {
            let state = state.clone();
            move |bounds, window, cx| {
                state.update(cx, |state, cx| state.wheel.place(cx));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            }
        },
        move |bounds, hitbox: Hitbox, window, _| {
            window.on_mouse_event({
                let (state, gesture) = (state.clone(), gesture.clone());
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || event.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    cx.stop_propagation();
                    window.focus(&focus, cx);
                    if let Some(default) = default.filter(|_| event.click_count >= 2) {
                        gesture.jump(range.snap(default), window, cx);
                        return;
                    }
                    let (at, track) = along(axis, bounds, knob, event.position);
                    let knob_at = track * range.fraction(gesture.value);
                    let grabbed = (at - knob_at).abs() <= knob / 2.0;
                    let start = if grabbed || track <= Pixels::ZERO {
                        gesture.value
                    } else {
                        range.catch_zero(range.at_fraction(at / track), track.as_f32())
                    };
                    gesture.begin(window, cx);
                    if differs(start, gesture.value) {
                        gesture.change(start, window, cx);
                    }
                    window.capture_pointer(hitbox.id);
                    let leaving = on_leave(&focus, window, cx, {
                        let (state, gesture) = (state.clone(), gesture.clone());
                        move |window, cx| {
                            if let Some(drag) = state.update(cx, |state, _| state.stop()) {
                                gesture.end(drag.last, window, cx);
                            }
                        }
                    });
                    state.update(cx, |state, cx| {
                        state.leaving = Some(leaving);
                        state.drag = Some(Drag {
                            origin_value: start,
                            origin: at,
                            last: start,
                            chorded: false,
                        });
                        cx.notify();
                    });
                }
            });
            window.on_mouse_event({
                let (state, gesture) = (state.clone(), gesture.clone());
                move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let Some(drag) = state.read(cx).drag else {
                        return;
                    };
                    if event.pressed_button.is_none() && !drag.chorded {
                        // The release was lost (it happened outside the window).
                        state.update(cx, |state, cx| {
                            state.stop();
                            cx.notify();
                        });
                        gesture.end(drag.last, window, cx);
                        return;
                    }
                    let (at, track) = along(axis, bounds, knob, event.position);
                    let next = range.at_travel(
                        drag.origin_value,
                        (at - drag.origin).as_f32(),
                        track.as_f32(),
                    );
                    if differs(next, drag.last) {
                        state.update(cx, |state, cx| {
                            state.drag = Some(Drag { last: next, ..drag });
                            cx.notify();
                        });
                        gesture.change(next, window, cx);
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if event.button != MouseButton::Left {
                    state.update(cx, |state, _| {
                        if let Some(drag) = &mut state.drag {
                            drag.chorded = true;
                        }
                    });
                    return;
                }
                let drag = state.update(cx, |state, cx| {
                    cx.notify();
                    state.stop()
                });
                if let Some(drag) = drag {
                    gesture.end(drag.last, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

/// Ends the drag of a slider that was disabled under the pointer: its release is not heard.
fn end_drag(state: &Entity<SliderState>, gesture: Gesture, window: &Window, cx: &mut App) {
    if let Some(drag) = state.update(cx, |state, _| state.stop()) {
        window.defer(cx, move |window, cx| gesture.end(drag.last, window, cx));
    }
}

/// Adds what both sliders share to their root: focus, keys, wheel, accessibility.
fn slider_root(
    root: Stateful<Div>,
    axis: Axis,
    label: Option<SharedString>,
    range: ValueRange,
    focus: &FocusHandle,
    state: &Entity<SliderState>,
    gesture: &Gesture,
) -> Stateful<Div> {
    let value = gesture.value;
    root.track_focus(focus)
        .role(Role::Slider)
        .when_some(label, StatefulInteractiveElement::aria_label)
        .aria_orientation(match axis {
            Axis::Horizontal => Orientation::Horizontal,
            Axis::Vertical => Orientation::Vertical,
        })
        .aria_numeric_value(value)
        .aria_min_numeric_value(range.min())
        .aria_max_numeric_value(range.max())
        .aria_numeric_value_step(range.step())
        .on_a11y_action(AccessibleAction::Increment, {
            let gesture = gesture.clone();
            move |_, window, cx| {
                gesture.jump(range.stepped(value, 1.0, Step::Coarse), window, cx);
            }
        })
        .on_a11y_action(AccessibleAction::Decrement, {
            let gesture = gesture.clone();
            move |_, window, cx| {
                gesture.jump(range.stepped(value, -1.0, Step::Coarse), window, cx);
            }
        })
        .on_key_down({
            let gesture = gesture.clone();
            move |event: &KeyDownEvent, window, cx| {
                if is_combination(event.keystroke.modifiers) {
                    return;
                }
                let step = Step::for_modifiers(event.keystroke.modifiers);
                if let Some(next) = range.key_target(&event.keystroke.key, value, step) {
                    cx.stop_propagation();
                    gesture.jump(next, window, cx);
                }
            }
        })
        .on_mouse_move({
            let state = state.clone();
            move |_, _, cx| state.update(cx, |state, _| state.wheel.point(true))
        })
        // A key press must not take the wheel away from the control under the pointer.
        .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
        .on_hover({
            let state = state.clone();
            move |hovered, _, cx| {
                if !*hovered {
                    state.update(cx, |state, _| state.wheel.point(false));
                }
            }
        })
        .on_scroll({
            let (state, gesture, focus) = (state.clone(), gesture.clone(), focus.clone());
            move |event: &ScrollEvent, window, cx| {
                let focused = focus.is_focused(window);
                let turn = state.update(cx, |state, cx| {
                    let turn = state.wheel.turn(event, focused, range, value, cx);
                    turn.inspect(|_| cx.notify())
                });
                let Some((from, to)) = turn else {
                    return;
                };
                cx.stop_propagation();
                Gesture {
                    value: from,
                    ..gesture.clone()
                }
                .jump(to, window, cx);
            }
        })
}

/// The two horizontal slider looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SliderStyle {
    /// 4 px track, 14 px knob.
    #[default]
    Standard,
    /// 6 px track, 18 px knob: the one slider a Simple panel is about.
    Large,
}

/// A horizontal slider. It fills the width it is given up to `size.slider_max_w`: size it
/// like any element, and set `max_w` to give it another limit.
#[derive(IntoElement)]
pub(crate) struct Slider {
    base: Div,
    id: ElementId,
    value: f64,
    range: ValueRange,
    style: SliderStyle,
    fill: Fill,
    default: Option<f64>,
    label: Option<SharedString>,
    muted: bool,
    disabled: bool,
    gesture: Gesture,
}

impl Slider {
    pub(crate) fn new(id: impl Into<ElementId>, value: f64, range: ValueRange) -> Self {
        Self {
            base: div(),
            id: id.into(),
            value,
            range,
            style: SliderStyle::default(),
            fill: Fill::default(),
            default: None,
            label: None,
            muted: false,
            disabled: false,
            gesture: Gesture {
                value,
                on_begin: None,
                on_change: None,
                on_end: None,
            },
        }
    }

    #[must_use]
    pub(crate) const fn kind(mut self, style: SliderStyle) -> Self {
        self.style = style;
        self
    }

    #[must_use]
    pub(crate) const fn fill(mut self, fill: Fill) -> Self {
        self.fill = fill;
        self
    }

    /// The value a double click returns to.
    #[must_use]
    pub(crate) const fn default_value(mut self, value: f64) -> Self {
        self.default = Some(value);
        self
    }

    /// What the slider sets, for screen readers.
    #[must_use]
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Grey fill and knob: the thing it controls is switched off, but can still be set.
    #[must_use]
    pub(crate) const fn muted(mut self) -> Self {
        self.muted = true;
        self
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Called with the value before a gesture starts.
    #[must_use]
    pub(crate) fn on_begin(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_begin = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called with every new value.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_change = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called with the final value when a gesture ends.
    #[must_use]
    pub(crate) fn on_end(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_end = Some(std::rc::Rc::new(handler));
        self
    }
}

impl Styled for Slider {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| SliderState::default());
        state.update(cx, |state, _| state.wheel.drawn());
        let t = cx.theme();
        let (track, knob) = match self.style {
            SliderStyle::Standard => (t.size.track, t.size.knob),
            SliderStyle::Large => (t.size.track_large, t.size.knob_large),
        };
        let height = t.size.slider_box;
        let at = self.range.fraction(self.value);
        let (from, to) = self.range.fill_span(self.value, self.fill);
        let tone = if self.muted { t.neutral.s600 } else { t.accent };
        let knob_tone = if self.muted { t.neutral.s500 } else { t.accent };
        let rail = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(knob / 2.0)
            .right(knob / 2.0)
            .child(
                div()
                    .absolute()
                    .left(-knob / 2.0)
                    .right(-knob / 2.0)
                    .top((height - track) / 2.0)
                    .h(track)
                    .rounded(t.radius.track)
                    .bg(t.border),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(from))
                    .right(relative(1.0 - to))
                    // The knob's centre stops half a knob before the end of the track.
                    .when(from <= 0.0, |fill| fill.ml(-knob / 2.0))
                    .top((height - track) / 2.0)
                    .h(track)
                    .rounded(t.radius.track)
                    .bg(tone),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(at))
                    .ml(-knob / 2.0)
                    .top((height - knob) / 2.0)
                    .size(knob)
                    .rounded(knob)
                    .bg(knob_tone),
            );
        let mut base = self.base;
        // A longer slider is harder to aim with and says no more.
        let capped = base.style().max_size.width.is_none();
        let root = base
            .id(self.id)
            .relative()
            .h(height)
            .min_w(knob * 4.0)
            .when(capped, |root| root.max_w(t.size.slider_max_w))
            .child(rail);
        if self.disabled {
            let root = root.opacity(t.disabled_opacity);
            end_drag(&state, self.gesture, window, cx);
            return root;
        }
        slider_root(
            root,
            Axis::Horizontal,
            self.label,
            self.range,
            &focus,
            &state,
            &self.gesture,
        )
        .children(focus_ring(&focus, t.radius.small, window, cx))
        .child(pointer_layer(
            Axis::Horizontal,
            knob,
            self.range.catching_zero(self.fill, t),
            self.default,
            focus,
            state,
            self.gesture,
        ))
    }
}

/// The vertical tone slider: 8 x 120 track, 18 px knob, filled from zero.
#[derive(IntoElement)]
pub(crate) struct VSlider {
    id: ElementId,
    value: f64,
    range: ValueRange,
    default: Option<f64>,
    label: Option<SharedString>,
    disabled: bool,
    grow: bool,
    gesture: Gesture,
}

impl VSlider {
    pub(crate) fn new(id: impl Into<ElementId>, value: f64, range: ValueRange) -> Self {
        Self {
            id: id.into(),
            value,
            range,
            default: None,
            label: None,
            disabled: false,
            grow: false,
            gesture: Gesture {
                value,
                on_begin: None,
                on_change: None,
                on_end: None,
            },
        }
    }

    /// The value a double click returns to.
    #[must_use]
    pub(crate) const fn default_value(mut self, value: f64) -> Self {
        self.default = Some(value);
        self
    }

    /// What the slider sets, for screen readers.
    #[must_use]
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Takes the spare height of a flex column, from a track of `vtrack_min_h` up to
    /// `vtrack_max_h`. The column says where between the two it stops.
    #[must_use]
    pub(crate) const fn grow(mut self) -> Self {
        self.grow = true;
        self
    }

    /// Called with the value before a gesture starts.
    #[must_use]
    pub(crate) fn on_begin(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_begin = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called with every new value.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_change = Some(std::rc::Rc::new(handler));
        self
    }

    /// Called with the final value when a gesture ends.
    #[must_use]
    pub(crate) fn on_end(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_end = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for VSlider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = focus_handle(&self.id, window, cx);
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| SliderState::default());
        state.update(cx, |state, _| state.wheel.drawn());
        let t = cx.theme();
        let (track, knob) = (t.size.vtrack_w, t.size.vknob);
        let at = self.range.fraction(self.value);
        let (from, to) = self.range.fill_span(self.value, Fill::FromZero);
        // The knob travels the whole track, so the widget is a knob taller than it.
        let rail = div()
            .absolute()
            .left_0()
            .right_0()
            .top(knob / 2.0)
            .bottom(knob / 2.0)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left((knob - track) / 2.0)
                    .w(track)
                    .rounded(t.radius.small)
                    .bg(t.border),
            )
            .child(
                div()
                    .absolute()
                    .bottom(relative(from))
                    .h(relative(to - from))
                    .left((knob - track) / 2.0)
                    .w(track)
                    .rounded(t.radius.small)
                    .bg(t.accent),
            )
            .child(
                div()
                    .absolute()
                    .bottom(relative(at))
                    .mb(-knob / 2.0)
                    .left_0()
                    .size(knob)
                    .rounded(knob)
                    .bg(t.neutral.s100)
                    .border(t.size.focus_ring)
                    .border_color(t.accent)
                    .shadow(t.shadow_knob()),
            );
        let root = div()
            .id(self.id)
            .relative()
            .w(knob)
            .map(|root| {
                if self.grow {
                    root.flex_1()
                        .min_h(t.size.vtrack_min_h + knob)
                        .max_h(t.size.vtrack_max_h + knob)
                } else {
                    root.flex_none().h(t.size.vtrack_h + knob)
                }
            })
            .child(rail);
        if self.disabled {
            let root = root.opacity(t.disabled_opacity);
            end_drag(&state, self.gesture, window, cx);
            return root;
        }
        slider_root(
            root,
            Axis::Vertical,
            self.label,
            self.range,
            &focus,
            &state,
            &self.gesture,
        )
        .children(focus_ring(&focus, t.radius.small, window, cx))
        .child(pointer_layer(
            Axis::Vertical,
            knob,
            self.range.catching_zero(Fill::FromZero, t),
            self.default,
            focus,
            state,
            self.gesture,
        ))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};

    use super::*;

    const GAIN: ValueRange = ValueRange::new(-12.0, 12.0, 0.1);
    const PERCENT: ValueRange = ValueRange::new(0.0, 100.0, 1.0);

    fn close(a: f64, b: f64) -> bool {
        !differs(a, b)
    }

    #[test]
    fn value_comes_from_origin_plus_total_travel() {
        // 240 px track over 24 dB: 10 px per dB.
        assert!(close(GAIN.at_travel(0.0, 47.0, 240.0), 4.7));
        assert!(close(GAIN.at_travel(-3.0, -20.0, 240.0), -5.0));
        // The same total travel gives the same value however it was split up.
        let direct = GAIN.at_travel(1.0, 33.0, 240.0);
        let wandering = [100.0_f32, -80.0, 13.0]
            .iter()
            .scan(0.0_f32, |total, step| {
                *total += step;
                Some(GAIN.at_travel(1.0, *total, 240.0))
            })
            .last();
        assert_eq!(wandering, Some(direct));
        // A degenerate track cannot move the value.
        assert!(close(GAIN.at_travel(2.0, 50.0, 0.0), 2.0));
    }

    #[test]
    fn travel_and_values_clamp_to_the_range() {
        assert!(close(GAIN.at_travel(10.0, 500.0, 240.0), 12.0));
        assert!(close(GAIN.at_travel(-10.0, -500.0, 240.0), -12.0));
        assert!(close(GAIN.clamp(99.0), 12.0));
        assert!(close(GAIN.snap(-12.04), -12.0));
        assert!(close(ValueRange::new(5.0, 1.0, 1.0).clamp(0.0), 1.0));
        assert!(close(GAIN.at_drag(0.0, 25.0, 0.1), 2.5));
        assert!(close(GAIN.at_drag(11.0, 100.0, 0.1), 12.0));
    }

    #[test]
    fn snapping_lands_on_clean_steps() {
        assert_eq!(GAIN.snap(4.740_000_1).to_string(), "4.7");
        assert_eq!(GAIN.snap(-0.04).abs().to_string(), "0");
        assert_eq!(PERCENT.snap(41.6).to_string(), "42");
        assert_eq!(
            ValueRange::new(0.1, 10.0, 0.05).snap(0.724).to_string(),
            "0.7"
        );
        // No step: nothing snaps.
        assert!(close(
            ValueRange::new(0.0, 1.0, 0.0).snap(0.123_456),
            0.123_456
        ));
        // The ends stay reachable when they are off the grid.
        assert!(close(ValueRange::new(0.25, 9.75, 1.0).snap(0.1), 0.25));
    }

    #[test]
    fn steps_and_keys() {
        assert!(close(GAIN.stepped(4.7, 1.0, Step::Coarse), 4.8));
        assert!(close(GAIN.stepped(4.7, -1.0, Step::Fine), 4.69));
        assert!(close(GAIN.stepped(11.95, 1.0, Step::Coarse), 12.0));
        assert!(close(PERCENT.stepped(40.0, 3.0, Step::Coarse), 43.0));
        assert_eq!(GAIN.key_target("right", 0.0, Step::Coarse), Some(0.1));
        assert_eq!(GAIN.key_target("down", 0.0, Step::Coarse), Some(-0.1));
        assert_eq!(GAIN.key_target("home", 3.0, Step::Coarse), Some(-12.0));
        assert_eq!(GAIN.key_target("end", 3.0, Step::Fine), Some(12.0));
        assert_eq!(
            PERCENT.key_target("pageup", 95.0, Step::Coarse),
            Some(100.0)
        );
        assert_eq!(GAIN.key_target("a", 3.0, Step::Coarse), None);
        let custom = PERCENT.fine_step(0.5);
        assert!(close(custom.stepped(10.0, 1.0, Step::Fine), 10.5));
    }

    #[test]
    fn a_key_moves_a_value_beyond_the_range_by_its_step_and_only_back() {
        // A step that would pass the other end stops there.
        let short = ValueRange::new(0.0, 5.0, 1.0);
        assert_eq!(short.key_target("pagedown", 7.0, Step::Coarse), Some(0.0));
        for step in [Step::Coarse, Step::Fine] {
            let size = GAIN.size(step);
            let target = |key, value| GAIN.key_target(key, value, step).unwrap();
            for key in ["up", "right", "pageup", "end"] {
                assert_eq!(GAIN.key_target(key, 15.0, step), Some(15.0), "{key}");
            }
            for (key, steps) in [("down", 1.0), ("left", 1.0), ("pagedown", PAGE_STEPS)] {
                assert!(close(target(key, 15.0), 15.0 - steps * size), "{key}");
                assert_eq!(GAIN.key_target(key, -15.0, step), Some(-15.0), "{key}");
            }
            for (key, steps) in [("up", 1.0), ("right", 1.0), ("pageup", PAGE_STEPS)] {
                assert!(close(target(key, -15.0), -15.0 + steps * size), "{key}");
            }
            assert_eq!(GAIN.key_target("home", -15.0, step), Some(-15.0));
            assert_eq!(GAIN.key_target("home", 15.0, step), Some(-12.0));
            assert_eq!(GAIN.key_target("end", -15.0, step), Some(12.0));
        }
    }

    #[test]
    fn a_drag_never_moves_a_value_beyond_the_range_against_its_direction() {
        // 240 px for 24 dB, and 0.1 dB per pixel: 10 px are 1 dB either way.
        let by_track = |origin, travel| GAIN.at_travel(origin, travel, 240.0);
        let by_speed = |origin, travel| GAIN.at_drag(origin, travel, 0.1);
        for (origin, travel, expected) in [
            (15.0, 0.0, 15.0),
            (15.0, 1.0, 15.0),
            (15.0, 500.0, 15.0),
            (15.0, -1.0, 11.9),
            (15.0, -10.0, 11.0),
            (15.0, -500.0, -12.0),
            (-15.0, 0.0, -15.0),
            (-15.0, -1.0, -15.0),
            (-15.0, 10.0, -11.0),
        ] {
            for value in [by_track(origin, travel), by_speed(origin, travel)] {
                assert!(close(value, expected), "{origin} by {travel} px: {value}");
            }
        }
        // Nor does rounding to a step.
        assert!(close(by_speed(4.73, 0.1), 4.73));
        assert!(close(by_speed(4.73, 1.0), 4.8));
    }

    #[test]
    fn positions_and_the_zero_point() {
        assert!((GAIN.fraction(0.0) - 0.5).abs() < 1e-6);
        assert!((GAIN.fraction(-12.0)).abs() < 1e-6);
        assert!((GAIN.fraction(40.0) - 1.0).abs() < 1e-6);
        assert!(close(GAIN.at_fraction(0.75), 6.0));
        assert!(close(PERCENT.at_fraction(2.0), 100.0));
        assert_eq!(GAIN.zero_fraction(), Some(0.5));
        assert_eq!(PERCENT.zero_fraction(), None);
        let asymmetric = ValueRange::new(-30.0, 10.0, 0.5);
        assert_eq!(asymmetric.zero_fraction(), Some(0.75));
        // Bipolar fill runs between zero and the knob, whichever side it is on.
        assert_eq!(GAIN.fill_span(6.0, Fill::FromZero), (0.5, 0.75));
        assert_eq!(GAIN.fill_span(-6.0, Fill::FromZero), (0.25, 0.5));
        assert_eq!(GAIN.fill_span(-6.0, Fill::FromMin), (0.0, 0.25));
        assert_eq!(PERCENT.fill_span(72.0, Fill::FromZero), (0.0, 0.72));
        assert_eq!(ValueRange::new(3.0, 3.0, 1.0).fraction(3.0), 0.0);
    }

    #[test]
    fn wheel_notches() {
        let mut carry = 0.0;
        assert_eq!(
            wheel_steps(
                ScrollDelta::Lines(point(0.0, 3.0)),
                Step::Coarse,
                &mut carry
            ),
            1.0
        );
        assert_eq!(
            wheel_steps(
                ScrollDelta::Lines(point(0.0, -6.0)),
                Step::Coarse,
                &mut carry
            ),
            -2.0
        );
        let half = ScrollDelta::Lines(point(0.0, -1.5));
        assert_eq!(wheel_steps(half, Step::Coarse, &mut carry), 0.0);
        assert_eq!(wheel_steps(half, Step::Coarse, &mut carry), -1.0);
        assert_eq!(
            wheel_steps(
                ScrollDelta::Lines(point(2.0, 0.0)),
                Step::Coarse,
                &mut carry
            ),
            0.0
        );
        let pixels = |y: f32| ScrollDelta::Pixels(point(px(0.0), px(y)));
        assert_eq!(wheel_steps(pixels(20.0), Step::Coarse, &mut carry), 0.0);
        assert_eq!(wheel_steps(pixels(20.0), Step::Coarse, &mut carry), 1.0);
        assert_eq!(wheel_steps(pixels(-70.0), Step::Coarse, &mut carry), -2.0);
        // Sideways turns count with Shift only.
        let sideways = ScrollDelta::Pixels(point(px(30.0), px(0.0)));
        let mut carry = 0.0;
        assert_eq!(wheel_steps(sideways, Step::Coarse, &mut carry), 0.0);
        assert_eq!(wheel_steps(sideways, Step::Fine, &mut carry), 1.0);
    }

    #[test]
    fn pointer_positions_map_onto_the_track() {
        let bounds = Bounds::new(point(px(100.0), px(50.0)), gpui::size(px(132.0), px(24.0)));
        let (at, track) = along(
            Axis::Horizontal,
            bounds,
            px(12.0),
            point(px(166.0), px(60.0)),
        );
        assert_eq!((at, track), (px(60.0), px(120.0)));
        let tall = Bounds::new(point(px(0.0), px(10.0)), gpui::size(px(18.0), px(138.0)));
        // The bottom of a vertical track is its low end.
        let (at, track) = along(Axis::Vertical, tall, px(18.0), point(px(9.0), px(139.0)));
        assert_eq!((at, track), (px(0.0), px(120.0)));
        let (at, _) = along(Axis::Vertical, tall, px(18.0), point(px(9.0), px(19.0)));
        assert_eq!(at, px(120.0));
    }
}
