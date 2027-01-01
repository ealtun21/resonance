//! The number field: a mono value box that is dragged, stepped or typed into.

use std::rc::Rc;

use gpui::{
    App, AppContext, CursorStyle, DispatchPhase, ElementId, Entity, FocusHandle, Hitbox,
    HitboxBehavior, HoverListenerMode, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, RenderOnce,
    Role, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    canvas, div, prelude::FluentBuilder,
};

use super::slider::{Gesture, Step, ValueRange, Wheel, differs, is_combination, on_leave};
use super::{TextInput, TextInputState, focus_handle, focus_ring};
use crate::theme::{ActiveTheme, ControlSize, TextRole, TextStyleExt};

/// Whether a formatted number carries a plus sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Sign {
    /// Only negative numbers are marked.
    #[default]
    Negative,
    /// Positive numbers get a plus: gains.
    Always,
}

/// `value` with `decimals` places and a real minus sign; a rounded zero has no sign.
pub(crate) fn format_number(value: f64, decimals: usize, sign: Sign) -> String {
    let digits = format!("{:.decimals$}", value.abs());
    let zero = digits.bytes().all(|b| b == b'0' || b == b'.');
    match (zero, value < 0.0, sign) {
        (false, true, _) => format!("\u{2212}{digits}"),
        (false, false, Sign::Always) => format!("+{digits}"),
        (true, _, _) | (false, false, Sign::Negative) => digits,
    }
}

/// Reads what a person types into a number field: either minus sign, a decimal point or
/// comma, an optional unit, and `k` for thousands ("1.5k", "2 kHz").
pub(crate) fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim();
    let (negative, body) = match text.chars().next()? {
        '-' | '\u{2212}' => (true, text.get(text.chars().next()?.len_utf8()..)?),
        '+' => (false, text.get(1..)?),
        _ => (false, text),
    };
    let end = body
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(body.len());
    let (number, unit) = body.split_at_checked(end)?;
    let unit = unit.trim();
    if number.is_empty()
        || unit
            .chars()
            .any(|c| c.is_ascii_digit() || c == '-' || c == '+')
    {
        return None;
    }
    let value: f64 = number.replace(',', ".").parse().ok()?;
    let scale = if unit.starts_with(['k', 'K']) {
        1000.0
    } else {
        1.0
    };
    let value = if negative { -value } else { value } * scale;
    value.is_finite().then_some(value)
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    origin_value: f64,
    origin: Pixels,
    last: f64,
    /// Past the slop: the press has become a drag and `on_begin` was sent.
    moved: bool,
    /// Another button was used meanwhile. Wayland then stops reporting the left one, so
    /// only its release ends the drag.
    chorded: bool,
}

struct NumberState {
    input: Entity<TextInputState>,
    editing: bool,
    drag: Option<Drag>,
    /// Hears when the field leaves the screen under that drag; goes with the drag.
    leaving: Option<Subscription>,
    wheel: Wheel,
}

impl NumberState {
    fn stop(&mut self) -> Option<Drag> {
        self.leaving = None;
        self.drag.take()
    }
}

/// How much of its box a number field draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Frame {
    /// A field on its own: 32 high, always a border and a fill.
    #[default]
    Field,
    /// A cell of a table: 28 high; border and fill come with the pointer or the focus.
    Quiet,
    /// The same cell with its border and fill shown: it is in the selected row.
    QuietFramed,
}

type Format = Rc<dyn Fn(f64) -> String>;
type Parse = Rc<dyn Fn(&str) -> Option<f64>>;

/// A 32 px mono value box: "41 Hz", "+4.7 dB", "0.55".
///
/// Drag sideways to change, wheel or arrows to step (Shift for fine), double click or
/// Enter to type. Enter and Tab commit what was typed, Escape drops it.
#[derive(IntoElement)]
pub(crate) struct NumberField {
    id: ElementId,
    range: ValueRange,
    decimals: usize,
    sign: Sign,
    unit: Option<SharedString>,
    format: Option<Format>,
    parse: Option<Parse>,
    color: Option<Hsla>,
    speed: Option<f64>,
    min_width: Option<Pixels>,
    label: Option<SharedString>,
    frame: Frame,
    disabled: bool,
    focus: Option<FocusHandle>,
    gesture: Gesture,
}

impl NumberField {
    pub(crate) fn new(id: impl Into<ElementId>, value: f64, range: ValueRange) -> Self {
        Self {
            id: id.into(),
            range,
            decimals: 1,
            sign: Sign::default(),
            unit: None,
            format: None,
            parse: None,
            color: None,
            speed: None,
            min_width: None,
            label: None,
            frame: Frame::default(),
            disabled: false,
            focus: None,
            gesture: Gesture {
                value,
                on_begin: None,
                on_change: None,
                on_end: None,
            },
        }
    }

    /// Decimal places shown (1 by default).
    #[must_use]
    pub(crate) const fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }

    /// A unit after the number: "Hz", "dB".
    #[must_use]
    pub(crate) fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    /// Plus sign on positive values, and boost / cut colouring.
    #[must_use]
    pub(crate) const fn signed(mut self) -> Self {
        self.sign = Sign::Always;
        self
    }

    /// Replaces the display text entirely (unit included).
    #[must_use]
    pub(crate) fn format(mut self, format: impl Fn(f64) -> String + 'static) -> Self {
        self.format = Some(Rc::new(format));
        self
    }

    /// Replaces [`parse_number`] for typed text. The result is clamped to the range.
    #[must_use]
    pub(crate) fn parse(mut self, parse: impl Fn(&str) -> Option<f64> + 'static) -> Self {
        self.parse = Some(Rc::new(parse));
        self
    }

    /// Colour of the value, in place of the one its sign gives it.
    #[must_use]
    pub(crate) const fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Value change per pixel of drag (one step by default).
    #[must_use]
    pub(crate) const fn drag_speed(mut self, per_pixel: f64) -> Self {
        self.speed = Some(per_pixel);
        self
    }

    #[must_use]
    pub(crate) const fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = Some(width);
        self
    }

    /// What the number is, for screen readers.
    #[must_use]
    pub(crate) fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// A cell of a table: 28 high, its figure at the right end, and without border or fill
    /// until it is hovered, focused or typed into.
    #[must_use]
    pub(crate) const fn quiet(mut self) -> Self {
        self.frame = Frame::Quiet;
        self
    }

    /// Shows the border and fill of a [`quiet`](Self::quiet) field all the time: its row
    /// is the selected one.
    #[must_use]
    pub(crate) const fn framed(mut self) -> Self {
        if matches!(self.frame, Frame::Quiet) {
            self.frame = Frame::QuietFramed;
        }
        self
    }

    #[must_use]
    pub(crate) const fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    /// Uses the caller's focus handle, to focus the field in code.
    #[must_use]
    pub(crate) fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Called with the value before a drag starts or a step is made.
    #[must_use]
    pub(crate) fn on_begin(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_begin = Some(Rc::new(handler));
        self
    }

    /// Called with every new value.
    #[must_use]
    pub(crate) fn on_change(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_change = Some(Rc::new(handler));
        self
    }

    /// Called with the final value when a drag, step or typed entry ends.
    #[must_use]
    pub(crate) fn on_end(
        mut self,
        handler: impl Fn(&f64, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.gesture.on_end = Some(Rc::new(handler));
        self
    }
}

fn start_editing(state: &Entity<NumberState>, text: String, window: &mut Window, cx: &mut App) {
    let input = state.update(cx, |state, cx| {
        state.editing = true;
        state.stop();
        cx.notify();
        state.input.clone()
    });
    let focus = input.update(cx, |input, cx| {
        input.set_text(text, cx);
        input.select_all(cx);
        input.focus_handle().clone()
    });
    window.focus(&focus, cx);
}

/// The invisible layer that turns a sideways drag into values and a double click into
/// typing.
fn pointer_layer(
    range: ValueRange,
    speed: f64,
    focus: FocusHandle,
    state: Entity<NumberState>,
    gesture: Gesture,
    edit_text: String,
) -> impl IntoElement {
    canvas(
        {
            let state = state.clone();
            move |bounds, window, cx| {
                state.update(cx, |state, cx| state.wheel.place(cx));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            }
        },
        move |_, hitbox: Hitbox, window, cx| {
            window.set_cursor_style(CursorStyle::ResizeLeftRight, &hitbox);
            let slop = cx.theme().size.drag_slop;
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
                    if event.click_count >= 2 {
                        start_editing(&state, edit_text.clone(), window, cx);
                        return;
                    }
                    window.focus(&focus, cx);
                    window.capture_pointer(hitbox.id);
                    let leaving = on_leave(&focus, window, cx, {
                        let (state, gesture) = (state.clone(), gesture.clone());
                        move |window, cx| {
                            if let Some(drag) = state.update(cx, |state, _| state.stop())
                                && drag.moved
                            {
                                gesture.end(drag.last, window, cx);
                            }
                        }
                    });
                    state.update(cx, |state, _| {
                        state.leaving = Some(leaving);
                        state.drag = Some(Drag {
                            origin_value: gesture.value,
                            origin: event.position.x,
                            last: gesture.value,
                            moved: false,
                            chorded: false,
                        });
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
                        state.update(cx, |state, _| state.stop());
                        if drag.moved {
                            gesture.end(drag.last, window, cx);
                        }
                        return;
                    }
                    let travel = event.position.x - drag.origin;
                    if !drag.moved && travel.abs() < slop {
                        return;
                    }
                    if !drag.moved {
                        gesture.begin(window, cx);
                    }
                    let next = range.at_drag(drag.origin_value, travel.as_f32(), speed);
                    state.update(cx, |state, cx| {
                        state.drag = Some(Drag {
                            last: next,
                            moved: true,
                            ..drag
                        });
                        cx.notify();
                    });
                    if differs(next, drag.last) {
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
                if let Some(drag) = state.update(cx, |state, _| state.stop())
                    && drag.moved
                {
                    gesture.end(drag.last, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

impl RenderOnce for NumberField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = self
            .focus
            .unwrap_or_else(|| focus_handle(&self.id, window, cx));
        let state = window.use_keyed_state(self.id.clone(), cx, |window, cx| NumberState {
            input: cx.new(|cx| TextInputState::new(window, cx)),
            editing: false,
            drag: None,
            leaving: None,
            wheel: Wheel::default(),
        });
        state.update(cx, |state, _| state.wheel.drawn());
        let (editing, input) = {
            let state = state.read(cx);
            (state.editing && !self.disabled, state.input.clone())
        };
        let t = cx.theme();
        let (range, value, gesture) = (self.range, self.gesture.value, self.gesture);
        let number = format_number(value, self.decimals, self.sign);
        let shown = match (&self.format, &self.unit) {
            (Some(format), _) => format(value),
            (None, Some(unit)) => format!("{number} {unit}"),
            (None, None) => number.clone(),
        };
        let color = match self.sign {
            Sign::Always => t.sign_color(value),
            Sign::Negative => t.text,
        };
        let radius = t.radius.control;
        let (height, boxed) = match self.frame {
            Frame::Field => (t.size.icon_button, true),
            Frame::Quiet => (
                ControlSize::H28.height(t),
                editing || focus.is_focused(window),
            ),
            Frame::QuietFramed => (ControlSize::H28.height(t), true),
        };
        let well = t.well;
        let field = div()
            .id(self.id)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .map(|field| match self.frame {
                Frame::Field => field.justify_center(),
                // The figures of a column line up at their last digit.
                Frame::Quiet | Frame::QuietFramed => field.justify_end(),
            })
            .h(height)
            .px(t.space.s8)
            .when_some(self.min_width, Styled::min_w)
            .rounded(radius)
            .when(boxed, |field| field.bg(well))
            .border(t.size.border)
            .border_color(if editing {
                t.accent
            } else if boxed {
                t.border
            } else {
                t.border.alpha(0.0)
            })
            .text_spec(t.role(TextRole::MonoValue))
            .text_color(self.color.unwrap_or(color))
            .whitespace_nowrap()
            .role(Role::SpinButton)
            .when_some(self.label, StatefulInteractiveElement::aria_label)
            .aria_value(shown.clone())
            .aria_numeric_value(value)
            .aria_min_numeric_value(range.min())
            .aria_max_numeric_value(range.max())
            .aria_numeric_value_step(range.step());
        if self.disabled {
            let field = field.opacity(t.disabled_opacity).child(shown);
            // Disabled under the pointer: the release is not heard.
            if let Some(drag) = state.update(cx, |state, _| state.stop())
                && drag.moved
            {
                window.defer(cx, move |window, cx| gesture.end(drag.last, window, cx));
            }
            return field;
        }
        if editing {
            let parse = self.parse;
            // Shared by Enter and by losing focus (Tab, a click elsewhere).
            let commit = Rc::new({
                // Weak: the input keeps these handlers, and the state keeps the input.
                let state = state.downgrade();
                move |text: &str, window: &mut Window, cx: &mut App| {
                    let was_editing = state.update(cx, |state, cx| {
                        cx.notify();
                        std::mem::take(&mut state.editing)
                    });
                    if !was_editing.unwrap_or(false) {
                        return;
                    }
                    let typed = match &parse {
                        Some(parse) => parse(text),
                        None => parse_number(text),
                    };
                    if let Some(typed) = typed {
                        gesture.jump(range.clamp(typed), window, cx);
                    }
                }
            });
            let on_enter = Rc::clone(&commit);
            let (back, back_again) = (focus.clone(), focus.clone());
            let state = state.downgrade();
            return field
                .text_color(t.text)
                // Keeps the box as wide as it was while the text is typed over it.
                .child(div().invisible().child(shown))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .px(t.space.s4)
                        .child(
                            TextInput::new(&input)
                                .bare()
                                .centered()
                                .text_role(TextRole::MonoValue)
                                .select_on_focus()
                                .on_submit(move |text, window, cx| {
                                    on_enter(text, window, cx);
                                    window.focus(&back, cx);
                                })
                                .on_blur(move |text, window, cx| commit(text, window, cx))
                                .on_cancel(move |window, cx| {
                                    // A field that left the screen has nothing to close.
                                    let _gone = state.update(cx, |state, cx| {
                                        state.editing = false;
                                        cx.notify();
                                    });
                                    window.focus(&back_again, cx);
                                }),
                        ),
                );
        }
        let hover = t.accent_ramp.s700;
        let speed = self.speed.unwrap_or_else(|| range.step());
        field
            .track_focus(&focus)
            .hover(|s| s.border_color(hover).bg(well))
            .on_key_down({
                let (state, gesture, number) = (state.clone(), gesture.clone(), number.clone());
                move |event: &KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if key == "enter" && !event.keystroke.modifiers.modified() {
                        cx.stop_propagation();
                        start_editing(&state, number.clone(), window, cx);
                        return;
                    }
                    if is_combination(event.keystroke.modifiers) {
                        return;
                    }
                    let step = Step::for_modifiers(event.keystroke.modifiers);
                    if let Some(next) = range.key_target(key, value, step) {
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
            .child(div().debug_selector(|| "number-text".into()).child(shown))
            .children(focus_ring(&focus, radius, window, cx))
            .child(pointer_layer(range, speed, focus, state, gesture, number))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_format_with_a_real_minus_and_no_signed_zero() {
        assert_eq!(format_number(4.7, 1, Sign::Always), "+4.7");
        assert_eq!(format_number(-6.94, 1, Sign::Always), "\u{2212}6.9");
        assert_eq!(format_number(-0.04, 1, Sign::Always), "0.0");
        assert_eq!(format_number(0.0, 1, Sign::Always), "0.0");
        assert_eq!(format_number(41.0, 0, Sign::Negative), "41");
        assert_eq!(format_number(0.553, 2, Sign::Negative), "0.55");
        assert_eq!(format_number(-12.0, 0, Sign::Negative), "\u{2212}12");
    }

    #[test]
    fn typed_numbers_parse_leniently() {
        assert_eq!(parse_number("41 Hz"), Some(41.0));
        assert_eq!(parse_number("+4.7 dB"), Some(4.7));
        assert_eq!(parse_number("\u{2212}3,5"), Some(-3.5));
        assert_eq!(parse_number(" -3.5dB "), Some(-3.5));
        assert_eq!(parse_number("0.55"), Some(0.55));
        assert_eq!(parse_number(".5"), Some(0.5));
        assert_eq!(parse_number("1k"), Some(1000.0));
        assert_eq!(parse_number("1.5 kHz"), Some(1500.0));
        assert_eq!(parse_number("72%"), Some(72.0));
    }

    #[test]
    fn nonsense_is_rejected() {
        for text in [
            "", "  ", "abc", "-", "1.2.3", "12 34", "1e3", "5-", "Hz 40", "\u{2212}",
        ] {
            assert_eq!(parse_number(text), None, "{text:?}");
        }
    }

    #[test]
    fn formatted_values_parse_back() {
        for value in [-12.0, -0.3, 0.0, 4.7, 19_999.5] {
            let text = format!("{} dB", format_number(value, 1, Sign::Always));
            assert_eq!(parse_number(&text), Some(value), "{text}");
        }
    }
}
