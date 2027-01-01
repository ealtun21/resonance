//! The widget kit: every control the pages are built from.
//!
//! Conventions
//! - Construct: `Widget::new(id, required…)`, chain setters, pass it as a child. State
//!   flags are setters without arguments (`.disabled()`, `.selected()`); for a condition
//!   use `.when(cond, |w| w.disabled())`.
//! - Ids: the first argument is an element id, unique among its siblings like any gpui
//!   id. In a list use `("band", index)`.
//! - State: values are controlled. The page owns the value, passes it on every render and
//!   gets the new one through a callback. The kit keeps interaction state only (focus,
//!   drag origin, open flag, edit buffer) under the widget id, for as long as the widget
//!   stays on screen. The exceptions are entities a view owns: `TextInputState` (one per
//!   text field), `DialogLayer` (one per window, mounted by the shell) and, only when the
//!   page wants to read or drive the open flag, `PopoverState` (`Popover::state`).
//! - Composing: gpui gives every component its own id scope, so keyed state made in one
//!   component is not the state a child component finds under the same id. Hand shared
//!   state down as an entity, as `Select` and `Menu` do with their popover.
//! - Callbacks: `Fn(&T, &mut Window, &mut App)` with the new value, so
//!   `cx.listener(|this, value, window, cx| …)` fits. Sliders and number fields also
//!   report `on_begin` and `on_end`, so one gesture can be one undo step. The kit never
//!   touches app state.
//! - Keyboard: every control is a tab stop and works from the keyboard, and a
//!   `ScrollArea` scrolls to the control Tab lands on. Call
//!   [`init`] once at startup; it binds Tab and Shift-Tab. Text fields carry the key
//!   context `TextInput`: bind single-key app shortcuts with the predicate `!TextInput`.
//!   A text field gives up focus when the pointer is pressed outside it.
//! - Accessibility: every control has a role, and its label is its accessible name.
//!   Icon-only controls take a tooltip, which is also their name.
//! - Floating things: tooltips, popovers, menus and selects paint above the window
//!   content on their own. Dialogs and toasts go through `DialogLayer`: the shell adds it
//!   as the last child of the window root, pages call `dialog::open` and `dialog::toast`.
//! - Look: colours, sizes and type come from `cx.theme()`; nothing here has its own.
//! - Window chrome: `chrome::drag_region` and `chrome::WindowButtons` are for Linux
//!   client-side decorations. On macOS keep the native traffic lights (leave room at the
//!   left, call nothing but `drag_region`); on Windows use the native caption buttons and
//!   mark the bar with `drag_region` only. `WindowButtons` draws nothing when the
//!   compositor decorates the window itself.

mod button;
pub(crate) mod chrome;
pub(crate) mod dialog;
mod display;
mod list;
mod menu;
mod number;
mod plot;
mod popover;
mod scroll;
mod select;
mod slider;
#[cfg(test)]
mod tests;
mod text_input;
mod toggle;

use std::cell::OnceCell;
use std::rc::Rc;

use gpui::{
    App, AppContext, ClickEvent, Context, DispatchPhase, Div, ElementId, Empty, Entity,
    FocusHandle, Global, Hitbox, HitboxBehavior, InteractiveElement, IntoElement, KeyBinding,
    MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Render, RenderOnce, SharedString,
    Stateful, StatefulInteractiveElement, Styled, WeakFocusHandle, Window, actions, canvas, div,
};

pub(crate) use button::{Button, ButtonStyle, IconButton, Link};
pub(crate) use dialog::{Dialog, DialogAction, DialogLayer, ToastTone};
pub(crate) use display::{
    Badge, Card, Chip, Divider, EmptyState, Field, FormRow, Kicker, Meter, ProgressBar,
    SectionHead, Spinner, Tag, TagTone,
};
pub(crate) use list::{Accordion, ListRow, SliderRow, VirtualList};
pub(crate) use menu::{Menu, MenuItem};
pub(crate) use number::{NumberField, Sign, format_number, parse_number};
pub(crate) use plot::{MiniPlot, PlotFill, Series};
pub(crate) use popover::{Align, Popover, PopoverState, Side, dismiss};
pub(crate) use scroll::ScrollArea;
pub(crate) use select::{Select, SelectItem, SelectStyle};
pub(crate) use slider::{Fill, Slider, SliderStyle, VSlider, ValueRange};
pub(crate) use text_input::{SearchBox, TextInput, TextInputState};
pub(crate) use toggle::{Checkbox, Pill, Segmented, Toggle};

use crate::theme::{ActiveTheme, TextRole, TextStyleExt};

actions!(kit, [FocusNext, FocusPrev]);

/// A value callback. Shared because one widget calls it from several listeners
/// (pointer, keys, wheel).
pub(crate) type Handler<T> = Rc<dyn Fn(&T, &mut Window, &mut App)>;

/// A callback without a value (dialog actions, menu items).
pub(crate) type Callback = Rc<dyn Fn(&mut Window, &mut App)>;

/// A click handler; a control has one.
pub(crate) type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Binds Tab and Shift-Tab to focus movement. Call once at startup, after `theme::init`.
pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrev, None),
    ]);
    // Global handlers get no window, and the window is busy while it dispatches: defer.
    cx.on_action(|_: &FocusNext, cx| on_active_window(cx, Window::focus_next));
    cx.on_action(|_: &FocusPrev, cx| on_active_window(cx, Window::focus_prev));
    // Nobody asked to be asked: close.
    cx.on_action(|_: &chrome::CloseWindow, cx| {
        on_active_window(cx, |window, _| window.remove_window());
    });
}

fn on_active_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            // A window closed in between has nothing to move focus in.
            let _closed = window.update(cx, |_, window, cx| f(window, cx));
        }
    });
}

/// The focus handle of widget `id`, kept for as long as the widget stays on screen.
pub(crate) fn focus_handle(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle().tab_stop(true))
        .read(cx)
        .clone()
}

/// Moves focus to the next tab stop inside `scope` (a container that is not a tab stop
/// itself), wrapping to its first. `false` when `scope` holds no tab stop.
pub(crate) fn focus_next_within(scope: &FocusHandle, window: &mut Window, cx: &mut App) -> bool {
    let inside =
        |window: &Window, cx: &App| scope.contains_focused(window, cx) && !scope.is_focused(window);
    window.focus_next(cx);
    if inside(window, cx) {
        return true;
    }
    window.focus(scope, cx);
    window.focus_next(cx);
    inside(window, cx)
}

/// Moves focus to the previous tab stop inside `scope`, wrapping to its last. `end` is a
/// handle that is not a tab stop, tracked by an element after everything else in `scope`.
pub(crate) fn focus_prev_within(
    scope: &FocusHandle,
    end: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let inside = |window: &Window, cx: &App| {
        scope.contains_focused(window, cx) && !scope.is_focused(window) && !end.is_focused(window)
    };
    if !scope.is_focused(window) {
        window.focus_prev(cx);
        if inside(window, cx) {
            return true;
        }
    }
    window.focus(end, cx);
    window.focus_prev(cx);
    inside(window, cx)
}

/// Whether `focus` should show the keyboard focus ring.
pub(crate) fn focus_visible(focus: &FocusHandle, window: &Window) -> bool {
    focus.is_focused(window) && window.last_input_was_keyboard()
}

/// The control the keyboard last brought into view: each is scrolled to once, so the
/// wheel can move away from it afterwards.
#[derive(Default)]
struct Revealed(Option<WeakFocusHandle>);

impl Global for Revealed {}

/// Fills a focus ring and, the first time it shows on a control, asks the `ScrollArea`
/// around it to bring the control into view.
fn reveal(focus: &FocusHandle) -> impl IntoElement + use<> {
    let focus = focus.downgrade();
    canvas(
        move |bounds, window, cx| {
            let revealed = cx.default_global::<Revealed>();
            if revealed.0.as_ref() != Some(&focus) {
                revealed.0 = Some(focus);
                window.request_autoscroll(bounds);
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full()
}

/// The 2 px accent ring, 2 px outside a control of corner radius `radius`. Add it as a
/// child of a `relative()` control when [`focus_visible`] holds. The first time it shows
/// on a control it asks the `ScrollArea` around it to bring the control into view.
pub(crate) fn focus_ring(
    focus: &FocusHandle,
    radius: Pixels,
    window: &Window,
    cx: &App,
) -> Option<Div> {
    let t = cx.theme();
    let out = t.size.focus_ring + t.size.focus_offset + t.size.border;
    focus_visible(focus, window).then(|| {
        div()
            .absolute()
            .top(-out)
            .left(-out)
            .right(-out)
            .bottom(-out)
            .rounded(radius + t.size.focus_ring + t.size.focus_offset)
            .border(t.size.focus_ring)
            .border_color(t.focus_ring)
            .child(reveal(focus))
    })
}

struct TooltipView(SharedString);

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        // The box starts below and right of the pointer, so that the pointer does not
        // hide its first letters and it does not cover what it describes.
        div().pl(t.space.s8).pt(t.space.s16).child(
            div()
                .debug_selector(|| "tooltip".into())
                .max_w(t.size.tooltip_max_w)
                .px(t.space.s8)
                .py(t.space.s4)
                .bg(t.popover)
                .border(t.size.border)
                .border_color(t.border_strong)
                .rounded(t.radius.control)
                .shadow(t.shadow_popover())
                .text_spec(t.role(TextRole::Help))
                .text_color(t.text)
                .child(self.0.clone()),
        )
    }
}

/// What keeps the tooltip of one control back.
#[derive(Default)]
struct TooltipState {
    /// Where the control is, if nothing covers it.
    hitbox: Option<Hitbox>,
    /// Pressed, and the pointer has not left since.
    pressed: bool,
}

impl TooltipState {
    fn may_show(&self, window: &Window, cx: &App) -> bool {
        !self.pressed
            && self.hitbox.as_ref().is_some_and(|hitbox| {
                hitbox.is_hovered(window) && !popover::is_open_at(hitbox.bounds, cx)
            })
    }
}

/// Follows the pointer over the control it is a child of. The state is made when it
/// renders, and lives as long as the control.
#[derive(IntoElement)]
struct TooltipGuard(Rc<OnceCell<Entity<TooltipState>>>);

impl RenderOnce for TooltipGuard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("tooltip", cx, |_, _| TooltipState::default());
        let state = self.0.get_or_init(|| state).clone();
        canvas(
            {
                let state = state.clone();
                move |bounds, window, cx| {
                    let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                    state.update(cx, |state, _| state.hitbox = Some(hitbox.clone()));
                    hitbox
                }
            },
            move |bounds, hitbox, window, _| {
                window.on_mouse_event({
                    let state = state.clone();
                    move |_: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && hitbox.is_hovered(window) {
                            state.update(cx, |state, _| state.pressed = true);
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && !bounds.contains(&event.position) {
                        state.update(cx, |state, _| state.pressed = false);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

/// Adds the kit tooltip to a control when it has one. A press takes it away until the
/// pointer comes back, and it stays away while what the control opened is open.
pub(crate) fn with_tooltip(
    control: Stateful<Div>,
    text: Option<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    match text {
        Some(text) => tooltip_when(control, text, |_| true, cx),
        None => control,
    }
}

/// [`with_tooltip`] for a text that `wanted` may find not worth showing.
fn tooltip_when(
    control: Stateful<Div>,
    text: SharedString,
    wanted: impl Fn(&SharedString) -> bool + 'static,
    cx: &App,
) -> Stateful<Div> {
    let state = Rc::new(OnceCell::<Entity<TooltipState>>::new());
    control
        .child(TooltipGuard(Rc::clone(&state)))
        .tooltip_show_delay(cx.theme().motion.tooltip_delay)
        .tooltip(move |window, cx| {
            let free = state
                .get()
                .is_some_and(|state| state.read(cx).may_show(window, cx));
            if free && wanted(&text) {
                cx.new(|_| TooltipView(text.clone())).into()
            } else {
                cx.new(|_| Empty).into()
            }
        })
}
